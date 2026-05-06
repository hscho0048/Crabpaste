use anyhow::{anyhow, Result};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use rand::Rng;
use std::net::SocketAddr;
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
    let mut ipv4 = Vec::new();
    let mut fallback = Vec::new();

    for addr in addresses {
        match addr.parse::<std::net::IpAddr>() {
            Ok(std::net::IpAddr::V4(ip)) if !ip.is_loopback() => ipv4.push(addr.clone()),
            Ok(ip) if !ip.is_loopback() => fallback.push(addr.clone()),
            _ => {}
        }
    }

    ipv4.sort();
    fallback.sort();
    ipv4.into_iter()
        .next()
        .or_else(|| fallback.into_iter().next())
}

pub fn parse_host_port(input: &str) -> Result<(String, u16)> {
    if let Ok(sock) = input.parse::<SocketAddr>() {
        return Ok((sock.ip().to_string(), sock.port()));
    }

    if let Some((host, port)) = input.rsplit_once(':') {
        let port: u16 = port.parse()?;
        return Ok((host.to_string(), port));
    }

    Err(anyhow!("expected HOST:PORT or IP:PORT"))
}

pub fn host_for_url(host: &str) -> String {
    if host.contains(':') && !host.starts_with('[') {
        format!("[{host}]")
    } else {
        host.to_string()
    }
}
