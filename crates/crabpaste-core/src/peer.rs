use crate::agent::{
    AppRuntime, OutboundPlan, PEER_BULK_QUEUE_CAPACITY, PEER_MESSAGE_QUEUE_CAPACITY,
};
use crate::secure::{
    decode_envelope, Handshake, Opener, Outgoing, PeerKey, Sealer, MAX_FRAME_BYTES,
};
use crate::types::WsEnvelope;
use crate::util::host_for_url;
use anyhow::{anyhow, bail, Context, Result};
use axum::extract::ws::{Message as AxumMessage, WebSocket};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use std::future::Future;
use std::time::Duration;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::{protocol::WebSocketConfig, Message as ClientMessage};
use tokio_tungstenite::{connect_async_with_config, MaybeTlsStream};

/// File messages waiting for the disk; more than a sender's window.
const FILE_QUEUE_CAPACITY: usize = 64;
const FILE_DRAIN_TIMEOUT: Duration = Duration::from_millis(500);
/// Every machine sends a heartbeat each 3 s. A peer that went to sleep or
/// lost its network would otherwise hold the cursor until TCP gives up.
const PEER_SILENCE_LIMIT: Duration = Duration::from_secs(8);

const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);

enum IncomingFrame {
    Data(Vec<u8>),
    Close,
    Ignore,
}

trait WsMessageCodec: Sized + Send + 'static {
    type Error: std::fmt::Display + Send;
    fn data_message(payload: Vec<u8>) -> Self;
    fn decode_frame(self) -> IncomingFrame;
}

impl WsMessageCodec for AxumMessage {
    type Error = axum::Error;

    fn data_message(payload: Vec<u8>) -> Self {
        AxumMessage::Binary(payload.into())
    }

    fn decode_frame(self) -> IncomingFrame {
        match self {
            AxumMessage::Binary(data) => IncomingFrame::Data(data.to_vec()),
            AxumMessage::Close(_) => IncomingFrame::Close,
            AxumMessage::Ping(_) | AxumMessage::Pong(_) | AxumMessage::Text(_) => {
                IncomingFrame::Ignore
            }
        }
    }
}

impl WsMessageCodec for ClientMessage {
    type Error = tokio_tungstenite::tungstenite::Error;

    fn data_message(payload: Vec<u8>) -> Self {
        ClientMessage::Binary(payload.into())
    }

    fn decode_frame(self) -> IncomingFrame {
        match self {
            ClientMessage::Binary(data) => IncomingFrame::Data(data.to_vec()),
            ClientMessage::Close(_) => IncomingFrame::Close,
            ClientMessage::Ping(_)
            | ClientMessage::Pong(_)
            | ClientMessage::Text(_)
            | ClientMessage::Frame(_) => IncomingFrame::Ignore,
        }
    }
}

pub async fn connect_outbound(runtime: AppRuntime, plan: OutboundPlan) -> Result<()> {
    let local_id = runtime.local_id().await;
    let host = host_for_url(&plan.address);
    let url = format!(
        "ws://{host}:{}/ws?device_id={}",
        plan.port,
        urlencoding::encode(&local_id)
    );
    let key = runtime
        .peer_key(&plan.peer_id)
        .await
        .ok_or_else(|| anyhow!("peer must be paired again"))?;

    let limits = WebSocketConfig::default()
        .max_message_size(Some(MAX_FRAME_BYTES))
        .max_frame_size(Some(MAX_FRAME_BYTES));
    let (mut socket, _) = connect_async_with_config(&url, Some(limits), false)
        .await
        .with_context(|| format!("outbound websocket connect failed: {url}"))?;

    // Same reason as the server side: Nagle batching the tiny mouse-move
    // frames is what makes the remote cursor stutter. Never fail a working
    // connection over this.
    if let MaybeTlsStream::Plain(stream) = socket.get_ref() {
        if let Err(err) = stream.set_nodelay(true) {
            tracing::trace!("failed to set TCP_NODELAY on outbound connection: {err}");
        }
    }

    let handshake = Handshake::new(&key, &local_id, &plan.peer_id, true)?;
    let channel = with_handshake_timeout(initiate(&mut socket, handshake)).await?;
    run_peer_session::<_, ClientMessage>(runtime, plan.peer_id, socket, channel, "outbound").await
}

pub async fn handle_inbound_socket(
    runtime: AppRuntime,
    peer_id: String,
    key: PeerKey,
    mut socket: WebSocket,
) -> Result<()> {
    let handshake = Handshake::new(&key, &peer_id, &runtime.local_id().await, false)?;
    let channel = with_handshake_timeout(respond(&mut socket, handshake)).await?;
    run_peer_session::<_, AxumMessage>(runtime, peer_id, socket, channel, "inbound").await
}

async fn with_handshake_timeout<T>(handshake: impl Future<Output = Result<T>>) -> Result<T> {
    tokio::time::timeout(HANDSHAKE_TIMEOUT, handshake)
        .await
        .context("handshake timed out")?
}

async fn initiate<S, M>(socket: &mut S, mut handshake: Handshake) -> Result<(Sealer, Opener)>
where
    S: Sink<M, Error = M::Error> + Stream<Item = Result<M, M::Error>> + Unpin,
    M: WsMessageCodec,
{
    send_frame(socket, handshake.write()?).await?;
    handshake.read(&next_frame(socket).await?)?;
    let (mut sealer, opener) = handshake.into_channel()?;
    // Shows the other side that this is live and not a recording.
    if let Some(frame) = Outgoing::from_bytes(&[], false).next_frame(&mut sealer)? {
        send_frame(socket, frame).await?;
    }
    Ok((sealer, opener))
}

async fn respond<S, M>(socket: &mut S, mut handshake: Handshake) -> Result<(Sealer, Opener)>
where
    S: Sink<M, Error = M::Error> + Stream<Item = Result<M, M::Error>> + Unpin,
    M: WsMessageCodec,
{
    handshake.read(&next_frame(socket).await?)?;
    send_frame(socket, handshake.write()?).await?;
    let (sealer, mut opener) = handshake.into_channel()?;
    // A replayed first frame gets this far, but not past this one. Only now
    // may the connection replace an existing one.
    opener.open(&next_frame(socket).await?)?;
    Ok((sealer, opener))
}

async fn send_frame<S, M>(socket: &mut S, frame: Vec<u8>) -> Result<()>
where
    S: Sink<M, Error = M::Error> + Unpin,
    M: WsMessageCodec,
{
    socket
        .send(M::data_message(frame))
        .await
        .map_err(|err| anyhow!("websocket error: {err}"))
}

async fn next_frame<S, M>(socket: &mut S) -> Result<Vec<u8>>
where
    S: Stream<Item = Result<M, M::Error>> + Unpin,
    M: WsMessageCodec,
{
    while let Some(message) = socket.next().await {
        let message = message.map_err(|err| anyhow!("websocket error: {err}"))?;
        match message.decode_frame() {
            IncomingFrame::Data(frame) => return Ok(frame),
            IncomingFrame::Close => break,
            IncomingFrame::Ignore => {}
        }
    }
    bail!("connection closed during the handshake")
}

async fn run_peer_session<S, M>(
    runtime: AppRuntime,
    peer_id: String,
    socket: S,
    (mut sealer, mut opener): (Sealer, Opener),
    direction: &'static str,
) -> Result<()>
where
    S: Sink<M, Error = M::Error> + Stream<Item = Result<M, M::Error>> + Unpin + Send + 'static,
    M: WsMessageCodec,
{
    let (mut writer, mut reader) = socket.split();
    let PeerSession {
        conn_id,
        mut messages,
        mut bulk,
    } = open_peer_session(&runtime, &peer_id).await;
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();

    let writer_task = tokio::spawn(async move {
        // Files and images go out frame by frame, and only while nothing else
        // is waiting.
        let mut bulk_message: Option<Outgoing> = None;
        loop {
            let mut urgent = None;
            tokio::select! {
                biased;
                message = messages.recv() => match message {
                    Some(envelope) => urgent = outgoing(envelope, false),
                    None => break,
                },
                () = std::future::ready(()), if bulk_message.is_some() => {}
                Some(envelope) = bulk.recv() => bulk_message = outgoing(envelope, true),
            }
            let result = match (&mut urgent, &mut bulk_message) {
                (Some(message), _) => send_all(&mut writer, &mut sealer, message).await,
                (None, Some(message)) => match message.next_frame(&mut sealer) {
                    Ok(Some(frame)) => send_frame(&mut writer, frame).await,
                    Ok(None) => {
                        bulk_message = None;
                        Ok(())
                    }
                    Err(err) => Err(err),
                },
                (None, None) => Ok(()),
            };
            if let Err(err) = result {
                tracing::debug!("connection can no longer send: {err:#}");
                break;
            }
        }
        let _ = writer_done_tx.send(());
    });

    // Files are written on their own task: disks and folder lookups are far
    // slower than the input arriving on the same connection.
    let (file_tx, mut file_rx) = mpsc::channel::<WsEnvelope>(FILE_QUEUE_CAPACITY);
    let file_runtime = runtime.clone();
    let file_peer_id = peer_id.clone();
    let mut file_task = tokio::spawn(async move {
        while let Some(envelope) = file_rx.recv().await {
            if let Err(err) = process_file_envelope(&file_runtime, &file_peer_id, envelope).await {
                tracing::warn!(peer = %file_peer_id, "file transfer failed: {err:#}");
            }
        }
    });

    let mut last_heard = tokio::time::Instant::now();
    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            _ = tokio::time::sleep_until(last_heard + PEER_SILENCE_LIMIT) => {
                tracing::warn!(peer = %peer_id, direction, "peer went silent, closing the connection");
                break;
            }
            frame = reader.next() => {
                last_heard = tokio::time::Instant::now();
                let Some(frame) = frame else {
                    break;
                };
                match frame {
                    Ok(msg) => match msg.decode_frame() {
                        IncomingFrame::Data(frame) => {
                            let message = match opener.open(&frame) {
                                Ok(Some(message)) => message,
                                Ok(None) => continue,
                                Err(err) => {
                                    tracing::warn!(peer = %peer_id, direction, "closing the connection: {err:#}");
                                    break;
                                }
                            };
                            // One bad message, a full disk or a locked screen
                            // must not cost the connection.
                            if let Err(err) = receive_message(&runtime, &peer_id, &message, &file_tx).await {
                                tracing::warn!(peer = %peer_id, "failed to handle message: {err:#}");
                            }
                        }
                        IncomingFrame::Close => break,
                        IncomingFrame::Ignore => {}
                    },
                    Err(err) => {
                        tracing::warn!(peer = %peer_id, direction, "websocket error: {err}");
                        break;
                    }
                }
            }
        }
    }

    writer_task.abort();
    drop(file_tx);
    // Finish what already arrived, so a transfer that completed right before
    // the disconnect is kept; the cleanup below then discards the rest.
    if tokio::time::timeout(FILE_DRAIN_TIMEOUT, &mut file_task)
        .await
        .is_err()
    {
        file_task.abort();
    }
    runtime
        .unregister_connection_session(&peer_id, conn_id)
        .await;
    Ok(())
}

fn outgoing(envelope: WsEnvelope, bulk: bool) -> Option<Outgoing> {
    Outgoing::new(envelope, bulk)
        .inspect_err(|err| tracing::warn!("message was not sent: {err:#}"))
        .ok()
}

async fn send_all<S, M>(writer: &mut S, sealer: &mut Sealer, message: &mut Outgoing) -> Result<()>
where
    S: Sink<M, Error = M::Error> + Unpin,
    M: WsMessageCodec,
{
    while let Some(frame) = message.next_frame(sealer)? {
        send_frame(writer, frame).await?;
    }
    Ok(())
}

async fn receive_message(
    runtime: &AppRuntime,
    peer_id: &str,
    message: &[u8],
    file_tx: &mpsc::Sender<WsEnvelope>,
) -> Result<()> {
    match decode_envelope(message)? {
        envelope @ (WsEnvelope::FileTransferStart { .. }
        | WsEnvelope::FileTransferChunk { .. }
        | WsEnvelope::FileTransferComplete { .. }) => file_tx
            .send(envelope)
            .await
            .map_err(|_| anyhow!("file task ended")),
        envelope => process_envelope(runtime, peer_id, envelope).await,
    }
}

async fn process_file_envelope(
    runtime: &AppRuntime,
    peer_id: &str,
    envelope: WsEnvelope,
) -> Result<()> {
    match envelope {
        WsEnvelope::FileTransferStart { transfer } => {
            runtime.handle_file_transfer_start(peer_id, transfer).await
        }
        WsEnvelope::FileTransferChunk { chunk } => {
            runtime.handle_file_transfer_chunk(peer_id, chunk).await
        }
        WsEnvelope::FileTransferComplete { complete } => {
            runtime
                .handle_file_transfer_complete(peer_id, complete)
                .await
        }
        _ => Ok(()),
    }
}

async fn process_envelope(runtime: &AppRuntime, peer_id: &str, envelope: WsEnvelope) -> Result<()> {
    match envelope {
        WsEnvelope::Hello {
            device,
            keyboard_epoch,
        } => {
            if device.device_id != peer_id {
                bail!("hello speaks for another device");
            }
            runtime.note_peer_keyboard_epoch(keyboard_epoch).await;
            runtime.note_peer_hello(device).await?;
        }
        WsEnvelope::Clipboard { message } => {
            runtime.handle_received_clipboard(peer_id, message).await?;
        }
        // Taken care of by the file task.
        WsEnvelope::FileTransferStart { .. }
        | WsEnvelope::FileTransferChunk { .. }
        | WsEnvelope::FileTransferComplete { .. } => {}
        WsEnvelope::FileTransferProgress { progress } => {
            runtime
                .handle_file_transfer_progress(peer_id, progress)
                .await?;
        }
        WsEnvelope::FileTransferResult { result } => {
            runtime.handle_file_transfer_result(peer_id, result).await?;
        }
        WsEnvelope::FileTransferCancel { cancel } => {
            runtime.handle_file_transfer_cancel(peer_id, cancel).await?;
        }
        WsEnvelope::FileDragOffer { offer } => {
            runtime.handle_file_drag_offer(peer_id, offer).await?;
        }
        WsEnvelope::FileDragRelease { release } => {
            runtime.handle_file_drag_release(peer_id, release).await?;
        }
        WsEnvelope::Input { packet } => {
            runtime.handle_received_input(peer_id, packet).await?;
        }
        WsEnvelope::ControlHandoff {
            source_device_id,
            target_device_id,
            boundary,
            entry,
        } => {
            runtime
                .handle_control_handoff(
                    peer_id,
                    source_device_id,
                    target_device_id,
                    boundary,
                    entry,
                )
                .await?;
        }
        WsEnvelope::ControlHandoffAck {
            source_device_id,
            target_device_id,
            boundary,
        } => {
            runtime
                .handle_control_handoff_ack(peer_id, source_device_id, target_device_id, boundary)
                .await?;
        }
        WsEnvelope::ControlReturn {
            source_device_id,
            target_device_id,
            boundary,
            destination_device_id,
            keyboard_epoch,
            entry,
        } => {
            runtime
                .handle_control_return(
                    peer_id,
                    source_device_id,
                    target_device_id,
                    boundary,
                    destination_device_id,
                    keyboard_epoch,
                    entry,
                )
                .await?;
        }
        WsEnvelope::ControlCancel {
            source_device_id,
            reason,
        } => {
            runtime
                .handle_control_cancel(peer_id, source_device_id, reason)
                .await?;
        }
        WsEnvelope::Ping { ts } => {
            let _ = runtime.send_to_peer(peer_id, WsEnvelope::Pong { ts }).await;
        }
        WsEnvelope::Pong { .. } => {}
        WsEnvelope::Unpair => {
            tracing::info!(peer = %peer_id, "received unpair request, removing peer");
            let _ = runtime.remove_peer(peer_id).await;
        }
    }
    Ok(())
}

struct PeerSession {
    conn_id: u64,
    messages: mpsc::Receiver<WsEnvelope>,
    bulk: mpsc::Receiver<WsEnvelope>,
}

async fn open_peer_session(runtime: &AppRuntime, peer_id: &str) -> PeerSession {
    let (tx, messages) = mpsc::channel::<WsEnvelope>(PEER_MESSAGE_QUEUE_CAPACITY);
    let (bulk_tx, bulk) = mpsc::channel::<WsEnvelope>(PEER_BULK_QUEUE_CAPACITY);

    let conn_id = runtime
        .register_connection_with_bulk(peer_id.to_string(), tx.clone(), bulk_tx)
        .await;
    runtime.clear_connecting(peer_id).await;
    let _ = tx
        .send(WsEnvelope::Hello {
            device: runtime.local_card().await,
            keyboard_epoch: runtime.current_keyboard_epoch().await,
        })
        .await;

    PeerSession {
        conn_id,
        messages,
        bulk,
    }
}
