use crate::agent::{AppRuntime, OutboundPlan, PEER_MESSAGE_QUEUE_CAPACITY};
use crate::types::WsEnvelope;
use crate::util::host_for_url;
use anyhow::{Context, Result};
use axum::extract::ws::{Message as AxumMessage, WebSocket};
use futures_util::{SinkExt, StreamExt};
use tokio::sync::mpsc;
use tokio_tungstenite::{
    connect_async, tungstenite::Message as ClientMessage, MaybeTlsStream, WebSocketStream,
};

pub async fn connect_outbound(runtime: AppRuntime, plan: OutboundPlan) -> Result<()> {
    let local_id = runtime.local_id().await;
    let url = format!(
        "ws://{}:{}/ws?device_id={}&token={}",
        host_for_url(&plan.address),
        plan.port,
        urlencoding::encode(&local_id),
        urlencoding::encode(&plan.outbound_token)
    );

    let (socket, _) = connect_async(&url)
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

    run_client_socket(runtime, plan.peer_id, socket).await
}

pub async fn handle_inbound_socket(
    runtime: AppRuntime,
    peer_id: String,
    socket: WebSocket,
) -> Result<()> {
    let (mut writer, mut reader) = socket.split();
    let mut rx = open_peer_session(&runtime, &peer_id).await;

    let peer_for_writer = peer_id.clone();
    let runtime_for_writer = runtime.clone();
    let writer_task = tokio::spawn(async move {
        while let Some(envelope) = rx.recv().await {
            let Some(payload) = serialize_envelope(&envelope) else {
                continue;
            };

            if writer
                .send(AxumMessage::Text(payload.into()))
                .await
                .is_err()
            {
                break;
            }
        }
        runtime_for_writer
            .unregister_connection(&peer_for_writer)
            .await;
    });

    while let Some(frame) = reader.next().await {
        match frame {
            Ok(AxumMessage::Text(text)) => {
                process_envelope(&runtime, &peer_id, text.as_str()).await?;
            }
            Ok(AxumMessage::Ping(payload)) => {
                let _ = runtime
                    .send_to_peer(
                        &peer_id,
                        WsEnvelope::Pong {
                            ts: payload.len() as u64,
                        },
                    )
                    .await;
            }
            Ok(AxumMessage::Binary(_)) | Ok(AxumMessage::Pong(_)) => {}
            Ok(AxumMessage::Close(_)) => break,
            Err(err) => {
                tracing::warn!(peer = %peer_id, "inbound websocket error: {err}");
                break;
            }
        }
    }

    writer_task.abort();
    runtime.unregister_connection(&peer_id).await;
    Ok(())
}

async fn run_client_socket<S>(
    runtime: AppRuntime,
    peer_id: String,
    socket: WebSocketStream<S>,
) -> Result<()>
where
    S: tokio::io::AsyncRead + tokio::io::AsyncWrite + Send + Unpin + 'static,
{
    let (mut writer, mut reader) = socket.split();
    let mut rx = open_peer_session(&runtime, &peer_id).await;

    let runtime_for_writer = runtime.clone();
    let peer_for_writer = peer_id.clone();
    let writer_task = tokio::spawn(async move {
        while let Some(envelope) = rx.recv().await {
            let Some(payload) = serialize_envelope(&envelope) else {
                continue;
            };

            if writer
                .send(ClientMessage::Text(payload.into()))
                .await
                .is_err()
            {
                break;
            }
        }
        runtime_for_writer
            .unregister_connection(&peer_for_writer)
            .await;
    });

    while let Some(frame) = reader.next().await {
        match frame {
            Ok(ClientMessage::Text(text)) => {
                process_envelope(&runtime, &peer_id, text.as_str()).await?;
            }
            Ok(ClientMessage::Ping(_))
            | Ok(ClientMessage::Pong(_))
            | Ok(ClientMessage::Binary(_)) => {}
            Ok(ClientMessage::Close(_)) => break,
            Ok(ClientMessage::Frame(_)) => {}
            Err(err) => {
                tracing::warn!(peer = %peer_id, "outbound websocket error: {err}");
                break;
            }
        }
    }

    writer_task.abort();
    runtime.unregister_connection(&peer_id).await;
    Ok(())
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

async fn open_peer_session(runtime: &AppRuntime, peer_id: &str) -> mpsc::Receiver<WsEnvelope> {
    let (tx, rx) = mpsc::channel::<WsEnvelope>(PEER_MESSAGE_QUEUE_CAPACITY);

    runtime
        .register_connection(peer_id.to_string(), tx.clone())
        .await;
    runtime.clear_connecting(peer_id).await;
    let _ = tx
        .send(WsEnvelope::Hello {
            device: runtime.local_card().await,
            keyboard_epoch: runtime.current_keyboard_epoch().await,
        })
        .await;

    rx
}

fn serialize_envelope(envelope: &WsEnvelope) -> Option<String> {
    match serde_json::to_string(envelope) {
        Ok(payload) => Some(payload),
        Err(err) => {
            tracing::warn!("failed to serialize outbound websocket message: {err}");
            None
        }
    }
}
