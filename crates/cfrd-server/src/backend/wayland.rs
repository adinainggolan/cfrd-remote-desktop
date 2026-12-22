use std::collections::HashSet;
use std::os::fd::{AsRawFd, OwnedFd};
use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::Duration;

use anyhow::{bail, Context, Result};
use ashpd::desktop::remote_desktop::{Axis, DeviceType, KeyState, RemoteDesktop};
use ashpd::desktop::screencast::{CursorMode, Screencast, SourceType};
use ashpd::desktop::{PersistMode, Session};
use ashpd::WindowIdentifier;
use cfrd_protocol::InputEvent;
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::Command;
use tokio::sync::{mpsc, watch, RwLock};
use tracing::{debug, info, warn};

use super::DisplayHandle;
use crate::encoder::RawI420Frame;

fn restore_token_path() -> Option<PathBuf> {
    dirs::config_dir().map(|d| d.join("cfrd").join("wayland_restore_token"))
}

fn load_restore_token() -> Option<String> {
    let path = restore_token_path()?;
    let token = std::fs::read_to_string(path).ok()?;
    let trimmed = token.trim().to_string();
    if trimmed.is_empty() { None } else { Some(trimmed) }
}

fn save_restore_token(token: &str) {
    if let Some(path) = restore_token_path() {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        let _ = std::fs::write(path, token);
    }
}

struct ActiveInputSession {
    session: Session<'static, RemoteDesktop<'static>>,
    node_id: u32,
    stream_w: u32,
    stream_h: u32,
}

struct PortalBundle {
    session: Session<'static, RemoteDesktop<'static>>,
    pw_fd: OwnedFd,
    node_id: u32,
    stream_w: u32,
    stream_h: u32,
}

async fn open_portal_session(
    remote_desktop: &RemoteDesktop<'static>,
    screen_cast: &Screencast<'static>,
) -> Result<PortalBundle> {
    let session = remote_desktop
        .create_session()
        .await
        .context("Failed to create Wayland RemoteDesktop portal session")?;

    let saved_token = load_restore_token();
    if saved_token.is_some() {
        info!("Found saved Wayland portal restore token; attempting seamless restore...");
    } else {
        info!("Please approve the screen sharing & remote control prompt on your Ubuntu desktop...");
    }

    if let Err(err) = remote_desktop
        .select_devices(
            &session,
            DeviceType::Keyboard | DeviceType::Pointer,
            saved_token.as_deref(),
            PersistMode::ExplicitlyRevoked,
        )
        .await
    {
        warn!("RemoteDesktop.SelectDevices with persist failed ({err}); retrying without persist...");
        remote_desktop
            .select_devices(
                &session,
                DeviceType::Keyboard | DeviceType::Pointer,
                None,
                PersistMode::DoNot,
            )
            .await
            .context("Failed to select RemoteDesktop devices (keyboard & pointer)")?;
    }

    screen_cast
        .select_sources(
            &session,
            CursorMode::Embedded,
            SourceType::Monitor.into(),
            false,
            None,
            PersistMode::DoNot,
        )
        .await
        .context("Failed to select ScreenCast monitor source")?;

    let start_resp = remote_desktop
        .start(&session, &WindowIdentifier::default())
        .await
        .context("Failed to start RemoteDesktop portal request")?
        .response()
        .context("Wayland RemoteDesktop portal prompt was cancelled or denied")?;

    if let Some(token) = start_resp.restore_token() {
        save_restore_token(token);
        info!("Saved Wayland portal restore token for future restarts.");
    }

    let streams = start_resp
        .streams()
        .context("Wayland portal returned no video streams")?;
    let stream = streams
        .first()
        .context("Wayland portal returned an empty stream list")?;

    let node_id = stream.pipe_wire_node_id();
    let (stream_w, stream_h) = stream
        .size()
        .map(|(w, h)| (w.max(1) as u32, h.max(1) as u32))
        .unwrap_or((1920, 1080));

    let pw_fd: OwnedFd = screen_cast
        .open_pipe_wire_remote(&session)
        .await
        .context("Failed to open PipeWire remote file descriptor")?;

    info!(
        "Wayland Portal session active! PipeWire node_id={}, logical_size={}x{}",
        node_id, stream_w, stream_h
    );

    Ok(PortalBundle {
        session,
        pw_fd,
        node_id,
        stream_w,
        stream_h,
    })
}

async fn wait_until_unlocked(locked_rx: &mut watch::Receiver<bool>) {
    while *locked_rx.borrow_and_update() {
        if locked_rx.changed().await.is_err() {
            return;
        }
    }
}

/// Wayland desktop backend using `xdg-desktop-portal` (`RemoteDesktop` + `ScreenCast`).
/// Runs a SINGLE permanent PipeWire -> I420 (`y4menc`) capture pipeline so clients can switch
/// codecs (`H.264` / `DeltaTiles` / `MJPEG`), quality, FPS, and scale instantaneously with ZERO PipeWire restarts.
pub async fn start(mut locked_rx: watch::Receiver<bool>) -> Result<DisplayHandle> {
    let remote_desktop = match RemoteDesktop::new().await {
        Ok(rd) => Arc::new(rd),
        Err(first_err) => {
            warn!(
                "RemoteDesktop portal unavailable ({first_err}); attempting user portal restart..."
            );
            let _ = Command::new("systemctl")
                .args([
                    "--user",
                    "restart",
                    "xdg-desktop-portal-gnome",
                    "xdg-desktop-portal",
                ])
                .status()
                .await;
            tokio::time::sleep(Duration::from_secs(1)).await;
            Arc::new(
                RemoteDesktop::new()
                    .await
                    .context("Failed to connect to xdg-desktop-portal RemoteDesktop after portal restart")?,
            )
        }
    };
    let screen_cast = Arc::new(
        Screencast::new()
            .await
            .context("Failed to connect to xdg-desktop-portal ScreenCast")?,
    );

    let initially_locked = crate::session::is_screen_locked().await || *locked_rx.borrow();
    let initial_bundle = if initially_locked {
        warn!("Ubuntu screen is currently locked; starting Wayland backend in standby mode until unlocked.");
        None
    } else {
        Some(open_portal_session(&remote_desktop, &screen_cast).await?)
    };

    let (init_w, init_h) = initial_bundle
        .as_ref()
        .map(|b| (b.stream_w, b.stream_h))
        .unwrap_or((1920, 1080));

    let (initial_input, initial_capture) = match initial_bundle {
        Some(b) => (
            Some(ActiveInputSession {
                session: b.session,
                node_id: b.node_id,
                stream_w: b.stream_w,
                stream_h: b.stream_h,
            }),
            Some((b.pw_fd, b.node_id)),
        ),
        None => (None, None),
    };

    let active_input: Arc<RwLock<Option<ActiveInputSession>>> = Arc::new(RwLock::new(initial_input));
    let (frames_tx, frames_rx) = watch::channel(None);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();

    // Handle incoming input events over D-Bus using the currently active portal session
    {
        let remote_desktop_in = remote_desktop.clone();
        let active_input_in = active_input.clone();

        tokio::spawn(async move {
            let mut pressed_keys: HashSet<i32> = HashSet::new();

            while let Some(ev) = input_rx.recv().await {
                let guard = active_input_in.read().await;
                let Some(active) = guard.as_ref() else {
                    continue;
                };
                let session = &active.session;
                let node_id = active.node_id;
                let stream_w = active.stream_w;
                let stream_h = active.stream_h;

                let res: Result<()> = async {
                    match ev {
                        InputEvent::MouseMove { x, y } => {
                            let abs_x = (x.clamp(0.0, 1.0) as f64) * (stream_w as f64);
                            let abs_y = (y.clamp(0.0, 1.0) as f64) * (stream_h as f64);
                            remote_desktop_in
                                .notify_pointer_motion_absolute(session, node_id, abs_x, abs_y)
                                .await?;
                        }
                        InputEvent::MouseButton { button, pressed } => {
                            let state = if pressed {
                                KeyState::Pressed
                            } else {
                                KeyState::Released
                            };
                            remote_desktop_in
                                .notify_pointer_button(session, button.to_evdev_code(), state)
                                .await?;
                        }
                        InputEvent::MouseScroll { delta_x, delta_y } => {
                            let v = (-delta_y).round() as i32;
                            if v != 0 {
                                remote_desktop_in
                                    .notify_pointer_axis_discrete(session, Axis::Vertical, v)
                                    .await?;
                            }
                            let h = delta_x.round() as i32;
                            if h != 0 {
                                remote_desktop_in
                                    .notify_pointer_axis_discrete(session, Axis::Horizontal, h)
                                    .await?;
                            }
                        }
                        InputEvent::Key { code, pressed } => {
                            let kc = code.to_evdev_keycode();
                            let state = if pressed {
                                pressed_keys.insert(kc);
                                KeyState::Pressed
                            } else {
                                pressed_keys.remove(&kc);
                                KeyState::Released
                            };
                            remote_desktop_in
                                .notify_keyboard_keycode(session, kc, state)
                                .await?;
                        }
                        InputEvent::ReleaseAllKeys => {
                            for kc in pressed_keys.drain() {
                                let _ = remote_desktop_in
                                    .notify_keyboard_keycode(session, kc, KeyState::Released)
                                    .await;
                            }
                        }
                    }
                    Ok(())
                }
                .await;

                if let Err(err) = res {
                    debug!("Wayland portal input error: {err:#}");
                }
            }

            let guard = active_input_in.read().await;
            if let Some(active) = guard.as_ref() {
                for kc in pressed_keys.drain() {
                    let _ = remote_desktop_in
                        .notify_keyboard_keycode(&active.session, kc, KeyState::Released)
                        .await;
                }
                let _ = active.session.close().await;
            }
        });
    }

    // Lock-aware, self-healing PipeWire raw-I420 (`y4menc`) capture supervisor
    tokio::spawn(async move {
        let mut frame_id: u64 = 0;
        let mut capture = initial_capture;
        let mut consecutive_failures: u32 = 0;

        loop {
            if *locked_rx.borrow_and_update() || crate::session::is_screen_locked().await {
                info!("Ubuntu screen is locked; pausing PipeWire capture until unlocked...");
                capture = None;
                let old_session = active_input.write().await.take();
                if let Some(old) = old_session {
                    let _ = old.session.close().await;
                }
                wait_until_unlocked(&mut locked_rx).await;
                tokio::time::sleep(Duration::from_millis(400)).await;
                info!("Ubuntu unlocked! Restoring Wayland Portal + PipeWire session...");
            }

            if capture.is_none() {
                match open_portal_session(&remote_desktop, &screen_cast).await {
                    Ok(bundle) => {
                        let node_id = bundle.node_id;
                        let stream_w = bundle.stream_w;
                        let stream_h = bundle.stream_h;
                        let old = active_input.write().await.replace(ActiveInputSession {
                            session: bundle.session,
                            node_id,
                            stream_w,
                            stream_h,
                        });
                        if let Some(old) = old {
                            let _ = old.session.close().await;
                        }
                        capture = Some((bundle.pw_fd, node_id));
                        consecutive_failures = 0;
                    }
                    Err(err) => {
                        warn!("Failed to open Wayland portal session: {err:#}; retrying in 2s...");
                        tokio::time::sleep(Duration::from_secs(2)).await;
                        continue;
                    }
                }
            }

            let (pw_fd, node_id) = capture.as_ref().unwrap();
            let node_id = *node_id;
            info!("Starting permanent PipeWire/I420 capture (node={node_id}, max 60 fps)");

            match run_gst_y4m_pipeline(pw_fd, node_id, &frames_tx, &mut frame_id, &mut locked_rx)
                .await
            {
                Ok(PipelineExit::ScreenLocked) => {
                    consecutive_failures = 0;
                    capture = None;
                }
                Ok(PipelineExit::StreamEnded) => {
                    consecutive_failures += 1;
                    warn!("PipeWire capture ended (attempt #{consecutive_failures}); refreshing portal session...");
                    capture = None;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
                Err(err) => {
                    consecutive_failures += 1;
                    warn!("PipeWire capture error (attempt #{consecutive_failures}): {err:#}");
                    capture = None;
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
        }
    });

    Ok(DisplayHandle {
        backend_name: format!("Wayland Portal + PipeWire ({}x{})", init_w, init_h),
        initial_size: (init_w, init_h),
        frames_rx,
        input_tx,
    })
}

enum PipelineExit {
    ScreenLocked,
    StreamEnded,
}

async fn run_gst_y4m_pipeline(
    pw_fd: &OwnedFd,
    node_id: u32,
    frames_tx: &watch::Sender<Option<Arc<RawI420Frame>>>,
    frame_id: &mut u64,
    locked_rx: &mut watch::Receiver<bool>,
) -> Result<PipelineExit> {
    let raw_fd = pw_fd.as_raw_fd();

    // Note: Deliberately omit `videorate` because GNOME Mutter PipeWire emits variable-framerate
    // (`0/1`, max `60/1`) frames and `videorate` holds the latest frame until the next frame arrives.
    let args: Vec<String> = vec![
        "-q".into(),
        "pipewiresrc".into(),
        format!("fd={raw_fd}"),
        format!("path={node_id}"),
        "do-timestamp=true".into(),
        "keepalive-time=100".into(),
        "!".into(),
        "queue".into(),
        "max-size-buffers=1".into(),
        "leaky=downstream".into(),
        "!".into(),
        "videoconvert".into(),
        "n-threads=0".into(),
        "!".into(),
        "video/x-raw,format=I420".into(),
        "!".into(),
        "y4menc".into(),
        "!".into(),
        "fdsink".into(),
        "fd=1".into(),
        "sync=false".into(),
    ];

    let mut cmd = Command::new("gst-launch-1.0");
    cmd.args(&args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);

    unsafe {
        cmd.pre_exec(move || {
            let flags = libc::fcntl(raw_fd, libc::F_GETFD);
            if flags < 0 {
                return Err(std::io::Error::last_os_error());
            }
            if libc::fcntl(raw_fd, libc::F_SETFD, flags & !libc::FD_CLOEXEC) < 0 {
                return Err(std::io::Error::last_os_error());
            }
            Ok(())
        });
    }

    let mut child = cmd.spawn().context(
        "Failed to spawn gst-launch-1.0 (ensure gstreamer1.0-tools and gstreamer1.0-pipewire are installed)",
    )?;

    let stdout = child.stdout.take().context("Failed to open gst stdout")?;
    if let Some(stderr) = child.stderr.take() {
        tokio::spawn(async move {
            let mut lines = BufReader::new(stderr).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if !line.trim().is_empty() {
                    warn!(target: "gst-launch", "{line}");
                }
            }
        });
    }

    let mut reader = BufReader::with_capacity(4 * 1024 * 1024, stdout);

    // 1. Read YUV4MPEG2 header line: "YUV4MPEG2 C420jpeg W1920 H1080 Ip F60:1 A1:1\n"
    let mut header_line = String::new();
    let hdr_bytes = tokio::select! {
        lock_changed = locked_rx.changed() => {
            if lock_changed.is_ok() && *locked_rx.borrow_and_update() {
                let _ = child.kill().await;
                let _ = child.wait().await;
                return Ok(PipelineExit::ScreenLocked);
            }
            return Ok(PipelineExit::StreamEnded);
        }
        res = reader.read_line(&mut header_line) => res?,
    };

    if hdr_bytes == 0 {
        let _ = child.wait().await;
        return Ok(PipelineExit::StreamEnded);
    }

    let (width, height) = parse_y4m_header(&header_line)
        .with_context(|| format!("Invalid YUV4MPEG2 header: '{}'", header_line.trim()))?;
    let frame_bytes = ((width as usize) * (height as usize) * 3) / 2;
    info!("PipeWire Y4M stream negotiated: {}x{} I420 ({} bytes/frame)", width, height, frame_bytes);

    let mut frame_hdr = String::new();
    let mut raw_buf = vec![0u8; frame_bytes];

    loop {
        frame_hdr.clear();
        let res = tokio::select! {
            lock_changed = locked_rx.changed() => {
                if lock_changed.is_ok() && *locked_rx.borrow_and_update() {
                    let _ = child.kill().await;
                    let _ = child.wait().await;
                    return Ok(PipelineExit::ScreenLocked);
                }
                continue;
            }
            read_res = read_y4m_frame(&mut reader, &mut frame_hdr, &mut raw_buf) => read_res,
        };

        match res? {
            true => {
                *frame_id += 1;
                let frame = RawI420Frame::from_planar_i420(*frame_id, width, height, &raw_buf)?;
                let _ = frames_tx.send(Some(Arc::new(frame)));
            }
            false => {
                let _ = child.wait().await;
                if *locked_rx.borrow() {
                    return Ok(PipelineExit::ScreenLocked);
                }
                return Ok(PipelineExit::StreamEnded);
            }
        }
    }
}

fn parse_y4m_header(line: &str) -> Result<(u32, u32)> {
    let trimmed = line.trim();
    if !trimmed.starts_with("YUV4MPEG2") {
        bail!("Missing YUV4MPEG2 magic");
    }
    let mut w: Option<u32> = None;
    let mut h: Option<u32> = None;
    for tok in trimmed.split_whitespace().skip(1) {
        if let Some(val) = tok.strip_prefix('W') {
            w = val.parse().ok();
        } else if let Some(val) = tok.strip_prefix('H') {
            h = val.parse().ok();
        }
    }
    match (w, h) {
        (Some(w), Some(h)) if w >= 2 && h >= 2 => Ok((w, h)),
        _ => bail!("Missing W/H in YUV4MPEG2 header"),
    }
}

async fn read_y4m_frame<R: tokio::io::AsyncBufRead + Unpin>(
    reader: &mut R,
    line_buf: &mut String,
    frame_buf: &mut [u8],
) -> Result<bool> {
    loop {
        line_buf.clear();
        let n = reader.read_line(line_buf).await?;
        if n == 0 {
            return Ok(false);
        }
        if line_buf.starts_with("FRAME") {
            reader.read_exact(frame_buf).await?;
            return Ok(true);
        }
    }
}
