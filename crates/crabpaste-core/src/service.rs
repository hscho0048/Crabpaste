use crate::agent::AppRuntime;
use crate::clipboard::start_worker;
use crate::config::{load_or_create_state, save_state};
use crate::discovery::{self, DiscoveryHandle};
use crate::http_api;
use anyhow::{Context, Result};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::oneshot;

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
    _discovery: DiscoveryHandle,
    shutdown_tx: Option<oneshot::Sender<()>>,
    server_task: Option<tokio::task::JoinHandle<()>>,
    clipboard_bridge_task: Option<tokio::task::JoinHandle<()>>,
    connector_task: Option<tokio::task::JoinHandle<()>>,
}

impl RunningAgent {
    pub fn runtime(&self) -> AppRuntime {
        self.runtime.clone()
    }

    pub fn listen_port(&self) -> u16 {
        self.listen_port
    }

    pub fn local_base_url(&self) -> String {
        format!("http://127.0.0.1:{}", self.listen_port)
    }

    pub async fn shutdown(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }

        if let Some(handle) = self.server_task.take() {
            let _ = handle.await;
        }

        if let Some(handle) = self.clipboard_bridge_task.take() {
            handle.abort();
        }

        if let Some(handle) = self.connector_task.take() {
            handle.abort();
        }
    }
}

impl Drop for RunningAgent {
    fn drop(&mut self) {
        if let Some(tx) = self.shutdown_tx.take() {
            let _ = tx.send(());
        }

        if let Some(handle) = self.server_task.take() {
            handle.abort();
        }

        if let Some(handle) = self.clipboard_bridge_task.take() {
            handle.abort();
        }

        if let Some(handle) = self.connector_task.take() {
            handle.abort();
        }
    }
}

pub async fn launch_embedded_agent(options: LaunchOptions) -> Result<RunningAgent> {
    let (paths, mut persisted) = load_or_create_state()?;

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
    persisted.updated_at_epoch_s = crate::util::now_epoch_s();
    save_state(&paths, &persisted)?;

    let (observed_tx, mut observed_rx) = tokio::sync::mpsc::unbounded_channel();
    let clipboard = start_worker(
        Duration::from_millis(persisted.config.poll_interval_ms),
        persisted.config.allow_images,
        observed_tx,
    )
    .context("failed to start clipboard polling worker")?;

    let runtime = AppRuntime::new(paths, persisted.clone(), clipboard);

    let clipboard_runtime = runtime.clone();
    let clipboard_bridge_task = tokio::spawn(async move {
        while let Some(event) = observed_rx.recv().await {
            clipboard_runtime
                .handle_local_clipboard_observed(event)
                .await;
        }
    });

    let discovery = discovery::start(runtime.clone()).await?;

    let connector_runtime = runtime.clone();
    let connector_task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(Duration::from_secs(3));
        loop {
            interval.tick().await;
            let plans = connector_runtime.desired_outbound_plans().await;
            for plan in plans {
                if !connector_runtime.mark_connecting(&plan.peer_id).await {
                    continue;
                }
                let runtime_for_peer = connector_runtime.clone();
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
    });

    let bind_addr = format!(
        "{}:{}",
        persisted.config.listen_addr, persisted.config.listen_port
    );
    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;
    let listen_port = listener
        .local_addr()
        .context("failed to read bound local address")?
        .port();

    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();
    let router = http_api::router(runtime.clone());
    let server_task = tokio::spawn(async move {
        if let Err(err) = axum::serve(listener, router)
            .with_graceful_shutdown(async {
                let _ = shutdown_rx.await;
            })
            .await
        {
            tracing::warn!("crabpaste http server stopped with error: {err}");
        }
    });

    Ok(RunningAgent {
        runtime,
        listen_port,
        _discovery: discovery,
        shutdown_tx: Some(shutdown_tx),
        server_task: Some(server_task),
        clipboard_bridge_task: Some(clipboard_bridge_task),
        connector_task: Some(connector_task),
    })
}
