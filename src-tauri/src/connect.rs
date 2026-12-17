// BitChord Connect helpers for the Tauri shell: mDNS discovery (one-shot
// unicast-response queries, as in desktop/src/connect/discovery.ts), the
// default-gateway candidates, and the DPAPI-encrypted pairing store. The
// pairing/session logic itself runs in the page (app/src/connect-desktop),
// byte-compatible with the phone's ConnectProtocol.kt.

use std::collections::HashMap;
use std::net::{Ipv4Addr, SocketAddr};
use std::time::Duration;

use serde_json::{json, Value};
use tauri::AppHandle;

use crate::{load_session, save_session};

const MDNS_GROUP: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
const MDNS_PORT: u16 = 5353;
const SERVICE: &str = "_bitchord._tcp.local";

fn encode_name(name: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for part in name.split('.').filter(|p| !p.is_empty()) {
        out.push(part.len() as u8);
        out.extend_from_slice(part.as_bytes());
    }
    out.push(0);
    out
}

fn encode_query() -> Vec<u8> {
    let mut out = vec![0u8; 12];
    out[4..6].copy_from_slice(&1u16.to_be_bytes()); // one question
    out.extend_from_slice(&encode_name(SERVICE));
    out.extend_from_slice(&12u16.to_be_bytes()); // PTR
    out.extend_from_slice(&0x8001u16.to_be_bytes()); // IN + unicast-response QU bit
    out
}

fn read_name(packet: &[u8], offset: usize, depth: usize) -> Option<(String, usize)> {
    let mut labels: Vec<String> = Vec::new();
    let mut at = offset;
    let mut end: Option<usize> = None;
    loop {
        if at >= packet.len() {
            return None;
        }
        let len = packet[at] as usize;
        if len == 0 {
            at += 1;
            break;
        }
        if len & 0xC0 == 0xC0 {
            if depth > 10 || at + 1 >= packet.len() {
                return None;
            }
            let pointer = (((len & 0x3F) as usize) << 8) | packet[at + 1] as usize;
            if end.is_none() {
                end = Some(at + 2);
            }
            let (rest, _) = read_name(packet, pointer, depth + 1)?;
            if !rest.is_empty() {
                labels.push(rest);
            }
            at = end.unwrap();
            break;
        }
        if at + 1 + len > packet.len() {
            return None;
        }
        labels.push(String::from_utf8_lossy(&packet[at + 1..at + 1 + len]).into_owned());
        at += 1 + len;
    }
    Some((labels.join("."), end.unwrap_or(at)))
}

struct DnsRecord {
    name: String,
    rtype: u16,
    data: Vec<u8>,
    data_at: usize,
}

fn parse_txt(data: &[u8]) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let mut at = 0;
    while at < data.len() {
        let len = data[at] as usize;
        if len == 0 {
            break;
        }
        let entry = String::from_utf8_lossy(&data[(at + 1).min(data.len())..(at + 1 + len).min(data.len())]).into_owned();
        if let Some(eq) = entry.find('=') {
            if eq > 0 {
                out.insert(entry[..eq].to_lowercase(), entry[eq + 1..].to_string());
            }
        }
        at += 1 + len;
    }
    out
}

fn parse_response(packet: &[u8], from: Ipv4Addr) -> Vec<Value> {
    let mut out = Vec::new();
    if packet.len() < 12 || (u16::from_be_bytes([packet[2], packet[3]]) & 0x8000) == 0 {
        return out;
    }
    let rd16 = |o: usize| u16::from_be_bytes([packet[o], packet[o + 1]]) as usize;
    let counts = [rd16(4), rd16(6), rd16(8), rd16(10)];
    let mut at = 12usize;
    for _ in 0..counts[0] {
        match read_name(packet, at, 0) {
            Some((_, next)) => at = next + 4,
            None => return out,
        }
    }
    let mut records: Vec<DnsRecord> = Vec::new();
    let total = counts[1] + counts[2] + counts[3];
    for _ in 0..total {
        let Some((name, next)) = read_name(packet, at, 0) else { break };
        if next + 10 > packet.len() {
            break;
        }
        let rtype = u16::from_be_bytes([packet[next], packet[next + 1]]);
        let len = u16::from_be_bytes([packet[next + 8], packet[next + 9]]) as usize;
        let data_at = next + 10;
        if data_at + len > packet.len() {
            break;
        }
        records.push(DnsRecord {
            name: name.to_lowercase(),
            rtype,
            data: packet[data_at..data_at + len].to_vec(),
            data_at,
        });
        at = data_at + len;
    }
    let svc = SERVICE.to_lowercase();
    for r in records.iter().filter(|r| r.rtype == 12 && r.name == svc) {
        let Some((instance, _)) = read_name(packet, r.data_at, 0) else { continue };
        let key = instance.to_lowercase();
        let Some(srv) = records.iter().find(|x| x.rtype == 33 && x.name == key) else { continue };
        if srv.data.len() < 6 {
            continue;
        }
        let port = u16::from_be_bytes([srv.data[4], srv.data[5]]);
        let Some((target, _)) = read_name(packet, srv.data_at + 6, 0) else { continue };
        let target = target.to_lowercase();
        let host = records
            .iter()
            .find(|x| x.rtype == 1 && x.name == target && x.data.len() == 4)
            .map(|a| format!("{}.{}.{}.{}", a.data[0], a.data[1], a.data[2], a.data[3]))
            .unwrap_or_else(|| from.to_string());
        let attrs = records
            .iter()
            .find(|x| x.rtype == 16 && x.name == key)
            .map(|t| parse_txt(&t.data))
            .unwrap_or_default();
        let name = instance
            .strip_suffix(&format!(".{svc}"))
            .unwrap_or(&instance)
            .to_string();
        out.push(json!({
            "id": attrs.get("id").map(|s| Value::String(s.clone())).unwrap_or(Value::Null),
            "name": if name.is_empty() { Value::Null } else { Value::String(name) },
            "host": host,
            "port": port,
            "via": "mdns",
        }));
    }
    out
}

pub async fn connect_browse(wait_ms: u64) -> Value {
    let wait = Duration::from_millis(wait_ms.clamp(300, 10_000));
    let run = async move {
        let socket = match tokio::net::UdpSocket::bind("0.0.0.0:0").await {
            Ok(s) => s,
            Err(_) => return Value::Array(vec![]),
        };
        let query = encode_query();
        let dest: SocketAddr = (MDNS_GROUP, MDNS_PORT).into();
        let _ = socket.send_to(&query, dest).await;
        let mut sent_second = false;
        let mut found: HashMap<String, Value> = HashMap::new();
        let deadline = tokio::time::Instant::now() + wait;
        let mut buf = [0u8; 4096];
        loop {
            let remain = deadline.saturating_duration_since(tokio::time::Instant::now());
            if remain.is_zero() {
                break;
            }
            // Slice the wait so the query can be sent twice (first packet on
            // a fresh link is often lost), as discovery.ts does.
            let slice = if sent_second {
                remain
            } else {
                remain.min(Duration::from_millis(300))
            };
            match tokio::time::timeout(slice, socket.recv_from(&mut buf)).await {
                Ok(Ok((n, addr))) => {
                    let from = match addr.ip() {
                        std::net::IpAddr::V4(v4) => v4,
                        std::net::IpAddr::V6(_) => continue,
                    };
                    for entry in parse_response(&buf[..n], from) {
                        let key = entry
                            .get("id")
                            .and_then(|v| v.as_str())
                            .map(|s| s.to_string())
                            .unwrap_or_else(|| {
                                format!(
                                    "{}:{}",
                                    entry.get("host").and_then(|v| v.as_str()).unwrap_or(""),
                                    entry.get("port").and_then(|v| v.as_u64()).unwrap_or(0)
                                )
                            });
                        found.entry(key).or_insert(entry);
                    }
                }
                Ok(Err(_)) => break,
                Err(_) => {
                    if !sent_second {
                        sent_second = true;
                        let _ = socket.send_to(&query, dest).await;
                    }
                }
            }
        }
        Value::Array(found.into_values().collect())
    };
    match tokio::time::timeout(wait + Duration::from_millis(500), run).await {
        Ok(v) => v,
        Err(_) => json!([]),
    }
}

fn primary_ipv4() -> Option<Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("8.8.8.8:80").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(v4) => Some(v4),
        std::net::IpAddr::V6(_) => None,
    }
}

pub fn connect_interfaces() -> Value {
    match primary_ipv4() {
        Some(ip) => json!([ip.to_string()]),
        None => json!([]),
    }
}

pub fn connect_gateways() -> Value {
    let mut out: Vec<String> = Vec::new();
    let mut push = |ip: String| {
        if !out.contains(&ip) {
            out.push(ip);
        }
    };
    #[cfg(windows)]
    {
        if let Ok(output) = std::process::Command::new("route")
            .args(["print", "-4", "0.0.0.0"])
            .output()
        {
            let text = String::from_utf8_lossy(&output.stdout);
            for line in text.lines() {
                let cols: Vec<&str> = line.split_whitespace().collect();
                if cols.len() >= 3 && cols[0] == "0.0.0.0" && cols[1] == "0.0.0.0" {
                    let gw = cols[2];
                    if gw.parse::<Ipv4Addr>().is_ok() {
                        push(gw.to_string());
                    }
                }
            }
        }
    }
    if let Some(ip) = primary_ipv4() {
        let o = ip.octets();
        push(format!("{}.{}.{}.1", o[0], o[1], o[2]));
    }
    if let Some(own) = primary_ipv4() {
        out.retain(|s| s != &own.to_string());
    }
    Value::Array(
        out.into_iter()
            .filter(|s| !s.starts_with("0.") && !s.starts_with("127.") && !s.starts_with("255."))
            .map(Value::String)
            .collect(),
    )
}

pub fn connect_hostname() -> String {
    std::env::var("COMPUTERNAME")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "Desktop".to_string())
}

pub fn connect_store_get(app: &AppHandle) -> Option<String> {
    load_session(app, "connect-store.dat")
}

pub fn connect_store_set(app: &AppHandle, data: String) {
    save_session(app, "connect-store.dat", &data);
}
