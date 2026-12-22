use crate::agent::AppRuntime;
use crate::clipboard::{start_worker, ClipboardObserved};
use crate::config::{load_or_create_state, save_state, PersistedState};
use crate::discovery::{self, DiscoveryHandle};
use crate::http_api;
use crate::input::{self, CapturedInput};
use crate::util::now_epoch_s;
use anyhow::{Context, Result};
use axum::serve::ListenerExt;
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};

#[derive(Debug, Clone, Default)]
pub struct LaunchOptions {
    pub bind: Option<String>,
    pub port: Option<u16>,
    pub name: Option<String>,
    pub poll_ms: Option<u64>,
    pub disable_images: bool,
}

pub struct RunningAgent {
    runtime: AppRuntime,
    listen_port: u16,
    discovery: Option<DiscoveryHandle>,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: Option<tokio::task::JoinHandle<()>>,
    clipboard_bridge_task: Option<tokio::task::JoinHandle<()>>,
    input_capture_shutdown_tx: Option<oneshot::Sender<()>>,
    input_capture_task: Option<tokio::task::JoinHandle<()>>,
    input_bridge_task: Option<tokio::task::JoinHandle<()>>,
    connector_task: Option<tokio::task::JoinHandle<()>>,
}

impl RunningAgent {
    pub fn runtime(&self) -> AppRuntime {
        self.runtime.clone()
    }

    pub fn listen_port(&self) -> u16 {
        self.listen_port
    }

    pub fn discovery_active(&self) -> bool {
        self.discovery.is_some()
    }

    fn abort_background_tasks(&mut self) {
        input::set_remote_control_enabled(false);
        self.discovery.take();
        self.runtime.shutdown_clipboard();

        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }

        if let Some(handle) = self.clipboard_bridge_task.take() {
            handle.abort();
        }

        if let Some(tx) = self.input_capture_shutdown_tx.take() {
            let _ = tx.send(());
        }

        if let Some(handle) = self.input_bridge_task.take() {
            handle.abort();
        }

        if let Some(handle) = self.connector_task.take() {
            handle.abort();
        }
    }

    pub async fn shutdown(&mut self) {
        self.abort_background_tasks();

        if let Some(handle) = self.server_task.take() {
            let _ = handle.await;
        }

        if let Some(handle) = self.input_capture_task.take() {
            let _ = handle.await;
        }
    }
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        self.abort_background_tasks();

        if let Some(handle) = self.server_task.take() {
            handle.abort();
        }

        if let Some(handle) = self.input_capture_task.take() {
            handle.abort();
        }
    }
}

pub async fn launch_embedded_agent(options: LaunchOptions) -> Result<RunningAgent> {
    input::prepare_process();
    let (paths, mut persisted) = load_or_create_state()?;
    apply_launch_options(&mut persisted, options);
    save_state(&paths, &persisted)?;

    let (observed_tx, observed_rx) = mpsc::unbounded_channel();
    let clipboard = start_worker(
        Duration::from_millis(persisted.config.poll_interval_ms),
        persisted.config.allow_images,
        observed_tx,
    )
    .context("failed to start clipboard polling worker")?;

    let runtime = AppRuntime::new(paths, persisted.clone(), clipboard);
    let clipboard_bridge_task = spawn_clipboard_bridge(runtime.clone(), observed_rx);
    let (input_tx, input_rx) = mpsc::unbounded_channel();
    let (input_capture_shutdown_tx, input_capture_shutdown_rx) = oneshot::channel();
    let input_capture_task =
        spawn_input_capture_watchdog(runtime.clone(), input_tx, input_capture_shutdown_rx);
    let input_bridge_task = spawn_input_bridge(runtime.clone(), input_rx);
    // Bind the server before advertising, so discovery and hello messages
    // carry the actual port even when the configured one was taken.
    let (listen_port, shutdown_tx, server_task) = spawn_http_server(
        runtime.clone(),
        &persisted.config.listen_addr,
        persisted.config.listen_port,
    )
    .await?;
    if listen_port != persisted.config.listen_port {
        runtime.set_actual_listen_port(listen_port).await;
    }
    let discovery = match discovery::start(runtime.clone()).await {
        Ok(handle) => Some(handle),
        Err(err) => {
            tracing::warn!(
                "mDNS discovery is unavailable, continuing without LAN discovery: {err:#}"
            );
            None
        }
    };
    let connector_task = spawn_connector_loop(runtime.clone());

    Ok(RunningAgent {
        runtime,
        listen_port,
        discovery,
        shutdown_tx: Some(shutdown_tx),
        server_task: Some(server_task),
        clipboard_bridge_task: Some(clipboard_bridge_task),
        input_capture_shutdown_tx: Some(input_capture_shutdown_tx),
        input_capture_task: Some(input_capture_task),
        input_bridge_task: Some(input_bridge_task),
        connector_task: Some(connector_task),
    })
}

fn apply_launch_options(persisted: &mut PersistedState, options: LaunchOptions) {
    if let Some(bind) = options.bind {
        persisted.config.listen_addr = bind;
    }
    if let Some(port) = options.port {
        persisted.config.listen_port = port;
    }
    if let Some(name) = options.name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            persisted.config.device_name = trimmed.to_string();
        }
    }
    if let Some(poll_ms) = options.poll_ms {
        persisted.config.poll_interval_ms = poll_ms.max(100);
    }
    if options.disable_images {
        persisted.config.allow_images = false;
    }
    persisted.updated_at_epoch_s = now_epoch_s();
}

fn spawn_clipboard_bridge(
    runtime: AppRuntime,
    mut observed_rx: mpsc::UnboundedReceiver<ClipboardObserved>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(event) = observed_rx.recv().await {
            runtime.handle_local_clipboard_observed(event).await;
        }
    })
}

fn spawn_input_bridge(
    runtime: AppRuntime,
    mut input_rx: mpsc::UnboundedReceiver<CapturedInput>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        while let Some(event) = input_rx.recv().await {
            runtime.handle_local_input_captured(event).await;
        }
    })
}

fn spawn_input_capture_watchdog(
    runtime: AppRuntime,
    input_tx: mpsc::UnboundedSender<CapturedInput>,
    mut shutdown_rx: oneshot::Receiver<()>,
) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut default_desktop_active =
            tokio::task::spawn_blocking(input::is_default_input_desktop_active)
                .await
                .unwrap_or(true);
        let mut capture_available = true;
        loop {
            let tx_for_capture = input_tx.clone();
            let start_result =
                tokio::task::spawn_blocking(move || input::start_capture(tx_for_capture))
                    .await
                    .unwrap_or_else(|err| {
                        Err(anyhow::anyhow!("input capture task panicked: {err}"))
                    });
            let mut capture = match start_result {
                Ok(handle) => {
                    capture_available = true;
                    tracing::debug!("input capture started");
                    Some(handle)
                }
                Err(err) => {
                    input::set_remote_control_enabled(false);
                    if capture_available {
                        capture_available = false;
                        runtime
                            .handle_input_interrupted("input_capture_unavailable")
                            .await;
                    }
                    tracing::warn!("input capture is unavailable, retrying: {err:#}");
                    None
                }
            };

            loop {
                tokio::select! {
                    _ = &mut shutdown_rx => {
                        input::set_remote_control_enabled(false);
                        if let Some(handle) = capture.take() {
                            let _ = tokio::task::spawn_blocking(move || drop(handle)).await;
                        }
                        return;
                    }
                    _ = tokio::time::sleep(Duration::from_secs(1)) => {
                        let is_default_desktop_active =
                            tokio::task::spawn_blocking(input::is_default_input_desktop_active)
                                .await
                                .unwrap_or(default_desktop_active);
                        if is_default_desktop_active != default_desktop_active {
                            default_desktop_active = is_default_desktop_active;
                            let reason = if is_default_desktop_active {
                                "input_desktop_restored"
                            } else {
                                "secure_input_desktop"
                            };
                            input::set_remote_control_enabled(false);
                            runtime.handle_input_interrupted(reason).await;
                            if is_default_desktop_active {
                                spawn_input_recovery_retries(
                                    runtime.clone(),
                                    "input_desktop_restored_retry",
                                );
                            }
                        }

                        let Some(handle) = capture.as_ref() else {
                            break;
                        };
                        if handle.is_finished() {
                            input::set_remote_control_enabled(false);
                            capture_available = false;
                            runtime.handle_input_interrupted("input_capture_stopped").await;
                            tracing::warn!("input capture stopped unexpectedly, restarting");
                            break;
                        }
                        if input::repair_silent_hooks() {
                            tracing::info!("input hooks went silent, installing them again");
                        }
                    }
                }
            }

            if let Some(handle) = capture.take() {
                let _ = tokio::task::spawn_blocking(move || drop(handle)).await;
            }
            tokio::select! {
                _ = &mut shutdown_rx => {
                    input::set_remote_control_enabled(false);
                    return;
                }
                _ = tokio::time::sleep(Duration::from_secs(2)) => {}
            }
        }
    })
}

fn spawn_input_recovery_retries(runtime: AppRuntime, reason: &'static str) {
    tokio::spawn(async move {
        for delay_ms in [300_u64, 1_000, 2_000] {
            tokio::time::sleep(Duration::from_millis(delay_ms)).await;
            runtime.retry_input_recovery(reason).await;
        }
    });
}

fn spawn_connector_loop(runtime: AppRuntime) -> tokio::task::JoinHandle<()> {
    tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3));
        loop {
            interval.tick().await;
            runtime.send_heartbeats().await;
            for plan in runtime.desired_outbound_plans().await {
                if !runtime.mark_connecting(&plan.peer_id).await {
                    continue;
                }

                let runtime_for_peer = runtime.clone();
                tokio::spawn(async move {
                    let peer_id = plan.peer_id.clone();
                    if let Err(err) =
                        crate::peer::connect_outbound(runtime_for_peer.clone(), plan).await
                    {
                        tracing::debug!(peer = %peer_id, "outbound connection ended: {err:#}");
                    }
                    runtime_for_peer.clear_connecting(&peer_id).await;
                });
            }
        }
    })
}

async fn spawn_http_server(
    runtime: AppRuntime,
    listen_addr: &str,
    listen_port: u16,
) -> Result<(u16, oneshot::Sender<()>, tokio::task::JoinHandle<()>)> {
    let bind_addr = format!("{listen_addr}:{listen_port}");
    let listener = match TcpListener::bind(&bind_addr).await {
        Ok(listener) => listener,
        // Configured port taken (usually a stale Crabpaste instance): fall
        // back to an ephemeral port so the app still opens and works; mDNS
        // advertises the real port to peers.
        Err(err) if listen_port != 0 => {
            tracing::warn!("failed to bind {bind_addr} ({err}); falling back to an ephemeral port");
            TcpListener::bind(format!("{listen_addr}:0"))
                .await
                .with_context(|| format!("failed to bind {listen_addr} on any port"))?
        }
        Err(err) => {
            return Err(err).with_context(|| format!("failed to bind {bind_addr}"));
        }
    };
    let listen_port = listener
        .local_addr()
        .context("failed to read bound local address")?
        .port();

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let router = http_api::router(runtime);
    // Mouse moves arrive as ~250 tiny frames/sec; Nagle would batch them and,
    // against Windows delayed ACK, turn the injected cursor into stalls and
    // jumps.
    let listener = listener.tap_io(|stream| {
        if let Err(err) = stream.set_nodelay(true) {
            tracing::trace!("failed to set TCP_NODELAY on inbound connection: {err}");
        }
    });
    let server_task = tokio::spawn(async move {
        if let Err(err) = axum::serve(
            listener,
            router.into_make_service_with_connect_info::<std::net::SocketAddr>(),
        )
        .with_graceful_shutdown(async {
            let _ = shutdown_rx.await;
        })
        .await
        {
            tracing::warn!("crabpaste http server stopped with error: {err}");
        }
    });

    Ok((listen_port, shutdown_tx, server_task))
}
