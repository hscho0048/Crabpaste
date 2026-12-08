use crate::agent::AppRuntime;
use crate::types::{DiscoveredPeer, PROTOCOL_VERSION};
use crate::util::{is_reachable_lan_ip, local_lan_ip, now_epoch_s, sanitize_dns_label};
use anyhow::{Context, Result};
use mdns_sd::{ServiceDaemon, ServiceEvent, ServiceInfo};
use std::net::IpAddr;
use tokio::task::JoinHandle;

const SERVICE_TYPE: &str = "_crabpaste._tcp.local.";

pub struct DiscoveryHandle {
    _daemon: ServiceDaemon,
    task: JoinHandle<()>,
}

impl Drop for DiscoveryHandle {
    fn drop(&mut self) {
        self.task.abort();
        let _ = self._daemon.shutdown();
    }
}

pub async fn start(runtime: AppRuntime) -> Result<DiscoveryHandle> {
    let daemon = ServiceDaemon::new().context("failed to start mDNS daemon")?;

    let card = runtime.local_card().await;
    let local_ip = local_lan_ip()
        .or_else(|| local_ip_address::local_ip().ok())
        .unwrap_or(IpAddr::V4(std::net::Ipv4Addr::LOCALHOST));
    let short_id: String = card.device_id.chars().take(8).collect();
    let host_name = format!(
        "{}-{short_id}.local.",
        sanitize_dns_label(&card.device_name),
    );
    let images_flag = if card.supports_images { "1" } else { "0" };
    let proto_version = PROTOCOL_VERSION.to_string();
    let properties = [
        ("id", card.device_id.as_str()),
        ("name", card.device_name.as_str()),
        ("images", images_flag),
        ("proto", proto_version.as_str()),
    ];
    let service = ServiceInfo::new(
        SERVICE_TYPE,
        &card.device_id,
        &host_name,
        local_ip,
        card.listen_port,
        &properties[..],
    )
    .context("failed to create mDNS service registration")?
    .enable_addr_auto();

    daemon
        .register(service)
        .context("failed to register mDNS service")?;

    let browse_rx = daemon
        .browse(SERVICE_TYPE)
        .context("failed to browse mDNS service")?;

    let runtime_for_task = runtime.clone();
    let task = tokio::spawn(async move {
        while let Ok(event) = browse_rx.recv_async().await {
            match event {
                ServiceEvent::ServiceResolved(service) => {
                    let service = *service;
                    let device_id = match service.get_property_val_str("id") {
                        Some(id) => id.to_string(),
                        None => continue,
                    };
                    if device_id == runtime_for_task.local_id().await {
                        continue;
                    }

                    let device_name = service
                        .get_property_val_str("name")
                        .unwrap_or(device_id.as_str())
                        .to_string();
                    let supports_images = service
                        .get_property_val_str("images")
                        .map(|v| v == "1")
                        .unwrap_or(false);
                    let addresses = service
                        .get_addresses()
                        .iter()
                        .filter_map(|ip| {
                            let addr = ip.to_ip_addr();
                            is_reachable_lan_ip(&addr).then(|| addr.to_string())
                        })
                        .collect::<Vec<_>>();

                    let discovered = DiscoveredPeer {
                        device_id,
                        device_name,
                        service_fullname: service.get_fullname().to_string(),
                        host: service.get_hostname().to_string(),
                        addresses,
                        port: service.get_port(),
                        supports_images,
                        last_seen_epoch_s: now_epoch_s(),
                    };
                    runtime_for_task.update_discovered(discovered).await;
                }
                ServiceEvent::ServiceRemoved(_, fullname) => {
                    runtime_for_task
                        .remove_discovered_by_fullname(&fullname)
                        .await;
                }
                ServiceEvent::SearchStarted(_)
                | ServiceEvent::SearchStopped(_)
                | ServiceEvent::ServiceFound(_, _) => {}
                _ => {}
            }
        }
    });

    Ok(DiscoveryHandle {
        _daemon: daemon,
        task,
    })
}
