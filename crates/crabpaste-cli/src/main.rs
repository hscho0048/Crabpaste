use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use crabpaste_core::config::load_or_create_state;
use crabpaste_core::types::{
    self, GeneratePairCodeRequest, LocalAgentInfo, OperationStatus, OutboundPairRequest,
    PairCodeResponse, PairResponse, RemovePeerRequest,
};
use crabpaste_core::{launch_embedded_agent, LaunchOptions};
use serde::de::DeserializeOwned;
use serde::Serialize;

#[derive(Parser, Debug)]
#[command(
    name = "crabpastectl",
    version,
    about = "Headless controller for Crabpaste"
)]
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

#[cfg(windows)]
fn setup_utf8_console() {
    unsafe {
        extern "system" {
            fn SetConsoleOutputCP(wCodePageID: u32) -> i32;
            fn SetConsoleCP(wCodePageID: u32) -> i32;
        }
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}

#[tokio::main]
async fn main() -> Result<()> {
    #[cfg(windows)]
    setup_utf8_console();

    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| {
                tracing_subscriber::EnvFilter::new("crabpaste=info,crabpaste_core=info")
            }),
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
            println!(
                "images         : {}",
                if info.device.supports_images {
                    "on"
                } else {
                    "off"
                }
            );
            println!("poll_interval  : {} ms", info.poll_interval_ms);
            Ok(())
        }
        Commands::Devices { local } => {
            let base = local_base_url(local)?;
            let devices: Vec<types::DiscoveredPeer> = get_json(&base, "/api/discovered").await?;
            if devices.is_empty() {
                println!("No devices found.");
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
                println!("No paired devices.");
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
        Commands::Pair {
            local,
            target,
            code,
        } => {
            let base = local_base_url(local)?;
            let response: PairResponse = post_json(
                &base,
                "/api/pair/outbound",
                &OutboundPairRequest { target, code },
            )
            .await?;
            println!(
                "paired         : {} ({})",
                response.responder_card.device_name, response.responder_card.device_id
            );
            println!(
                "images         : {}",
                if response.responder_card.supports_images {
                    "yes"
                } else {
                    "no"
                }
            );
            Ok(())
        }
        Commands::Unpair { local, device_id } => {
            let base = local_base_url(local)?;
            let response: OperationStatus =
                post_json(&base, "/api/peers/remove", &RemovePeerRequest { device_id }).await?;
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
    let mut agent = launch_embedded_agent(LaunchOptions {
        bind,
        port,
        name,
        poll_ms,
        disable_images,
    })
    .await?;

    let info = agent.runtime().local_info().await;
    println!("crabpastectl headless agent running");
    println!("  device_id   : {}", info.device.device_id);
    println!("  device_name : {}", info.device.device_name);
    println!("  listen      : {}", info.bind_addr);
    println!(
        "  images      : {}",
        if info.device.supports_images {
            "enabled"
        } else {
            "disabled"
        }
    );
    println!("  press ctrl+c to exit");

    tokio::signal::ctrl_c()
        .await
        .context("failed to listen for ctrl+c")?;
    tracing::info!("shutdown signal received");
    agent.shutdown().await;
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
