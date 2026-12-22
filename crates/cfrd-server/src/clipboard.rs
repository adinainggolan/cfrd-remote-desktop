use anyhow::{bail, Result};

#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::process::Stdio;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use std::time::Duration;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use anyhow::Context;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tokio::io::AsyncWriteExt;
#[cfg(any(target_os = "linux", target_os = "macos"))]
use tokio::process::Command;

pub const MAX_CLIPBOARD_BYTES: usize = 1024 * 1024; // 1 MiB text cap

#[cfg(target_os = "android")]
mod android_hook {
    use std::sync::{Mutex, OnceLock};

    pub type ReadFn = Box<dyn Fn() -> Option<String> + Send + Sync>;
    pub type WriteFn = Box<dyn Fn(&str) -> anyhow::Result<()> + Send + Sync>;

    static HOOKS: OnceLock<Mutex<(Option<ReadFn>, Option<WriteFn>)>> = OnceLock::new();

    fn hooks() -> &'static Mutex<(Option<ReadFn>, Option<WriteFn>)> {
        HOOKS.get_or_init(|| Mutex::new((None, None)))
    }

    pub fn set(read_fn: ReadFn, write_fn: WriteFn) {
        if let Ok(mut guard) = hooks().lock() {
            *guard = (Some(read_fn), Some(write_fn));
        }
    }

    pub fn read() -> Option<String> {
        hooks().lock().ok()?.0.as_ref().and_then(|f| f())
    }

    pub fn write(text: &str) -> anyhow::Result<()> {
        let guard = hooks()
            .lock()
            .map_err(|_| anyhow::anyhow!("Clipboard hook lock poisoned"))?;
        if let Some(f) = guard.1.as_ref() {
            f(text)
        } else {
            anyhow::bail!("Clipboard Android belum terhubung")
        }
    }
}

#[cfg(target_os = "android")]
pub fn set_android_clipboard_hooks(
    read_fn: impl Fn() -> Option<String> + Send + Sync + 'static,
    write_fn: impl Fn(&str) -> Result<()> + Send + Sync + 'static,
) {
    android_hook::set(Box::new(read_fn), Box::new(write_fn));
}

#[cfg(target_os = "linux")]
fn is_wayland() -> bool {
    std::env::var_os("WAYLAND_DISPLAY").is_some()
        || std::env::var("XDG_SESSION_TYPE")
            .map(|v| v.eq_ignore_ascii_case("wayland"))
            .unwrap_or(false)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

#[cfg(any(target_os = "linux", target_os = "macos"))]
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

    let _ = tokio::time::timeout(Duration::from_millis(800), child.wait()).await;
    Ok(())
}

/// Read current UTF-8 text from the host OS clipboard (Ubuntu / Windows / macOS).
pub async fn read_clipboard_text() -> Option<String> {
    #[cfg(target_os = "linux")]
    {
        if is_wayland() {
            if let Some(text) = run_read_cmd(
                "wl-paste",
                &["--no-newline", "--type", "text/plain;charset=utf-8"],
            )
            .await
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

    #[cfg(target_os = "macos")]
    {
        run_read_cmd("pbpaste", &[]).await
    }

    #[cfg(target_os = "windows")]
    {
        tokio::task::spawn_blocking(read_windows_clipboard)
            .await
            .ok()
            .flatten()
    }

    #[cfg(target_os = "android")]
    {
        tokio::task::spawn_blocking(android_hook::read)
            .await
            .ok()
            .flatten()
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "android"
    )))]
    {
        None
    }
}

/// Write UTF-8 text to the host OS clipboard (Ubuntu / Windows / macOS).
pub async fn write_clipboard_text(text: &str) -> Result<()> {
    let bytes = text.as_bytes();
    if bytes.len() > MAX_CLIPBOARD_BYTES {
        bail!("Clipboard text exceeds 1 MiB limit");
    }

    #[cfg(target_os = "linux")]
    {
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
            .context("Tidak ditemukan utilitas clipboard Linux (wl-copy / xclip / xsel)")
    }

    #[cfg(target_os = "macos")]
    {
        run_write_cmd("pbcopy", &[], bytes)
            .await
            .context("Gagal menulis clipboard macOS (pbcopy)")
    }

    #[cfg(target_os = "windows")]
    {
        let owned = text.to_string();
        tokio::task::spawn_blocking(move || write_windows_clipboard(&owned))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
    }

    #[cfg(target_os = "android")]
    {
        let owned = text.to_string();
        tokio::task::spawn_blocking(move || android_hook::write(&owned))
            .await
            .map_err(|e| anyhow::anyhow!("{e}"))?
    }

    #[cfg(not(any(
        target_os = "linux",
        target_os = "macos",
        target_os = "windows",
        target_os = "android"
    )))]
    {
        bail!("Clipboard tidak didukung di OS ini")
    }
}

#[cfg(target_os = "windows")]
fn read_windows_clipboard() -> Option<String> {
    use std::ptr;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, GetClipboardData, OpenClipboard,
    };
    use windows_sys::Win32::System::Memory::{GlobalLock, GlobalUnlock};

    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            return None;
        }
        let hdata = GetClipboardData(CF_UNICODETEXT);
        let result = if !hdata.is_null() {
            let ptr_u16 = GlobalLock(hdata) as *const u16;
            if !ptr_u16.is_null() {
                let mut len = 0usize;
                let max_units = MAX_CLIPBOARD_BYTES / 2;
                while len < max_units && *ptr_u16.add(len) != 0 {
                    len += 1;
                }
                let slice = std::slice::from_raw_parts(ptr_u16, len);
                let text = String::from_utf16_lossy(slice);
                GlobalUnlock(hdata);
                if text.is_empty() { None } else { Some(text) }
            } else {
                None
            }
        } else {
            None
        };
        CloseClipboard();
        result
    }
}

#[cfg(target_os = "windows")]
fn write_windows_clipboard(text: &str) -> Result<()> {
    use std::ptr;
    use windows_sys::Win32::Foundation::GlobalFree;
    use windows_sys::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows_sys::Win32::System::Memory::{GlobalAlloc, GlobalLock, GlobalUnlock, GMEM_MOVEABLE};

    const CF_UNICODETEXT: u32 = 13;
    let mut wide: Vec<u16> = text.encode_utf16().collect();
    wide.push(0);
    let byte_len = wide.len() * 2;

    unsafe {
        if OpenClipboard(ptr::null_mut()) == 0 {
            bail!("Win32 OpenClipboard failed");
        }
        EmptyClipboard();
        let hmem = GlobalAlloc(GMEM_MOVEABLE, byte_len);
        if hmem.is_null() {
            CloseClipboard();
            bail!("Win32 GlobalAlloc failed");
        }
        let dst = GlobalLock(hmem) as *mut u16;
        if dst.is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            bail!("Win32 GlobalLock failed");
        }
        ptr::copy_nonoverlapping(wide.as_ptr(), dst, wide.len());
        GlobalUnlock(hmem);
        if SetClipboardData(CF_UNICODETEXT, hmem).is_null() {
            GlobalFree(hmem);
            CloseClipboard();
            bail!("Win32 SetClipboardData failed");
        }
        CloseClipboard();
    }
    Ok(())
}
