mod agent;
mod clipboard;
mod config;
mod discovery;
mod http_api;
mod peer;
mod types;
mod util;

use crate::agent::AppRuntime;
use crate::clipboard::start_worker;
use crate::config::{load_or_create_state, save_state};
use crate::types::{
    GeneratePairCodeRequest, LocalAgentInfo, OperationStatus, OutboundPairRequest, PairCodeResponse,
    PairResponse, RemovePeerRequest,
};
use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use serde::Serialize;
use serde::de::DeserializeOwned;
use std::time::Duration;
use tokio::net::TcpListener;

#[derive(Parser, Debug)]
#[command(name = "crabpaste", version, about = "LAN clipboard sharing agent for Windows/Linux")]
struct Cli {
    #[command(subcommand)]
    command: Commands,
}

#[derive(Subcommand, Debug)]
enum Commands {
    Run {
        #[arg(long)]
        bind: Option<String>,
        #[arg(long)]
        port: Option<u16>,
        #[arg(long)]
        name: Option<String>,
        #[arg(long)]
        poll_ms: Option<u64>,
        #[arg(long)]
        disable_images: bool,
    },
    Info {
        #[arg(long)]
        local: Option<String>,
    },
    Devices {
        #[arg(long)]
        local: Option<String>,
    },
    Peers {
        #[arg(long)]
        local: Option<String>,
    },
    PairingCode {
        #[arg(long)]
        local: Option<String>,
        #[arg(long, default_value_t = 300)]
        ttl: u64,
    },
    Pair {
        #[arg(long)]
        local: Option<String>,
        target: String,
        code: String,
    },
    Unpair {
        #[arg(long)]
        local: Option<String>,
        device_id: String,
    },
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("crabpaste=info")),
        )
        .with_target(false)
        .compact()
        .init();

    let cli = Cli::parse();

    match cli.command {
        Commands::Run {
            bind,
            port,
            name,
            poll_ms,
            disable_images,
        } => run_agent(bind, port, name, poll_ms, disable_images).await,
        Commands::Info { local } => {
            let base = local_base_url(local)?;
            let info: LocalAgentInfo = get_json(&base, "/api/info").await?;
            println!("device_id      : {}", info.device.device_id);
            println!("device_name    : {}", info.device.device_name);
            println!("bind_addr      : {}", info.bind_addr);
            println!("images         : {}", if info.device.supports_images { "on" } else { "off" });
            println!("poll_interval  : {} ms", info.poll_interval_ms);
            Ok(())
        }
        Commands::Devices { local } => {
            let base = local_base_url(local)?;
            let devices: Vec<types::DiscoveredPeer> = get_json(&base, "/api/discovered").await?;
            if devices.is_empty() {
                println!("발견된 기기가 없습니다.");
            } else {
                for device in devices {
                    let addresses = if device.addresses.is_empty() {
                        "-".to_string()
                    } else {
                        device.addresses.join(", ")
                    };
                    println!(
                        "{}\n  id={}\n  addr={}:{}\n  ips={}\n  images={}\n",
                        device.device_name,
                        device.device_id,
                        device.host,
                        device.port,
                        addresses,
                        if device.supports_images { "yes" } else { "no" }
                    );
                }
            }
            Ok(())
        }
        Commands::Peers { local } => {
            let base = local_base_url(local)?;
            let peers: Vec<types::TrustedPeer> = get_json(&base, "/api/peers").await?;
            if peers.is_empty() {
                println!("페어링된 기기가 없습니다.");
            } else {
                for peer in peers {
                    println!(
                        "{}\n  id={}\n  host_hint={}\n  port={}\n  images={}\n",
                        peer.device_name,
                        peer.device_id,
                        peer.host_hint.unwrap_or_else(|| "-".to_string()),
                        peer.port,
                        if peer.supports_images { "yes" } else { "no" }
                    );
                }
            }
            Ok(())
        }
        Commands::PairingCode { local, ttl } => {
            let base = local_base_url(local)?;
            let response: PairCodeResponse = post_json(
                &base,
                "/api/pair/code",
                &GeneratePairCodeRequest {
                    ttl_secs: Some(ttl),
                },
            )
            .await?;
            println!("pairing_code   : {}", response.code);
            println!("expires_epoch  : {}", response.expires_at_epoch_s);
            Ok(())
        }
        Commands::Pair { local, target, code } => {
            let base = local_base_url(local)?;
            let response: PairResponse = post_json(
                &base,
                "/api/pair/outbound",
                &OutboundPairRequest { target, code },
            )
            .await?;
            println!("paired         : {} ({})", response.responder_card.device_name, response.responder_card.device_id);
            println!("images         : {}", if response.responder_card.supports_images { "yes" } else { "no" });
            Ok(())
        }
        Commands::Unpair { local, device_id } => {
            let base = local_base_url(local)?;
            let response: OperationStatus = post_json(
                &base,
                "/api/peers/remove",
                &RemovePeerRequest { device_id },
            )
            .await?;
            println!("{}", response.message);
            Ok(())
        }
    }
}

async fn run_agent(
    bind: Option<String>,
    port: Option<u16>,
    name: Option<String>,
    poll_ms: Option<u64>,
    disable_images: bool,
) -> Result<()> {
    let (paths, mut persisted) = load_or_create_state()?;

    #[cfg(target_os = "windows")]
    ensure_firewall_rule(persisted.config.listen_port);

    if let Some(bind) = bind {
        persisted.config.listen_addr = bind;
    }
    if let Some(port) = port {
        persisted.config.listen_port = port;
    }
    if let Some(name) = name {
        let trimmed = name.trim();
        if !trimmed.is_empty() {
            persisted.config.device_name = trimmed.to_string();
        }
    }
    if let Some(poll_ms) = poll_ms {
        persisted.config.poll_interval_ms = poll_ms.max(100);
    }
    if disable_images {
        persisted.config.allow_images = false;
    }
    persisted.updated_at_epoch_s = util::now_epoch_s();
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
    tokio::spawn(async move {
        while let Some(event) = observed_rx.recv().await {
            clipboard_runtime.handle_local_clipboard_observed(event).await;
        }
    });

    let _discovery = discovery::start(runtime.clone()).await?;

    let connector_runtime = runtime.clone();
    tokio::spawn(async move {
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
                    if let Err(err) = peer::connect_outbound(runtime_for_peer.clone(), plan).await {
                        tracing::debug!(peer = %peer_id, "outbound connection ended: {err:#}");
                    }
                    runtime_for_peer.clear_connecting(&peer_id).await;
                });
            }
        }
    });

    let bind_addr = format!("{}:{}", persisted.config.listen_addr, persisted.config.listen_port);
    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("failed to bind {bind_addr}"))?;

    println!("crabpaste running");
    println!("  device_id   : {}", persisted.config.device_id);
    println!("  device_name : {}", persisted.config.device_name);
    println!("  listen      : {}", bind_addr);
    println!(
        "  images      : {}",
        if persisted.config.allow_images { "enabled" } else { "disabled" }
    );
    println!("  ctrl+c 로 종료");

    axum::serve(listener, http_api::router(runtime))
        .with_graceful_shutdown(async {
            let _ = tokio::signal::ctrl_c().await;
            tracing::info!("shutdown signal received");
        })
        .await
        .context("http server failed")?;

    Ok(())
}

fn local_base_url(override_url: Option<String>) -> Result<String> {
    if let Some(url) = override_url {
        if url.starts_with("http://") || url.starts_with("https://") {
            return Ok(url.trim_end_matches('/').to_string());
        }
        return Ok(format!("http://{}", url.trim_end_matches('/')));
    }

    let (_, state) = load_or_create_state()?;
    Ok(format!("http://127.0.0.1:{}", state.config.listen_port))
}

async fn get_json<T>(base: &str, path: &str) -> Result<T>
where
    T: DeserializeOwned,
{
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let response = reqwest::Client::new()
        .get(url)
        .send()
        .await
        .context("failed to reach local crabpaste agent")?;

    decode_response(response).await
}

async fn post_json<Req, Res>(base: &str, path: &str, body: &Req) -> Result<Res>
where
    Req: Serialize + ?Sized,
    Res: DeserializeOwned,
{
    let url = format!("{}{}", base.trim_end_matches('/'), path);
    let response = reqwest::Client::new()
        .post(url)
        .json(body)
        .send()
        .await
        .context("failed to reach local crabpaste agent")?;

    decode_response(response).await
}

async fn decode_response<T>(response: reqwest::Response) -> Result<T>
where
    T: DeserializeOwned,
{
    if response.status().is_success() {
        response
            .json::<T>()
            .await
            .context("failed to parse JSON response")
    } else {
        let status = response.status();
        let text = response.text().await.unwrap_or_default();
        anyhow::bail!("agent returned {status}: {text}")
    }
}

#[cfg(target_os = "windows")]
fn ensure_firewall_rule(port: u16) {
    use std::process::Command;

    let rule_name = "Crabpaste";

    // 이미 규칙이 있는지 확인
    let check = Command::new("netsh")
        .args([
            "advfirewall", "firewall", "show", "rule",
            &format!("name={rule_name}"),
        ])
        .output();

    let already_exists = check
        .map(|o| o.status.success())
        .unwrap_or(false);

    if already_exists {
        tracing::debug!("firewall rule '{rule_name}' already exists, skipping");
        return;
    }

    // 규칙 추가
    let result = Command::new("netsh")
        .args([
            "advfirewall", "firewall", "add", "rule",
            &format!("name={rule_name}"),
            "dir=in",
            "action=allow",
            "protocol=TCP",
            &format!("localport={port}"),
        ])
        .output();

    match result {
        Ok(o) if o.status.success() => {
            tracing::info!("firewall rule '{rule_name}' added for port {port}");
        }
        Ok(o) => {
            let stderr = String::from_utf8_lossy(&o.stderr);
            tracing::warn!(
                "firewall rule 추가 실패 (관리자 권한으로 실행하면 자동 설정됩니다): {stderr}"
            );
        }
        Err(e) => {
            tracing::warn!("netsh 실행 실패: {e}");
        }
    }
}
