use crate::agent::{AppRuntime, OutboundPlan, PEER_MESSAGE_QUEUE_CAPACITY};
use crate::types::WsEnvelope;
use crate::util::host_for_url;
use anyhow::{Context, Result};
use axum::extract::ws::{Message as AxumMessage, WebSocket};
use futures_util::{Sink, SinkExt, Stream, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async_with_config,
    tungstenite::{protocol::WebSocketConfig, Message as ClientMessage},
    MaybeTlsStream,
};

/// Largest envelope either side accepts. Clipboard images travel as a single
/// frame, and the library's 16 MiB frame default dropped the whole connection.
pub(crate) const MAX_WS_MESSAGE_BYTES: usize = 64 * 1024 * 1024;

enum IncomingFrame {
    Text(String),
    Close,
    Ignore,
}

trait WsMessageCodec: Sized + Send + 'static {
    type Error: std::fmt::Display + Send;
    fn text_message(payload: String) -> Self;
    fn decode_frame(self) -> IncomingFrame;
}

impl WsMessageCodec for AxumMessage {
    type Error = axum::Error;

    fn text_message(payload: String) -> Self {
        AxumMessage::Text(payload.into())
    }

    fn decode_frame(self) -> IncomingFrame {
        match self {
            AxumMessage::Text(text) => IncomingFrame::Text(text.to_string()),
            AxumMessage::Close(_) => IncomingFrame::Close,
            AxumMessage::Ping(_) | AxumMessage::Pong(_) | AxumMessage::Binary(_) => {
                IncomingFrame::Ignore
            }
        }
    }
}

impl WsMessageCodec for ClientMessage {
    type Error = tokio_tungstenite::tungstenite::Error;

    fn text_message(payload: String) -> Self {
        ClientMessage::Text(payload.into())
    }

    fn decode_frame(self) -> IncomingFrame {
        match self {
            ClientMessage::Text(text) => IncomingFrame::Text(text.to_string()),
            ClientMessage::Close(_) => IncomingFrame::Close,
            ClientMessage::Ping(_)
            | ClientMessage::Pong(_)
            | ClientMessage::Binary(_)
            | ClientMessage::Frame(_) => IncomingFrame::Ignore,
        }
    }
}

pub async fn connect_outbound(runtime: AppRuntime, plan: OutboundPlan) -> Result<()> {
    let local_id = runtime.local_id().await;
    let host = host_for_url(&plan.address);
    let url = format!(
        "ws://{host}:{}/ws?device_id={}&token={}",
        plan.port,
        urlencoding::encode(&local_id),
        urlencoding::encode(&plan.outbound_token)
    );
    let redacted_url = format!(
        "ws://{host}:{}/ws?device_id={}&token=<redacted>",
        plan.port,
        urlencoding::encode(&local_id),
    );

    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_WS_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_WS_MESSAGE_BYTES));
    let (socket, _) = connect_async_with_config(&url, Some(config), false)
        .await
        .with_context(|| format!("outbound websocket connect failed: {redacted_url}"))?;

    // Same reason as the server side: Nagle batching the tiny mouse-move
    // frames is what makes the remote cursor stutter. Never fail a working
    // connection over this.
    if let MaybeTlsStream::Plain(stream) = socket.get_ref() {
        if let Err(err) = stream.set_nodelay(true) {
            tracing::trace!("failed to set TCP_NODELAY on outbound connection: {err}");
        }
    }

    run_peer_session::<_, ClientMessage>(runtime, plan.peer_id, socket, "outbound").await
}

pub async fn handle_inbound_socket(
    runtime: AppRuntime,
    peer_id: String,
    socket: WebSocket,
) -> Result<()> {
    run_peer_session::<_, AxumMessage>(runtime, peer_id, socket, "inbound").await
}

async fn run_peer_session<S, M>(
    runtime: AppRuntime,
    peer_id: String,
    socket: S,
    direction: &'static str,
) -> Result<()>
where
    S: Sink<M, Error = M::Error> + Stream<Item = Result<M, M::Error>> + Unpin + Send + 'static,
    M: WsMessageCodec,
{
    let (mut writer, mut reader) = socket.split();
    let (conn_id, mut rx) = open_peer_session(&runtime, &peer_id).await;
    let (writer_done_tx, mut writer_done_rx) = tokio::sync::oneshot::channel::<()>();

    let writer_task = tokio::spawn(async move {
        while let Some(envelope) = rx.recv().await {
            let Some(payload) = serialize_envelope(&envelope) else {
                continue;
            };

            if writer.send(M::text_message(payload)).await.is_err() {
                break;
            }
        }
        let _ = writer_done_tx.send(());
    });

    let mut session_error = None;
    loop {
        tokio::select! {
            _ = &mut writer_done_rx => break,
            frame = reader.next() => {
                let Some(frame) = frame else {
                    break;
                };
                match frame {
                    Ok(msg) => match msg.decode_frame() {
                        IncomingFrame::Text(text) => {
                            if let Err(err) = process_envelope(&runtime, &peer_id, text.as_str()).await {
                                session_error = Some(err);
                                break;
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
    runtime
        .unregister_connection_session(&peer_id, conn_id)
        .await;
    match session_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

async fn process_envelope(runtime: &AppRuntime, peer_id: &str, text: &str) -> Result<()> {
    let envelope: WsEnvelope = serde_json::from_str(text).context("invalid websocket envelope")?;
    match envelope {
        WsEnvelope::Hello {
            device,
            keyboard_epoch,
        } => {
            runtime.note_peer_keyboard_epoch(keyboard_epoch).await;
            runtime.note_peer_hello(device).await?;
        }
        WsEnvelope::Clipboard { message } => {
            runtime.handle_received_clipboard(peer_id, message).await?;
        }
        WsEnvelope::FileTransferStart { transfer } => {
            runtime
                .handle_file_transfer_start(peer_id, transfer)
                .await?;
        }
        WsEnvelope::FileTransferChunk { chunk } => {
            runtime.handle_file_transfer_chunk(peer_id, chunk).await?;
        }
        WsEnvelope::FileTransferComplete { complete } => {
            runtime
                .handle_file_transfer_complete(peer_id, complete)
                .await?;
        }
        WsEnvelope::Input { packet } => {
            runtime.handle_received_input(peer_id, packet).await?;
        }
        WsEnvelope::SecureInput { packet } => {
            runtime
                .handle_received_secure_input(peer_id, packet)
                .await?;
        }
        WsEnvelope::ControlHandoff {
            source_device_id,
            target_device_id,
            boundary,
        } => {
            runtime
                .handle_control_handoff(peer_id, source_device_id, target_device_id, boundary)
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
        } => {
            runtime
                .handle_control_return(
                    peer_id,
                    source_device_id,
                    target_device_id,
                    boundary,
                    destination_device_id,
                    keyboard_epoch,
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

async fn open_peer_session(
    runtime: &AppRuntime,
    peer_id: &str,
) -> (u64, mpsc::Receiver<WsEnvelope>) {
    let (tx, rx) = mpsc::channel::<WsEnvelope>(PEER_MESSAGE_QUEUE_CAPACITY);

    let conn_id = runtime
        .register_connection(peer_id.to_string(), tx.clone())
        .await;
    runtime.clear_connecting(peer_id).await;
    let _ = tx
        .send(WsEnvelope::Hello {
            device: runtime.local_card().await,
            keyboard_epoch: runtime.current_keyboard_epoch().await,
        })
        .await;

    (conn_id, rx)
}

fn serialize_envelope(envelope: &WsEnvelope) -> Option<String> {
    match serde_json::to_string(envelope) {
        // The receiver would drop the connection, and remote control with it.
        Ok(payload) if payload.len() > MAX_WS_MESSAGE_BYTES => {
            tracing::warn!(
                bytes = payload.len(),
                "skipped a message larger than the websocket limit"
            );
            None
        }
        Ok(payload) => Some(payload),
        Err(err) => {
            tracing::warn!("failed to serialize websocket envelope: {err}");
            None
        }
    }
}
