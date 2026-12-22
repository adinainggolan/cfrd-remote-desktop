use std::net::Ipv4Addr;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscalePeer {
    pub hostname: String,
    pub dns_name: Option<String>,
    pub ipv4: String,
    pub os: String,
    pub online: bool,
}

#[derive(Debug, Clone, Default)]
pub struct TailscaleStatus {
    pub available: bool,
    pub running: bool,
    pub self_ip: Option<String>,
    pub self_dns: Option<String>,
    pub peers: Vec<TailscalePeer>,
    pub error: Option<String>,
}

/// Returns true if `host` is an IPv4 address inside Tailscale's CGNAT range (`100.64.0.0/10`).
pub fn is_tailscale_ipv4(host: &str) -> bool {
    let Ok(addr) = host.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    let [a, b, _, _] = addr.octets();
    a == 100 && (64..=127).contains(&b)
}

/// Returns true if `host` looks like a Tailscale MagicDNS hostname (`*.ts.net`).
pub fn is_tailscale_magic_dns(host: &str) -> bool {
    let h = host.trim().trim_end_matches('.').to_ascii_lowercase();
    h.ends_with(".ts.net") && h.len() > ".ts.net".len()
}

/// Build the CFRD WebSocket URL for a selected Tailscale peer.
pub fn build_peer_ws_url(peer: &TailscalePeer, port: u16, use_serve_https: bool) -> String {
    if use_serve_https {
        if let Some(dns) = &peer.dns_name {
            if !dns.is_empty() {
                return format!("wss://{dns}/ws");
            }
        }
    }
    format!("ws://{}:{port}/ws", peer.ipv4)
}

#[cfg(not(target_os = "android"))]
fn resolve_tailscale_bin() -> &'static str {
    #[cfg(target_os = "macos")]
    {
        let app_cli = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
        if std::path::Path::new(app_cli).exists() {
            return app_cli;
        }
    }
    #[cfg(target_os = "windows")]
    {
        let win_cli = r"C:\Program Files\Tailscale\tailscale.exe";
        if std::path::Path::new(win_cli).exists() {
            return win_cli;
        }
    }
    "tailscale"
}

/// Query local Tailscale daemon for status and peers (blocking; call on a background thread).
pub fn query_local_tailscale_status() -> TailscaleStatus {
    #[cfg(target_os = "android")]
    {
        TailscaleStatus {
            available: false,
            running: false,
            self_ip: None,
            self_dns: None,
            peers: Vec::new(),
            error: Some(
                "Di Android, aktifkan aplikasi Tailscale VPN lalu ketik IP Tailscale server (100.x.y.z) atau hostname .ts.net di bawah."
                    .to_string(),
            ),
        }
    }

    #[cfg(not(target_os = "android"))]
    {
        use std::process::{Command, Stdio};

        let bin = resolve_tailscale_bin();
        let output = match Command::new(bin)
            .args(["status", "--json"])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .output()
        {
            Ok(out) => out,
            Err(_) => {
                return TailscaleStatus {
                    available: false,
                    running: false,
                    self_ip: None,
                    self_dns: None,
                    peers: Vec::new(),
                    error: Some(
                        "CLI Tailscale tidak ditemukan. Pastikan Tailscale terpasang, atau ketik IP 100.x.y.z secara manual."
                            .to_string(),
                    ),
                };
            }
        };

        if !output.status.success() {
            let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
            return TailscaleStatus {
                available: true,
                running: false,
                self_ip: None,
                self_dns: None,
                peers: Vec::new(),
                error: Some(if stderr.is_empty() {
                    "Daemon Tailscale belum aktif.".to_string()
                } else {
                    format!("Tailscale belum aktif: {stderr}")
                }),
            };
        }

        let raw = String::from_utf8_lossy(&output.stdout);
        parse_client_tailscale_status(&raw)
    }
}

pub fn parse_client_tailscale_status(raw: &str) -> TailscaleStatus {
    let Ok(val) = serde_json::from_str::<serde_json::Value>(raw) else {
        return TailscaleStatus {
            available: true,
            running: false,
            error: Some("Gagal membaca status JSON Tailscale.".to_string()),
            ..Default::default()
        };
    };

    let state = val
        .get("BackendState")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown");
    let running = state.eq_ignore_ascii_case("Running");

    let self_obj = val.get("Self");
    let self_ip = self_obj
        .and_then(|s| s.get("TailscaleIPs"))
        .and_then(|v| v.as_array())
        .and_then(|arr| arr.iter().filter_map(|x| x.as_str()).find(|ip| is_tailscale_ipv4(ip)))
        .map(str::to_string);
    let self_dns = self_obj
        .and_then(|s| s.get("DNSName"))
        .and_then(|v| v.as_str())
        .map(|s| s.trim().trim_end_matches('.').to_string())
        .filter(|s| !s.is_empty());

    let mut peers = Vec::new();
    if let Some(peer_map) = val.get("Peer").and_then(|v| v.as_object()) {
        for (_key, p) in peer_map {
            let Some(ipv4) = p
                .get("TailscaleIPs")
                .and_then(|v| v.as_array())
                .and_then(|arr| {
                    arr.iter()
                        .filter_map(|x| x.as_str())
                        .find(|ip| is_tailscale_ipv4(ip))
                })
                .map(str::to_string)
            else {
                continue;
            };

            let dns_name = p
                .get("DNSName")
                .and_then(|v| v.as_str())
                .map(|s| s.trim().trim_end_matches('.').to_string())
                .filter(|s| !s.is_empty());
            let hostname = p
                .get("HostName")
                .and_then(|v| v.as_str())
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .or_else(|| {
                    dns_name
                        .as_deref()
                        .and_then(|d| d.split('.').next())
                        .map(str::to_string)
                })
                .unwrap_or_else(|| ipv4.clone());
            let os = p
                .get("OS")
                .and_then(|v| v.as_str())
                .unwrap_or("unknown")
                .to_string();
            let online = p.get("Online").and_then(|v| v.as_bool()).unwrap_or(false);

            peers.push(TailscalePeer {
                hostname,
                dns_name,
                ipv4,
                os,
                online,
            });
        }
    }

    peers.sort_by(|a, b| {
        b.online
            .cmp(&a.online)
            .then_with(|| a.hostname.to_lowercase().cmp(&b.hostname.to_lowercase()))
    });

    let error = if !running {
        Some(format!(
            "Tailscale belum terhubung (state: {state}). Jalankan `tailscale up`."
        ))
    } else {
        None
    };

    TailscaleStatus {
        available: true,
        running,
        self_ip,
        self_dns,
        peers,
        error,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recognizes_tailscale_ips_and_magic_dns() {
        assert!(is_tailscale_ipv4("100.64.0.1"));
        assert!(is_tailscale_ipv4("100.127.255.254"));
        assert!(!is_tailscale_ipv4("100.63.0.1"));
        assert!(!is_tailscale_ipv4("100.128.0.1"));
        assert!(is_tailscale_magic_dns("ubuntu-box.tail99ab.ts.net"));
        assert!(is_tailscale_magic_dns("mac-studio.tail99ab.ts.net."));
        assert!(!is_tailscale_magic_dns("remote.example.com"));
    }

    #[test]
    fn parses_peers_and_builds_urls() {
        let raw = r#"{
            "BackendState": "Running",
            "Self": {
                "DNSName": "laptop.tail123.ts.net.",
                "TailscaleIPs": ["100.70.1.2"]
            },
            "Peer": {
                "k1": {
                    "HostName": "win-office",
                    "DNSName": "win-office.tail123.ts.net.",
                    "TailscaleIPs": ["100.70.2.10"],
                    "OS": "windows",
                    "Online": false
                },
                "k2": {
                    "HostName": "ubuntu-dev",
                    "DNSName": "ubuntu-dev.tail123.ts.net.",
                    "TailscaleIPs": ["100.70.2.20", "fd7a:115c::20"],
                    "OS": "linux",
                    "Online": true
                }
            }
        }"#;
        let status = parse_client_tailscale_status(raw);
        assert!(status.running);
        assert_eq!(status.self_ip.as_deref(), Some("100.70.1.2"));
        assert_eq!(status.peers.len(), 2);
        // Online peer sorted first
        assert_eq!(status.peers[0].hostname, "ubuntu-dev");
        assert!(status.peers[0].online);
        assert_eq!(
            build_peer_ws_url(&status.peers[0], 8443, false),
            "ws://100.70.2.20:8443/ws"
        );
        assert_eq!(
            build_peer_ws_url(&status.peers[0], 8443, true),
            "wss://ubuntu-dev.tail123.ts.net/ws"
        );
    }
}
