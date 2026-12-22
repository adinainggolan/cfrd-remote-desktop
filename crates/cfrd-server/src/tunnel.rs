use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::oneshot;
use tracing::{debug, info, warn};

use crate::config::{ServerConfig, TunnelMode};
use crate::tailscale;

/// Manages the lifecycle of a spawned `cloudflared` or `tailscale serve` tunnel.
pub struct TunnelGuard {
    child: Option<Child>,
    tailscale_serve_bin: Option<String>,
    pub public_http_url: Option<String>,
    pub public_ws_url: Option<String>,
    pub tailscale_ip: Option<String>,
    pub tailscale_dns: Option<String>,
    pub tailscale_alt_ws_url: Option<String>,
}

impl TunnelGuard {
    pub async fn start(cfg: &ServerConfig) -> Result<Self> {
        match cfg.tunnel {
            TunnelMode::None => {
                let public_http_url = cfg
                    .public_url
                    .as_deref()
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_string);
                let public_ws_url = public_http_url
                    .as_deref()
                    .map(http_to_ws_url)
                    .or_else(|| Some(format!("ws://{}:{}/ws", cfg.bind, cfg.port)));
                Ok(Self {
                    child: None,
                    tailscale_serve_bin: None,
                    public_http_url,
                    public_ws_url,
                    tailscale_ip: None,
                    tailscale_dns: None,
                    tailscale_alt_ws_url: None,
                })
            }
            TunnelMode::Quick => Self::start_quick_tunnel(cfg).await,
            TunnelMode::Named => Self::start_named_tunnel(cfg).await,
            TunnelMode::Tailscale => Self::start_tailscale_tunnel(cfg).await,
        }
    }

    async fn start_tailscale_tunnel(cfg: &ServerConfig) -> Result<Self> {
        let ts = tailscale::detect_tailscale(&cfg.tailscale_bin).await?;
        info!(
            "Tailscale active: ipv4={}, magic_dns={:?}",
            ts.ipv4, ts.magic_dns
        );

        if cfg.tailscale_serve {
            tailscale::start_tailscale_serve(&cfg.tailscale_bin, cfg.port).await?;
            let dns = ts.magic_dns.clone().unwrap_or_else(|| ts.ipv4.clone());
            let public_http_url = format!("https://{dns}");
            let public_ws_url = format!("wss://{dns}/ws");
            info!("Tailscale Serve HTTPS/WSS active: {public_ws_url}");
            Ok(Self {
                child: None,
                tailscale_serve_bin: Some(cfg.tailscale_bin.clone()),
                public_http_url: Some(public_http_url),
                public_ws_url: Some(public_ws_url),
                tailscale_ip: Some(ts.ipv4.clone()),
                tailscale_dns: ts.magic_dns,
                tailscale_alt_ws_url: Some(format!("ws://{}:{}/ws", ts.ipv4, cfg.port)),
            })
        } else {
            let direct_ws = format!("ws://{}:{}/ws", ts.ipv4, cfg.port);
            let dns_ws = ts
                .magic_dns
                .as_deref()
                .map(|d| format!("ws://{d}:{}/ws", cfg.port));
            info!("Tailscale Direct P2P (WireGuard) ready: {direct_ws}");
            Ok(Self {
                child: None,
                tailscale_serve_bin: None,
                public_http_url: None,
                public_ws_url: Some(direct_ws),
                tailscale_ip: Some(ts.ipv4),
                tailscale_dns: ts.magic_dns,
                tailscale_alt_ws_url: dns_ws,
            })
        }
    }

    async fn start_quick_tunnel(cfg: &ServerConfig) -> Result<Self> {
        let target_host = if cfg.bind == "0.0.0.0" || cfg.bind == "::" {
            "127.0.0.1"
        } else {
            cfg.bind.as_str()
        };
        let local_url = format!("http://{}:{}", target_host, cfg.port);
        info!("Starting Cloudflare Quick Tunnel -> {local_url}");

        let mut cmd = Command::new(&cfg.cloudflared_bin);
        let mut args: Vec<&str> = vec!["tunnel", "--no-autoupdate"];
        #[cfg(target_os = "android")]
        {
            // Android cellular/VPN networks frequently drop UDP QUIC; HTTP/2 over TCP is much more reliable.
            args.push("--protocol");
            args.push("http2");
        }
        args.push("--url");
        args.push(&local_url);

        cmd.args(&args)
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().with_context(|| {
            format!(
                "Failed to spawn '{}'. Make sure cloudflared is installed (https://developers.cloudflare.com/cloudflare-one/connections/connect-networks/downloads/).",
                cfg.cloudflared_bin
            )
        })?;

        let stderr = child
            .stderr
            .take()
            .context("Failed to capture cloudflared stderr")?;

        let (url_tx, url_rx) = oneshot::channel::<Result<String, String>>();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            let mut url_tx = Some(url_tx);
            let mut last_err = String::new();
            while let Ok(Some(line)) = reader.next_line().await {
                if line.contains("ERR") || line.contains("error") || line.contains("failed") {
                    warn!(target: "cloudflared", "{line}");
                    last_err = line.clone();
                } else {
                    debug!(target: "cloudflared", "{line}");
                }
                if let Some(found) = extract_trycloudflare_url(&line) {
                    if let Some(tx) = url_tx.take() {
                        let _ = tx.send(Ok(found));
                    }
                }
            }
            if let Some(tx) = url_tx.take() {
                let msg = if last_err.is_empty() {
                    "cloudflared exited before providing a tunnel URL".to_string()
                } else {
                    format!("cloudflared exited early: {last_err}")
                };
                let _ = tx.send(Err(msg));
            }
        });

        let public_http_url = match tokio::time::timeout(Duration::from_secs(30), url_rx).await {
            Ok(Ok(Ok(url))) => url,
            Ok(Ok(Err(err_msg))) => bail!("{err_msg}"),
            Ok(Err(_)) => bail!("cloudflared exited before providing a tunnel URL"),
            Err(_) => bail!("Timed out waiting for Cloudflare Quick Tunnel URL (30s)"),
        };

        let public_ws_url = http_to_ws_url(&public_http_url);
        info!("Cloudflare Quick Tunnel active: {public_http_url}");

        Ok(Self {
            child: Some(child),
            tailscale_serve_bin: None,
            public_http_url: Some(public_http_url),
            public_ws_url: Some(public_ws_url),
            tailscale_ip: None,
            tailscale_dns: None,
            tailscale_alt_ws_url: None,
        })
    }

    async fn start_named_tunnel(cfg: &ServerConfig) -> Result<Self> {
        let token = cfg.tunnel_token.as_deref().unwrap_or("").trim();
        if token.is_empty() {
            bail!(
                "Named tunnel mode requires --tunnel-token <TOKEN> or CF_TUNNEL_TOKEN environment variable."
            );
        }

        info!("Starting Cloudflare Named Tunnel (token configured)");

        let mut cmd = Command::new(&cfg.cloudflared_bin);
        let mut args: Vec<&str> = vec!["tunnel", "--no-autoupdate"];
        #[cfg(target_os = "android")]
        {
            args.push("--protocol");
            args.push("http2");
        }
        args.push("run");
        cmd.args(&args)
            .env("TUNNEL_TOKEN", token)
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .kill_on_drop(true);

        let mut child = cmd.spawn().with_context(|| {
            format!("Failed to spawn '{}'", cfg.cloudflared_bin)
        })?;

        let stderr = child
            .stderr
            .take()
            .context("Failed to capture cloudflared stderr")?;

        let (ready_tx, ready_rx) = oneshot::channel::<()>();
        tokio::spawn(async move {
            let mut reader = BufReader::new(stderr).lines();
            let mut ready_tx = Some(ready_tx);
            while let Ok(Some(line)) = reader.next_line().await {
                if line.contains("ERR") || line.contains("error") {
                    warn!(target: "cloudflared", "{line}");
                } else {
                    debug!(target: "cloudflared", "{line}");
                }
                if line.contains("Registered tunnel connection") {
                    if let Some(tx) = ready_tx.take() {
                        let _ = tx.send(());
                    }
                }
            }
        });

        match tokio::time::timeout(Duration::from_secs(20), ready_rx).await {
            Ok(Ok(())) => info!("Cloudflare Named Tunnel connection registered!"),
            Ok(Err(_)) => warn!("cloudflared exited early; verify your --tunnel-token is valid."),
            Err(_) => warn!("Timed out waiting for cloudflared registration log; tunnel may still be connecting."),
        }

        let public_http_url = cfg.public_url.clone();
        let public_ws_url = public_http_url.as_deref().map(http_to_ws_url);

        Ok(Self {
            child: Some(child),
            tailscale_serve_bin: None,
            public_http_url,
            public_ws_url,
            tailscale_ip: None,
            tailscale_dns: None,
            tailscale_alt_ws_url: None,
        })
    }

    pub async fn shutdown(&mut self) {
        if let Some(bin) = self.tailscale_serve_bin.take() {
            tailscale::stop_tailscale_serve(&bin).await;
        }
        if let Some(mut child) = self.child.take() {
            info!("Stopping cloudflared tunnel process...");
            let _ = child.kill().await;
            let _ = child.wait().await;
        }
    }
}

impl Drop for TunnelGuard {
    fn drop(&mut self) {
        if let Some(mut child) = self.child.take() {
            let _ = child.start_kill();
        }
    }
}

/// Extract a `https://<subdomain>.trycloudflare.com` URL from a cloudflared log line.
pub fn extract_trycloudflare_url(line: &str) -> Option<String> {
    let start = line.find("https://")?;
    let rest = &line[start..];
    let end = rest
        .find(|c: char| c.is_whitespace() || c == '|' || c == '"' || c == '\'')
        .unwrap_or(rest.len());
    let candidate = &rest[..end];
    if candidate.contains(".trycloudflare.com") {
        Some(candidate.trim_end_matches('/').to_string())
    } else {
        None
    }
}

pub fn http_to_ws_url(url: &str) -> String {
    let trimmed = url.trim().trim_end_matches('/');
    let base = if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else {
        format!("wss://{trimmed}")
    };

    if base.ends_with("/ws") {
        base
    } else {
        format!("{base}/ws")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_trycloudflare_url_from_log_line() {
        let line = "2026-12-02T11:00:00Z INF |  https://hello-rust-remote.trycloudflare.com  |";
        assert_eq!(
            extract_trycloudflare_url(line),
            Some("https://hello-rust-remote.trycloudflare.com".to_string())
        );
    }

    #[test]
    fn converts_http_url_to_ws() {
        assert_eq!(
            http_to_ws_url("https://desktop.example.com/"),
            "wss://desktop.example.com/ws"
        );
        assert_eq!(
            http_to_ws_url("wss://desktop.example.com/ws"),
            "wss://desktop.example.com/ws"
        );
    }
}
