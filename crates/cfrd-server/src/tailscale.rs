use std::net::Ipv4Addr;
use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::process::Command;
use tracing::{info, warn};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TailscaleInfo {
    pub ipv4: String,
    pub magic_dns: Option<String>,
    pub backend_state: String,
}

/// Returns true if `ip` is a valid IPv4 address inside Tailscale's RFC 6598 CGNAT range (`100.64.0.0/10`).
pub fn is_tailscale_ipv4(ip: &str) -> bool {
    let Ok(addr) = ip.trim().parse::<Ipv4Addr>() else {
        return false;
    };
    let [a, b, _, _] = addr.octets();
    a == 100 && (64..=127).contains(&b)
}

/// Resolve the `tailscale` CLI executable, checking common macOS & Windows install paths when needed.
pub fn resolve_tailscale_bin(configured: &str) -> String {
    let trimmed = configured.trim();
    if !trimmed.is_empty() && trimmed != "tailscale" {
        return trimmed.to_string();
    }

    #[cfg(target_os = "macos")]
    {
        let app_cli = "/Applications/Tailscale.app/Contents/MacOS/Tailscale";
        if std::path::Path::new(app_cli).exists() {
            return app_cli.to_string();
        }
    }

    #[cfg(target_os = "windows")]
    {
        let win_cli = r"C:\Program Files\Tailscale\tailscale.exe";
        if std::path::Path::new(win_cli).exists() {
            return win_cli.to_string();
        }
    }

    "tailscale".to_string()
}

/// Query local Tailscale status via `tailscale status --json`.
pub async fn detect_tailscale(configured_bin: &str) -> Result<TailscaleInfo> {
    let bin = resolve_tailscale_bin(configured_bin);
    let fut = Command::new(&bin)
        .args(["status", "--json"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();

    let output = tokio::time::timeout(Duration::from_secs(8), fut)
        .await
        .context("Timed out querying `tailscale status --json`")?
        .with_context(|| {
            format!(
                "Gagal menjalankan '{bin}'. Pastikan Tailscale sudah terpasang dan berjalan (https://tailscale.com/download)."
            )
        })?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "Perintah `tailscale status --json` gagal{}. Pastikan daemon Tailscale aktif.",
            if stderr.is_empty() {
                String::new()
            } else {
                format!(": {stderr}")
            }
        );
    }

    let raw = String::from_utf8(output.stdout).context("Invalid UTF-8 from tailscale status")?;
    parse_tailscale_status_json(&raw)
}

pub fn parse_tailscale_status_json(raw: &str) -> Result<TailscaleInfo> {
    let val: serde_json::Value =
        serde_json::from_str(raw).context("Gagal mem-parsing JSON dari `tailscale status --json`")?;

    let backend_state = val
        .get("BackendState")
        .and_then(|v| v.as_str())
        .unwrap_or("Unknown")
        .to_string();

    if !backend_state.eq_ignore_ascii_case("Running") {
        bail!(
            "Tailscale belum terhubung (state='{backend_state}'). Jalankan `tailscale up` terlebih dahulu."
        );
    }

    let self_obj = val
        .get("Self")
        .context("Field `Self` tidak ditemukan pada output `tailscale status --json`")?;

    let ipv4 = self_obj
        .get("TailscaleIPs")
        .and_then(|v| v.as_array())
        .and_then(|arr| {
            arr.iter()
                .filter_map(|x| x.as_str())
                .find(|ip| is_tailscale_ipv4(ip))
        })
        .map(str::to_string)
        .context("IPv4 Tailscale (100.64.0.0/10) tidak ditemukan pada perangkat ini.")?;

    let magic_dns = self_obj
        .get("DNSName")
        .and_then(|v| v.as_str())
        .map(|s| s.trim().trim_end_matches('.').to_string())
        .filter(|s| !s.is_empty());

    Ok(TailscaleInfo {
        ipv4,
        magic_dns,
        backend_state,
    })
}

/// Configure `tailscale serve --bg --https=443 http://127.0.0.1:<local_port>` so clients
/// inside the tailnet can connect over TLS (`wss://<machine>.<tailnet>.ts.net/ws`).
pub async fn start_tailscale_serve(configured_bin: &str, local_port: u16) -> Result<()> {
    let bin = resolve_tailscale_bin(configured_bin);
    let target = format!("http://127.0.0.1:{local_port}");
    info!("Configuring Tailscale Serve (HTTPS/WSS) -> {target}");

    let fut = Command::new(&bin)
        .args(["serve", "--bg", "--https=443", &target])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .output();

    let output = tokio::time::timeout(Duration::from_secs(15), fut)
        .await
        .context("Timed out running `tailscale serve`")?
        .with_context(|| format!("Gagal menjalankan '{bin} serve'"))?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr).trim().to_string();
        bail!(
            "`tailscale serve` gagal ({stderr}). Pastikan fitur HTTPS Certificates aktif di Tailscale Admin Console, atau jalankan tanpa `--tailscale-serve` untuk mode P2P langsung."
        );
    }

    Ok(())
}

/// Remove the background `tailscale serve` HTTPS proxy on clean server shutdown.
pub async fn stop_tailscale_serve(configured_bin: &str) {
    let bin = resolve_tailscale_bin(configured_bin);
    info!("Stopping Tailscale Serve HTTPS proxy...");
    let fut = Command::new(&bin)
        .args(["serve", "--https=443", "off"])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .output();
    match tokio::time::timeout(Duration::from_secs(8), fut).await {
        Ok(Ok(out)) if !out.status.success() => {
            let stderr = String::from_utf8_lossy(&out.stderr);
            warn!("`tailscale serve --https=443 off` returned non-zero: {}", stderr.trim());
        }
        Err(_) => warn!("Timed out stopping tailscale serve"),
        _ => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_tailscale_cgnat_range() {
        assert!(is_tailscale_ipv4("100.64.0.1"));
        assert!(is_tailscale_ipv4("100.100.50.25"));
        assert!(is_tailscale_ipv4("100.127.255.254"));
        assert!(!is_tailscale_ipv4("100.63.255.255"));
        assert!(!is_tailscale_ipv4("100.128.0.1"));
        assert!(!is_tailscale_ipv4("192.168.1.10"));
        assert!(!is_tailscale_ipv4("fd7a:115c:a1e0::1"));
    }

    #[test]
    fn parses_running_tailscale_status_json() {
        let sample = r#"{
            "BackendState": "Running",
            "Self": {
                "DNSName": "ubuntu-dev.tail12345.ts.net.",
                "TailscaleIPs": ["100.88.12.34", "fd7a:115c:a1e0::1"]
            }
        }"#;
        let info = parse_tailscale_status_json(sample).unwrap();
        assert_eq!(info.ipv4, "100.88.12.34");
        assert_eq!(
            info.magic_dns.as_deref(),
            Some("ubuntu-dev.tail12345.ts.net")
        );
        assert_eq!(info.backend_state, "Running");
    }

    #[test]
    fn rejects_stopped_tailscale_status() {
        let sample = r#"{
            "BackendState": "NeedsLogin",
            "Self": { "TailscaleIPs": [] }
        }"#;
        assert!(parse_tailscale_status_json(sample).is_err());
    }
}
