mod client;

use anyhow::{Context, Result};
use clap::{Parser, Subcommand};
use client::LocalAgentClient;
use crabpaste_core::types::{
    self, GeneratePairCodeRequest, LocalAgentInfo, OperationStatus, OutboundPairRequest,
    PairCodeResponse, PairResponse, RemovePeerRequest,
};
use crabpaste_core::{launch_embedded_agent, LaunchOptions};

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
                tracing_subscriber::EnvFilter::new("crabpastectl=info,crabpaste_core=info")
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
            let client = LocalAgentClient::from_override(local)?;
            let info: LocalAgentInfo = client.get("/api/info").await?;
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
            println!(
                "sharing        : clipboard={}, keyboard={}, mouse={}, paused={}",
                if info.share_settings.share_clipboard {
                    "on"
                } else {
                    "off"
                },
                if info.share_settings.share_keyboard {
                    "on"
                } else {
                    "off"
                },
                if info.share_settings.share_mouse {
                    "on"
                } else {
                    "off"
                },
                if info.share_settings.pause_all {
                    "yes"
                } else {
                    "no"
                }
            );
            Ok(())
        }
        Commands::Devices { local } => {
            let client = LocalAgentClient::from_override(local)?;
            let devices: Vec<types::DiscoveredPeer> = client.get("/api/discovered").await?;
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
            let client = LocalAgentClient::from_override(local)?;
            let peers: Vec<types::PeerSummary> = client.get("/api/peers").await?;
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
            let client = LocalAgentClient::from_override(local)?;
            let response: PairCodeResponse = client
                .post(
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
            let client = LocalAgentClient::from_override(local)?;
            let response: PairResponse = client
                .post("/api/pair/outbound", &OutboundPairRequest { target, code })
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
            let client = LocalAgentClient::from_override(local)?;
            let response: OperationStatus = client
                .post("/api/peers/remove", &RemovePeerRequest { device_id })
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
