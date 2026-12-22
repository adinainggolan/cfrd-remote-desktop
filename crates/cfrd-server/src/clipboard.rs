use std::process::Stdio;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024; // 1 MiB text cap

fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
}

async fn run_read_cmd(program: &str, args: &[&str]) -> Option<String> {
    let fut = Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .output();

    let output = tokio::time::timeout(Duration::from_millis(800), fut)
        .await
        .ok()?
        .ok()?;
    if !output.status.success() {
        return None;
    }
    if output.stdout.is_empty() || output.stdout.len() > MAX_CLIPBOARD_BYTES {
        return None;
    }
    String::from_utf8(output.stdout).ok()
}

/// Read current UTF-8 text from the Ubuntu clipboard (Wayland `wl-paste` or X11 `xclip`/`xsel`).
pub async fn read_clipboard_text() -> Option<String> {
    if is_wayland() {
        if let Some(text) =
            run_read_cmd("wl-paste", &["--no-newline", "--type", "text/plain;charset=utf-8"]).await
        {
            return Some(text);
        }
        if let Some(text) = run_read_cmd("wl-paste", &["--no-newline"]).await {
            return Some(text);
        }
    }
    if let Some(text) = run_read_cmd("xclip", &["-selection", "clipboard", "-o"]).await {
        return Some(text);
    }
    run_read_cmd("xsel", &["--clipboard", "--output"]).await
}

async fn run_write_cmd(program: &str, args: &[&str], bytes: &[u8]) -> Result<()> {
    let mut child = Command::new(program)
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Failed to spawn {program}"))?;

    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(bytes).await?;
        stdin.shutdown().await?;
    }

    // `wl-copy` forks into background immediately to serve Wayland paste requests,
    // so the parent exits in a few ms. Timeout cleanly just in case an X11 helper lingers.
    let _ = tokio::time::timeout(Duration::from_millis(800), child.wait()).await;
    Ok(())
}

/// Write UTF-8 text to the Ubuntu clipboard (Wayland `wl-copy` or X11 `xclip`/`xsel`).
pub async fn write_clipboard_text(text: &str) -> Result<()> {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        bail!("Clipboard text exceeds 1 MiB limit");
    }

    if is_wayland() {
        if run_write_cmd("wl-copy", &["--type", "text/plain;charset=utf-8"], bytes)
            .await
            .is_ok()
        {
            return Ok(());
        }
        if run_write_cmd("wl-copy", &[], bytes).await.is_ok() {
            return Ok(());
        }
    }

    if run_write_cmd("xclip", &["-selection", "clipboard", "-i"], bytes)
        .await
        .is_ok()
    {
        return Ok(());
    }

    run_write_cmd("xsel", &["--clipboard", "--input"], bytes)
        .await
        .context("Tidak ditemukan utilitas clipboard Ubuntu (wl-copy / xclip / xsel)")
}
