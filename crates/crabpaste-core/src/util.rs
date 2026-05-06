use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::time::{SystemTime, UNIX_EPOCH};

pub fn now_epoch_s() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

pub fn random_pair_code() -> String {
    let mut rng = rand::thread_rng();
    format!("{:06}", rng.gen_range(0..1_000_000u32))
}

pub fn random_token(bytes: usize) -> String {
    let mut rng = rand::thread_rng();
    let data: Vec<u8> = (0..bytes).map(|_| rng.gen()).collect();
    URL_SAFE_NO_PAD.encode(data)
}

pub fn sanitize_dns_label(input: &str) -> String {
    let sanitized = input
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' {
                c.to_ascii_lowercase()
            } else {
                '-'
            }
        })
        .collect::<String>();
    let trimmed = sanitized.trim_matches('-');
    if trimmed.is_empty() {
        "crabpaste".to_string()
    } else {
        trimmed.chars().take(63).collect()
    }
}

pub fn choose_primary_address(addresses: &[String]) -> Option<String> {
    ranked_reachable_addresses(addresses).into_iter().next()
}

pub fn ranked_reachable_addresses(addresses: &[String]) -> Vec<String> {
    let mut addresses = addresses
        .iter()
        .filter_map(|addr| normalize_reachable_address(addr))
        .collect::<Vec<_>>();

    addresses.sort_by(|a, b| address_rank(a).cmp(&address_rank(b)).then_with(|| a.cmp(b)));
    addresses.dedup();
    addresses
}

pub fn parse_host_port(input: &str) -> Result<(String, u16)> {
    let input = input.trim();
    if let Ok(sock) = input.parse::<SocketAddr>() {
        return Ok((sock.ip().to_string(), sock.port()));
    }

    if let Some((host, port)) = input.rsplit_once(':') {
        let port: u16 = port.parse()?;
        return Ok((clean_host(host), port));
    }

    Err(anyhow!("expected HOST:PORT or IP:PORT"))
}

pub fn host_for_url(host: &str) -> String {
    let host = clean_host(host);
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host
    }
}

pub fn local_lan_ip() -> Option<IpAddr> {
    let mut candidates = Vec::new();

    if let Ok(ip) = local_ip_address::local_ip() {
        candidates.push(ip.to_string());
    }

    if let Ok(ifaces) = local_ip_address::list_afinet_netifas() {
        for (_, ip) in ifaces {
            candidates.push(ip.to_string());
        }
    }

    choose_primary_address(&candidates).and_then(|addr| addr.parse().ok())
}

pub fn local_lan_address() -> Option<String> {
    local_lan_ip().map(|ip| ip.to_string())
}

pub fn normalize_reachable_address(addr: &str) -> Option<String> {
    let clean = clean_host(addr);
    let ip: IpAddr = clean.parse().ok()?;
    is_reachable_lan_ip(&ip).then(|| ip.to_string())
}

pub fn is_reachable_lan_ip(ip: &IpAddr) -> bool {
    match ip {
        IpAddr::V4(ip) => {
            !ip.is_loopback() && !ip.is_unspecified() && !ip.is_link_local() && !ip.is_multicast()
        }
        IpAddr::V6(ip) => {
            !ip.is_loopback()
                && !ip.is_unspecified()
                && !ip.is_multicast()
                && !is_ipv6_link_local(ip)
        }
    }
}

fn clean_host(host: &str) -> String {
    host.trim()
        .trim_start_matches('[')
        .trim_start_matches('(')
        .trim_end_matches(']')
        .trim_end_matches(')')
        .to_string()
}

fn is_ipv6_link_local(ip: &std::net::Ipv6Addr) -> bool {
    (ip.segments()[0] & 0xffc0) == 0xfe80
}

fn address_rank(addr: &str) -> (u8, u8) {
    match addr.parse::<IpAddr>() {
        Ok(IpAddr::V4(ip)) => (0, ipv4_penalty(ip)),
        Ok(IpAddr::V6(_)) => (1, 0),
        Err(_) => (2, 0),
    }
}

fn ipv4_penalty(ip: Ipv4Addr) -> u8 {
    let octets = ip.octets();
    if octets == [192, 168, 137, 1] {
        20
    } else if octets[3] == 1 || octets[3] == 254 {
        10
    } else if ip.is_private() {
        0
    } else {
        5
    }
}
