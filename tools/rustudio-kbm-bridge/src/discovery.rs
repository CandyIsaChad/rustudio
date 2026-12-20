use std::collections::HashSet;
use std::net::{Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::time::{Duration, Instant};

use crate::protocol::{
    decode_discover_resp, encode_simple_header, DiscoverResponse, MSG_DISCOVER_REQ,
};

#[derive(Clone, Debug)]
pub struct DiscoveredDevice {
    pub addr: SocketAddr,
    pub info: DiscoverResponse,
}

fn collect_broadcast_targets(port: u16) -> Vec<SocketAddr> {
    let mut seen = HashSet::new();
    let mut targets = Vec::new();

    let mut push_ip = |ip: Ipv4Addr| {
        if seen.insert(ip) {
            targets.push(SocketAddr::V4(SocketAddrV4::new(ip, port)));
        }
    };

    push_ip(Ipv4Addr::BROADCAST);

    for probe_target in ["192.168.1.1:80", "10.0.0.1:80", "172.16.0.1:80", "1.1.1.1:80"] {
        if let Ok(sock) = UdpSocket::bind("0.0.0.0:0") {
            if sock.connect(probe_target).is_ok() {
                if let Ok(SocketAddr::V4(local)) = sock.local_addr() {
                    let octets = local.ip().octets();
                    if octets[0] != 127 {
                        push_ip(Ipv4Addr::new(octets[0], octets[1], octets[2], 255));
                    }
                }
            }
        }
    }

    if let Ok(contents) = std::fs::read_to_string("/proc/net/fib_trie") {
        let mut prev_ip: Option<Ipv4Addr> = None;
        for line in contents.lines() {
            let trimmed = line.trim();
            if trimmed.starts_with("|-- ") || trimmed.starts_with("+-- ") {
                let candidate = trimmed[4..].split('/').next().unwrap_or("");
                if let Ok(ip) = candidate.parse::<Ipv4Addr>() {
                    prev_ip = Some(ip);
                } else {
                    prev_ip = None;
                }
            } else if trimmed == "/32 host LOCAL" {
                if let Some(ip) = prev_ip.take() {
                    let o = ip.octets();
                    if o[0] != 127 && !(o[0] == 100 && (o[1] & 0xc0) == 64) {
                        push_ip(Ipv4Addr::new(o[0], o[1], o[2], 255));
                    }
                }
            }
        }
    }

    targets
}

pub fn discover_ipads(port: u16, session_id: u32, timeout: Duration) -> Vec<DiscoveredDevice> {
    let Ok(sock) = UdpSocket::bind("0.0.0.0:0") else {
        return Vec::new();
    };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(60)));

    let targets = collect_broadcast_targets(port);
    let req = encode_simple_header(MSG_DISCOVER_REQ, 1, session_id);
    for addr in &targets {
        let _ = sock.send_to(&req, addr);
    }

    let deadline = Instant::now() + timeout;
    let mut next_retry = Instant::now() + Duration::from_millis(160);
    let mut found = Vec::new();
    let mut seen_ips = HashSet::new();
    let mut buf = [0u8; 256];

    while Instant::now() < deadline {
        if Instant::now() >= next_retry && found.is_empty() {
            for addr in &targets {
                let _ = sock.send_to(&req, addr);
            }
            next_retry = Instant::now() + Duration::from_millis(180);
        }

        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                if let Some(info) = decode_discover_resp(&buf[..n]) {
                    if seen_ips.insert(src.ip()) {
                        found.push(DiscoveredDevice { addr: src, info });
                    }
                }
            }
            Err(e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(_) => break,
        }
    }

    found
}
