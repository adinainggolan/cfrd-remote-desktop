use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::TcpStream;

pub const DEVELOPER_NAME: &str = "Adi Nainggolan";
pub const DEVELOPER_HANDLE: &str = "@adinainggolan";
pub const GITHUB_REPO: &str = "adinainggolan/cfrd-remote-desktop";
pub const GITHUB_URL: &str = "https://github.com/adinainggolan/cfrd-remote-desktop";
pub const RELEASES_URL: &str = "https://github.com/adinainggolan/cfrd-remote-desktop/releases";
pub const ISSUES_NEW_URL: &str = "https://github.com/adinainggolan/cfrd-remote-desktop/issues/new";
pub const KOFI_URL: &str = "https://ko-fi.com/adinainggolan";
pub const PAYPAL_URL: &str = "https://paypal.me/prp1402";

#[derive(Debug, Clone)]
pub struct BugReportDraft {
    pub title: String,
    pub category: String,
    pub description: String,
    pub include_system_info: bool,
    pub app_version: String,
    pub language: String,
    pub connection_state: String,
    pub transport_mode: String,
    pub display_info: String,
    pub last_error: Option<String>,
}

/// Format a clean Markdown bug report body (never includes passwords, tokens, or private domains).
pub fn format_bug_report_markdown(draft: &BugReportDraft) -> String {
    let desc = if draft.description.trim().is_empty() {
        "_(Please describe the bug and steps to reproduce here)_".to_string()
    } else {
        draft.description.trim().to_string()
    };

    let mut body = format!(
        "### Bug Category\n{}\n\n### Description & Steps to Reproduce\n{}\n",
        draft.category.trim(),
        desc
    );

    if draft.include_system_info {
        body.push_str("\n### Environment & Diagnostics (Auto-Collected)\n");
        body.push_str(&format!("- **App**: CFRD Client `v{}`\n", draft.app_version));
        body.push_str(&format!(
            "- **OS / Arch**: `{}` / `{}`\n",
            std::env::consts::OS,
            std::env::consts::ARCH
        ));
        body.push_str(&format!("- **Language**: `{}`\n", draft.language));
        body.push_str(&format!("- **Transport**: `{}`\n", draft.transport_mode));
        body.push_str(&format!("- **Session State**: `{}`\n", draft.connection_state));
        if !draft.display_info.trim().is_empty() {
            body.push_str(&format!("- **Display / Stream**: `{}`\n", draft.display_info.trim()));
        }
        if let Some(err) = draft.last_error.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
            let truncated: String = err.chars().take(300).collect();
            body.push_str(&format!("- **Last Error**: `{truncated}`\n"));
        }
    }

    body
}

/// Build a pre-filled GitHub New Issue URL ready to submit directly in the browser.
pub fn build_github_issue_url(draft: &BugReportDraft) -> String {
    let raw_title = draft.title.trim();
    let issue_title = if raw_title.is_empty() {
        format!("[Bug][{}] ", draft.category.trim())
    } else if raw_title.starts_with('[') {
        raw_title.to_string()
    } else {
        format!("[Bug][{}] {}", draft.category.trim(), raw_title)
    };

    let body = format_bug_report_markdown(draft);
    let mut query = url::form_urlencoded::Serializer::new(String::new());
    query.append_pair("labels", "bug");
    query.append_pair("title", &issue_title);
    query.append_pair("body", &body);
    format!("{ISSUES_NEW_URL}?{}", query.finish())
}

/// Launch an external `https://` URL in the user's default browser on Desktop OSes.
pub fn open_external_url(url: &str) -> bool {
    if !(url.starts_with("https://") || url.starts_with("http://")) {
        return false;
    }
    #[cfg(target_os = "windows")]
    {
        if std::process::Command::new("rundll32.exe")
            .args(["url.dll,FileProtocolHandler", url])
            .spawn()
            .is_ok()
        {
            return true;
        }
        return std::process::Command::new("explorer.exe")
            .arg(url)
            .spawn()
            .is_ok();
    }
    #[cfg(target_os = "macos")]
    {
        return std::process::Command::new("open").arg(url).spawn().is_ok();
    }
    #[cfg(all(unix, not(target_os = "macos"), not(target_os = "android")))]
    {
        return std::process::Command::new("xdg-open")
            .arg(url)
            .spawn()
            .is_ok();
    }
    #[cfg(target_os = "android")]
    {
        let _ = url;
        false
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateInfo {
    pub current_version: String,
    pub latest_tag: String,
    pub release_title: String,
    pub release_url: String,
    pub download_url: String,
    pub has_update: bool,
}

#[derive(Debug, Clone)]
pub enum UpdateCheckState {
    Idle,
    Checking,
    Ready(UpdateInfo),
    Error(String),
}

pub fn parse_semver(raw: &str) -> Option<(u32, u32, u32, u32)> {
    let cleaned = raw.trim().trim_start_matches(['v', 'V']);
    let without_build = cleaned.split('+').next()?;
    let (core, rev_part) = match without_build.split_once('-') {
        Some((c, r)) => (c, Some(r)),
        None => (without_build, None),
    };
    let mut parts = core.split('.');
    let major = parts.next()?.parse::<u32>().ok()?;
    let minor = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let patch = parts.next().unwrap_or("0").parse::<u32>().ok()?;
    let rev = rev_part
        .and_then(|r| r.trim().parse::<u32>().ok())
        .unwrap_or(0);
    Some((major, minor, patch, rev))
}

pub fn is_newer_version(latest: &str, current: &str) -> bool {
    match (parse_semver(latest), parse_semver(current)) {
        (Some(l), Some(c)) => l > c,
        _ => false,
    }
}

fn platform_asset_keyword() -> &'static str {
    if cfg!(target_os = "android") {
        "cfrd-client-android-arm64.apk"
    } else if cfg!(target_os = "windows") {
        "cfrd-client-windows-x86_64.exe"
    } else if cfg!(target_os = "macos") {
        "CFRD-macOS-universal.dmg"
    } else {
        "cfrd-client-linux-x86_64"
    }
}

pub fn parse_github_release_json(body: &str, current_version: &str) -> Result<UpdateInfo> {
    let val: serde_json::Value =
        serde_json::from_str(body).context("Invalid JSON from GitHub Releases API")?;

    let latest_tag = val
        .get("tag_name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .context("Missing tag_name in GitHub release response")?
        .to_string();

    let release_title = val
        .get("name")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&latest_tag)
        .to_string();

    let release_url = val
        .get("html_url")
        .and_then(|v| v.as_str())
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(RELEASES_URL)
        .to_string();

    let want_asset = platform_asset_keyword();
    let download_url = val
        .get("assets")
        .and_then(|v| v.as_array())
        .and_then(|assets| {
            assets.iter().find_map(|a| {
                let name = a.get("name")?.as_str()?;
                if name.eq_ignore_ascii_case(want_asset) {
                    a.get("browser_download_url")?.as_str().map(str::to_string)
                } else {
                    None
                }
            })
        })
        .unwrap_or_else(|| release_url.clone());

    let has_update = is_newer_version(&latest_tag, current_version);

    Ok(UpdateInfo {
        current_version: current_version.to_string(),
        latest_tag,
        release_title,
        release_url,
        download_url,
        has_update,
    })
}

fn decode_chunked_body(raw: &[u8]) -> Result<Vec<u8>> {
    let mut out = Vec::with_capacity(raw.len());
    let mut pos = 0usize;
    while pos < raw.len() {
        let Some(rel_end) = raw[pos..].windows(2).position(|w| w == b"\r\n") else {
            break;
        };
        let line = std::str::from_utf8(&raw[pos..pos + rel_end]).unwrap_or("");
        let size_hex = line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16)
            .context("Failed to parse HTTP chunked transfer size")?;
        pos += rel_end + 2;
        if chunk_len == 0 {
            break;
        }
        if pos + chunk_len > raw.len() {
            out.extend_from_slice(&raw[pos..]);
            break;
        }
        out.extend_from_slice(&raw[pos..pos + chunk_len]);
        pos += chunk_len;
        if raw.get(pos..pos + 2) == Some(b"\r\n") {
            pos += 2;
        }
    }
    Ok(out)
}

fn extract_http_json_body(raw: &[u8]) -> Result<String> {
    let split = raw
        .windows(4)
        .position(|w| w == b"\r\n\r\n")
        .context("Malformed HTTP response from api.github.com")?;
    let header_str = String::from_utf8_lossy(&raw[..split]);
    let status_line = header_str.lines().next().unwrap_or("");
    let status_code = status_line
        .split_whitespace()
        .nth(1)
        .and_then(|s| s.parse::<u16>().ok())
        .unwrap_or(0);
    if status_code != 200 {
        bail!("GitHub API HTTP {status_code}");
    }

    let is_chunked = header_str
        .to_ascii_lowercase()
        .contains("transfer-encoding: chunked");
    let body_raw = &raw[split + 4..];
    let body_bytes = if is_chunked {
        decode_chunked_body(body_raw)?
    } else {
        body_raw.to_vec()
    };
    String::from_utf8(body_bytes).context("Non-UTF8 body from GitHub API")
}

async fn https_get_github_latest() -> Result<String> {
    crate::init_tls_provider();
    let req = format!(
        "GET /repos/{GITHUB_REPO}/releases/latest HTTP/1.1\r\n\
Host: api.github.com\r\n\
User-Agent: CFRD/{}\r\n\
Accept: application/vnd.github+json\r\n\
Accept-Encoding: identity\r\n\
Connection: close\r\n\r\n",
        env!("CARGO_PKG_VERSION")
    );

    let tcp = tokio::time::timeout(
        Duration::from_secs(8),
        TcpStream::connect("api.github.com:443"),
    )
    .await
    .context("Timeout connecting to api.github.com")?
    .context("Failed to connect to api.github.com")?;

    let mut response_buf = Vec::with_capacity(16 * 1024);

    #[cfg(not(windows))]
    {
        use std::sync::Arc;
        use tokio_rustls::rustls::{ClientConfig, RootCertStore};
        use tokio_rustls::TlsConnector;

        let mut roots = RootCertStore::empty();
        roots.extend(webpki_roots::TLS_SERVER_ROOTS.iter().cloned());
        let cfg = ClientConfig::builder()
            .with_root_certificates(roots)
            .with_no_client_auth();
        let connector = TlsConnector::from(Arc::new(cfg));
        let server_name =
            tokio_rustls::rustls::pki_types::ServerName::try_from("api.github.com")
                .context("Invalid TLS server name")?;
        let mut tls = tokio::time::timeout(
            Duration::from_secs(8),
            connector.connect(server_name, tcp),
        )
        .await
        .context("TLS handshake timeout")?
        .context("TLS handshake failed")?;

        tls.write_all(req.as_bytes()).await?;
        tls.flush().await?;
        let _ = tokio::time::timeout(Duration::from_secs(8), tls.read_to_end(&mut response_buf))
            .await
            .context("Timeout reading GitHub release response")??;
    }

    #[cfg(windows)]
    {
        let connector = tokio_native_tls::TlsConnector::from(
            native_tls::TlsConnector::new().context("Failed to initialize Windows TLS")?,
        );
        let mut tls = tokio::time::timeout(
            Duration::from_secs(8),
            connector.connect("api.github.com", tcp),
        )
        .await
        .context("TLS handshake timeout")?
        .context("TLS handshake failed")?;

        tls.write_all(req.as_bytes()).await?;
        tls.flush().await?;
        let _ = tokio::time::timeout(Duration::from_secs(8), tls.read_to_end(&mut response_buf))
            .await
            .context("Timeout reading GitHub release response")??;
    }

    extract_http_json_body(&response_buf)
}

/// Check GitHub Releases API for a newer version of CFRD.
pub async fn check_github_update() -> Result<UpdateInfo> {
    let body = https_get_github_latest().await?;
    parse_github_release_json(&body, env!("CARGO_PKG_VERSION"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_semantic_versions_accurately() {
        assert!(is_newer_version("v0.5.1", "0.5.0"));
        assert!(is_newer_version("v0.5.0-1", "0.5.0"));
        assert!(is_newer_version("v0.5.0", "0.4.1"));
        assert!(is_newer_version("0.4.2", "0.4.1"));
        assert!(is_newer_version("v1.0.0", "0.9.9"));
        assert!(!is_newer_version("v0.5.1", "0.5.1"));
        assert!(!is_newer_version("v0.5.0", "0.5.1"));
    }

    #[test]
    fn parses_github_release_payload_and_chunked_encoding() {
        let json = r#"{
            "tag_name": "v0.5.0",
            "name": "CFRD v0.5.0",
            "html_url": "https://github.com/adinainggolan/cfrd-remote-desktop/releases/tag/v0.5.0",
            "assets": [
                {
                    "name": "cfrd-client-linux-x86_64",
                    "browser_download_url": "https://example.com/linux"
                },
                {
                    "name": "cfrd-client-windows-x86_64.exe",
                    "browser_download_url": "https://example.com/win"
                },
                {
                    "name": "cfrd-client-android-arm64.apk",
                    "browser_download_url": "https://example.com/apk"
                }
            ]
        }"#;
        let info = parse_github_release_json(json, "0.4.1").unwrap();
        assert!(info.has_update);
        assert_eq!(info.latest_tag, "v0.5.0");

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n5\r\nhello\r\n6\r\n world\r\n0\r\n\r\n";
        assert_eq!(extract_http_json_body(chunked).unwrap(), "hello world");
    }

    #[test]
    fn builds_prefilled_github_bug_report_url_safely() {
        let draft = BugReportDraft {
            title: "Keyboard shift issue & lag".into(),
            category: "Keyboard / Touch".into(),
            description: "Pressing Shift+? did not send question mark.".into(),
            include_system_info: true,
            app_version: "0.4.1".into(),
            language: "ID".into(),
            connection_state: "Connected".into(),
            transport_mode: "Cloudflare Tunnel".into(),
            display_info: "1920x1080 @ 60fps".into(),
            last_error: Some("none".into()),
        };
        let url = build_github_issue_url(&draft);
        assert!(url.starts_with(ISSUES_NEW_URL));
        assert!(url.contains("labels=bug"));
        assert!(url.contains("Keyboard+shift+issue+%26+lag"));
        assert!(url.contains("v0.4.1"));
    }
}
