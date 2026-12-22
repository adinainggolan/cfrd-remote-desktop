#[cfg(target_os = "linux")]
use std::time::Duration;

use anyhow::{bail, Result};
#[cfg(any(target_os = "linux", target_os = "macos"))]
use anyhow::Context;
use tokio::sync::watch;
use tracing::info;
#[cfg(target_os = "linux")]
use tracing::{debug, warn};

#[cfg(target_os = "linux")]
use tokio::io::AsyncWriteExt;
#[cfg(target_os = "linux")]
use tokio::process::Command;
#[cfg(target_os = "linux")]
use zbus::zvariant::OwnedValue;

/// Holds an active OS idle/suspend inhibitor until dropped or released.
pub struct IdleInhibitor {
    #[cfg(target_os = "linux")]
    conn: Option<zbus::Connection>,
    #[cfg(target_os = "linux")]
    cookie: Option<u32>,
    #[cfg(target_os = "macos")]
    caffeinate: Option<std::process::Child>,
}

impl IdleInhibitor {
    /// Prevent OS from auto-locking or auto-suspending while remote desktop server is running.
    pub async fn acquire() -> Self {
        #[cfg(target_os = "linux")]
        {
            if let Ok(conn) = zbus::Connection::session().await {
                // Flags: 4 = suspend, 8 = idle -> 12 prevents idle auto-lock & suspend
                match conn
                    .call_method(
                        Some("org.gnome.SessionManager"),
                        "/org/gnome/SessionManager",
                        Some("org.gnome.SessionManager"),
                        "Inhibit",
                        &("cfrd-server", 0u32, "Remote desktop session active", 12u32),
                    )
                    .await
                {
                    Ok(reply) => {
                        if let Ok(cookie) = reply.body().deserialize::<u32>() {
                            info!("Acquired GNOME idle/suspend inhibitor (cookie={cookie})");
                            return Self {
                                conn: Some(conn),
                                cookie: Some(cookie),
                            };
                        }
                    }
                    Err(err) => {
                        debug!("GNOME SessionManager.Inhibit unavailable: {err}");
                    }
                }
            }
            Self {
                conn: None,
                cookie: None,
            }
        }
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::System::Power::{
                SetThreadExecutionState, ES_CONTINUOUS, ES_DISPLAY_REQUIRED, ES_SYSTEM_REQUIRED,
            };
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED);
            }
            info!("Acquired Windows display/system idle inhibitor");
            Self {}
        }
        #[cfg(target_os = "macos")]
        {
            let pid = std::process::id().to_string();
            let child = std::process::Command::new("caffeinate")
                .args(["-d", "-i", "-w", &pid])
                .spawn()
                .ok();
            if child.is_some() {
                info!("Acquired macOS caffeinate idle inhibitor");
            }
            Self { caffeinate: child }
        }
        #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
        {
            Self {}
        }
    }

    pub async fn release(&mut self) {
        #[cfg(target_os = "linux")]
        if let (Some(conn), Some(cookie)) = (self.conn.take(), self.cookie.take()) {
            let _ = conn
                .call_method(
                    Some("org.gnome.SessionManager"),
                    "/org/gnome/SessionManager",
                    Some("org.gnome.SessionManager"),
                    "Uninhibit",
                    &(cookie,),
                )
                .await;
        }
        #[cfg(target_os = "windows")]
        {
            use windows_sys::Win32::System::Power::{SetThreadExecutionState, ES_CONTINUOUS};
            unsafe {
                SetThreadExecutionState(ES_CONTINUOUS);
            }
        }
        #[cfg(target_os = "macos")]
        if let Some(mut child) = self.caffeinate.take() {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

/// Spawn a reliable background monitor tracking whether the Ubuntu desktop session is locked.
/// Queries the real initial lock state before returning so connecting clients always receive accurate state.
pub async fn spawn_lock_monitor() -> watch::Receiver<bool> {
    let initial_status = query_lock_status().await;
    if initial_status.locked {
        info!(
            "Initial desktop lock state: LOCKED (source={})",
            initial_status.source
        );
    }

    #[allow(unused_variables)]
    let (tx, rx) = watch::channel(initial_status.locked);

    #[cfg(target_os = "linux")]
    tokio::spawn(async move {
        let mut session_bus = zbus::Connection::session().await.ok();
        let mut system_bus = zbus::Connection::system().await.ok();
        let mut cached_sid = detect_graphical_session_id().await;
        let mut last_locked = initial_status.locked;

        loop {
            tokio::time::sleep(Duration::from_millis(250)).await;

            if session_bus.is_none() {
                session_bus = zbus::Connection::session().await.ok();
            }
            if system_bus.is_none() {
                system_bus = zbus::Connection::system().await.ok();
            }
            if cached_sid.is_none() {
                cached_sid = detect_graphical_session_id().await;
            }

            let status = query_lock_status_with(
                session_bus.as_ref(),
                system_bus.as_ref(),
                cached_sid.as_deref(),
            )
            .await;

            if status.locked != last_locked {
                last_locked = status.locked;
                if status.locked {
                    info!("Desktop lock state changed: LOCKED (source={})", status.source);
                } else {
                    info!("Desktop lock state changed: UNLOCKED");
                }
                let _ = tx.send(status.locked);
            }
        }
    });

    rx
}

#[derive(Debug, Clone)]
pub struct LockStatus {
    pub locked: bool,
    pub source: &'static str,
}

pub async fn is_screen_locked() -> bool {
    query_lock_status().await.locked
}

pub async fn query_lock_status() -> LockStatus {
    #[cfg(target_os = "linux")]
    {
        let session_bus = zbus::Connection::session().await.ok();
        let system_bus = zbus::Connection::system().await.ok();
        let sid = detect_graphical_session_id().await;
        query_lock_status_with(session_bus.as_ref(), system_bus.as_ref(), sid.as_deref()).await
    }
    #[cfg(not(target_os = "linux"))]
    {
        LockStatus {
            locked: false,
            source: "non-linux",
        }
    }
}

/// Checks ALL authoritative lock indicators on Ubuntu GNOME Wayland/X11 using logical OR (`||`):
/// 1. `org.gnome.Shell.ScreenShield` -> `GetActive()` (direct from gnome-shell)
/// 2. `org.gnome.ScreenSaver` -> `GetActive()` (GNOME ScreenSaver daemon)
/// 3. `org.gnome.Shell` -> property `Mode` (`lock-screen` / `unlock-dialog` / `gdm`)
/// 4. `org.freedesktop.login1.Session` -> `LockedHint == true` OR `Active == false`
#[cfg(target_os = "linux")]
async fn query_lock_status_with(
    session_bus: Option<&zbus::Connection>,
    system_bus: Option<&zbus::Connection>,
    sid: Option<&str>,
) -> LockStatus {
    if let Some(conn) = session_bus {
        // 1. Direct gnome-shell ScreenShield
        if call_screensaver_get_active(conn, "org.gnome.Shell.ScreenShield").await == Some(true) {
            return LockStatus {
                locked: true,
                source: "gnome-shell-screenshield",
            };
        }

        // 2. GNOME ScreenSaver service
        if call_screensaver_get_active(conn, "org.gnome.ScreenSaver").await == Some(true) {
            return LockStatus {
                locked: true,
                source: "gnome-screensaver",
            };
        }

        // 3. GNOME Shell Mode property ("ubuntu"/"user" when unlocked, "unlock-dialog"/"lock-screen" when locked)
        if let Some(mode) = get_gnome_shell_mode(conn).await {
            if mode.contains("lock") || mode.contains("unlock") || mode == "gdm" {
                return LockStatus {
                    locked: true,
                    source: "gnome-shell-mode",
                };
            }
        }
    }

    // 4. systemd-logind session LockedHint & Active properties (system bus)
    if let (Some(sys), Some(sid)) = (system_bus, sid) {
        if let Some((locked_hint, active)) = get_logind_session_lock_state(sys, sid).await {
            if locked_hint {
                return LockStatus {
                    locked: true,
                    source: "logind-locked-hint",
                };
            }
            if !active {
                return LockStatus {
                    locked: true,
                    source: "logind-session-inactive",
                };
            }
        }
    } else if let Some(sid) = sid {
        // CLI fallback if system bus is unavailable
        if let Ok(out) = Command::new("loginctl")
            .args(["show-session", sid, "-p", "LockedHint", "-p", "Active"])
            .output()
            .await
        {
            let txt = String::from_utf8_lossy(&out.stdout);
            if txt.contains("LockedHint=yes") {
                return LockStatus {
                    locked: true,
                    source: "loginctl-locked-hint",
                };
            }
            if txt.contains("Active=no") {
                return LockStatus {
                    locked: true,
                    source: "loginctl-inactive",
                };
            }
        }
    }

    LockStatus {
        locked: false,
        source: "unlocked",
    }
}

#[cfg(target_os = "linux")]
async fn call_screensaver_get_active(conn: &zbus::Connection, dest: &str) -> Option<bool> {
    let reply = conn
        .call_method(
            Some(dest),
            "/org/gnome/ScreenSaver",
            Some("org.gnome.ScreenSaver"),
            "GetActive",
            &(),
        )
        .await
        .ok()?;
    reply.body().deserialize::<bool>().ok()
}

#[cfg(target_os = "linux")]
async fn get_gnome_shell_mode(conn: &zbus::Connection) -> Option<String> {
    let reply = conn
        .call_method(
            Some("org.gnome.Shell"),
            "/org/gnome/Shell",
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.gnome.Shell", "Mode"),
        )
        .await
        .ok()?;
    let val: OwnedValue = reply.body().deserialize().ok()?;
    String::try_from(val).ok()
}

#[cfg(target_os = "linux")]
async fn get_logind_session_lock_state(
    sys_conn: &zbus::Connection,
    sid: &str,
) -> Option<(bool, bool)> {
    // Resolve exact D-Bus object path via org.freedesktop.login1.Manager.GetSession(sid)
    let path_reply = sys_conn
        .call_method(
            Some("org.freedesktop.login1"),
            "/org/freedesktop/login1",
            Some("org.freedesktop.login1.Manager"),
            "GetSession",
            &(sid,),
        )
        .await
        .ok()?;
    let obj_path: zbus::zvariant::OwnedObjectPath = path_reply.body().deserialize().ok()?;

    let locked_reply = sys_conn
        .call_method(
            Some("org.freedesktop.login1"),
            obj_path.as_ref(),
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.login1.Session", "LockedHint"),
        )
        .await
        .ok()?;
    let locked_val: OwnedValue = locked_reply.body().deserialize().ok()?;
    let locked_hint = bool::try_from(locked_val).ok()?;

    let active_reply = sys_conn
        .call_method(
            Some("org.freedesktop.login1"),
            obj_path.as_ref(),
            Some("org.freedesktop.DBus.Properties"),
            "Get",
            &("org.freedesktop.login1.Session", "Active"),
        )
        .await
        .ok()?;
    let active_val: OwnedValue = active_reply.body().deserialize().ok()?;
    let active = bool::try_from(active_val).ok()?;

    Some((locked_hint, active))
}

#[cfg(target_os = "linux")]
async fn detect_graphical_session_id() -> Option<String> {
    if let Ok(id) = std::env::var("XDG_SESSION_ID") {
        let trimmed = id.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }

    let my_uid = unsafe { libc::getuid() }.to_string();
    let out = Command::new("loginctl")
        .args(["list-sessions", "--no-legend", "--no-pager"])
        .output()
        .await
        .ok()?;
    let text = String::from_utf8_lossy(&out.stdout);

    // Format: "<SESSION> <UID> <USER> <SEAT> <LEADER> <CLASS> <TTY> ..."
    let mut fallback = None;
    for line in text.lines() {
        let cols: Vec<&str> = line.split_whitespace().collect();
        if cols.len() >= 6 && cols[1] == my_uid {
            let sid = cols[0].to_string();
            let seat = cols[3];
            let class = cols[5];
            if class == "user" && seat != "-" {
                return Some(sid);
            }
            if class == "user" && fallback.is_none() {
                fallback = Some(sid);
            }
        }
    }
    fallback
}

/// Lock the active desktop session cleanly.
pub async fn lock_screen() -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        if let Ok(conn) = zbus::Connection::session().await {
            for dest in ["org.gnome.Shell.ScreenShield", "org.gnome.ScreenSaver"] {
                if conn
                    .call_method(
                        Some(dest),
                        "/org/gnome/ScreenSaver",
                        Some("org.gnome.ScreenSaver"),
                        "Lock",
                        &(),
                    )
                    .await
                    .is_ok()
                {
                    return Ok(());
                }
            }
        }

        if let Some(sid) = detect_graphical_session_id().await {
            let status = Command::new("loginctl")
                .args(["lock-session", &sid])
                .status()
                .await
                .context("Failed to execute loginctl lock-session")?;
            if status.success() {
                return Ok(());
            }
        }

        bail!("Tidak dapat mengunci sesi Ubuntu secara otomatis.");
    }
    #[cfg(target_os = "windows")]
    {
        use windows_sys::Win32::System::Shutdown::LockWorkStation;
        if unsafe { LockWorkStation() } != 0 {
            return Ok(());
        }
        bail!("Gagal mengunci layar Windows (LockWorkStation).")
    }
    #[cfg(target_os = "macos")]
    {
        let status = tokio::process::Command::new("pmset")
            .arg("displaysleepnow")
            .status()
            .await
            .context("Failed to execute pmset displaysleepnow")?;
        if status.success() {
            return Ok(());
        }
        bail!("Gagal mengunci layar macOS.")
    }
    #[cfg(not(any(target_os = "linux", target_os = "windows", target_os = "macos")))]
    {
        bail!("Lock session tidak didukung di OS ini.")
    }
}

/// Unlock the active Ubuntu session by verifying the user's real OS login password via PAM (`sudo -k -S`).
/// Also activates the graphical VT (`loginctl activate`) in case GDM switched VT, and dismisses the GNOME curtain.
pub async fn unlock_screen_with_password(os_password: &str) -> Result<()> {
    #[cfg(target_os = "linux")]
    {
        if os_password.is_empty() {
            bail!("Password login Ubuntu tidak boleh kosong.");
        }

        let sid = detect_graphical_session_id()
            .await
            .context("Tidak menemukan ID sesi grafis Ubuntu (loginctl)")?;

        let mut child = Command::new("sudo")
            .args([
                "-k",
                "-S",
                "-p",
                "",
                "sh",
                "-c",
                "loginctl unlock-session \"$1\" && loginctl activate \"$1\"",
                "--",
                &sid,
            ])
            .stdin(std::process::Stdio::piped())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .context("Gagal menjalankan sudo untuk membuka kunci sesi")?;

        if let Some(mut stdin) = child.stdin.take() {
            let mut payload = Vec::with_capacity(os_password.len() + 1);
            payload.extend_from_slice(os_password.as_bytes());
            payload.push(b'\n');
            let _ = stdin.write_all(&payload).await;
            let _ = stdin.shutdown().await;
            for b in &mut payload {
                *b = 0;
            }
        }

        let output = tokio::time::timeout(Duration::from_secs(10), child.wait_with_output())
            .await
            .context("Timeout saat memverifikasi password Ubuntu")??;

        if !output.status.success() {
            let err_msg = String::from_utf8_lossy(&output.stderr);
            warn!("Unlock session rejected by sudo/PAM: {}", err_msg.trim());
            bail!("Password login Ubuntu salah atau user tidak memiliki izin sudo.");
        }

        // Also dismiss GNOME screen blanking curtain if active
        if let Ok(conn) = zbus::Connection::session().await {
            for dest in ["org.gnome.Shell.ScreenShield", "org.gnome.ScreenSaver"] {
                let _ = conn
                    .call_method(
                        Some(dest),
                        "/org/gnome/ScreenSaver",
                        Some("org.gnome.ScreenSaver"),
                        "SetActive",
                        &(false,),
                    )
                    .await;
            }
        }

        info!("Ubuntu session {sid} unlocked & activated successfully via PAM verification.");
        Ok(())
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = os_password;
        bail!("Unlock session hanya didukung di Ubuntu/Linux.")
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;

    #[tokio::test]
    async fn live_dbus_lock_detectors_deserialize_cleanly() {
        let is_gnome = std::env::var("XDG_CURRENT_DESKTOP")
            .map(|v| v.to_ascii_lowercase().contains("gnome"))
            .unwrap_or(false);
        let session_bus = zbus::Connection::session().await;
        let system_bus = zbus::Connection::system().await;
        if is_gnome {
            if let Ok(conn) = &session_bus {
                assert!(
                    call_screensaver_get_active(conn, "org.gnome.Shell.ScreenShield")
                        .await
                        .is_some(),
                    "org.gnome.Shell.ScreenShield GetActive should deserialize"
                );
                assert!(
                    call_screensaver_get_active(conn, "org.gnome.ScreenSaver")
                        .await
                        .is_some(),
                    "org.gnome.ScreenSaver GetActive should deserialize"
                );
                assert!(
                    get_gnome_shell_mode(conn).await.is_some(),
                    "org.gnome.Shell Mode should deserialize"
                );
            }
        }
        if let (Ok(sys), Some(sid)) = (&system_bus, detect_graphical_session_id().await) {
            assert!(
                get_logind_session_lock_state(sys, &sid).await.is_some(),
                "org.freedesktop.login1.Session LockedHint/Active should deserialize"
            );
        }
    }
}
