use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use cfrd_protocol::{InputEvent, KeyCode};
use tokio::sync::{mpsc, watch};
use tracing::{debug, info, warn};
use x11rb::connection::Connection;
use x11rb::protocol::xproto::{self, ConnectionExt as _, ImageFormat};
use x11rb::protocol::xtest::ConnectionExt as _;
use x11rb::rust_connection::RustConnection;

use super::DisplayHandle;
use crate::encoder::RawI420Frame;

/// Pure-Rust X11 backend using `x11rb` (GetImage for capture, XTest for input).
pub async fn start() -> Result<DisplayHandle> {
    let (capture_conn, screen_num) = RustConnection::connect(None)
        .context("Failed to connect to X11 display (is DISPLAY set?)")?;
    let (input_conn, input_screen_num) = RustConnection::connect(None)
        .context("Failed to open secondary X11 connection for input")?;

    let screen = &capture_conn.setup().roots[screen_num];
    let root_window = screen.root;
    let width = screen.width_in_pixels as u32;
    let height = screen.height_in_pixels as u32;
    let input_root = input_conn.setup().roots[input_screen_num].root;

    input_conn
        .xtest_get_version(2, 2)
        .context("XTest extension request failed")?
        .reply()
        .context("X11 server does not support XTest extension")?;

    // Verify root window capture works (XWayland under Wayland rejects GetImage with BadMatch)
    capture_conn
        .get_image(ImageFormat::Z_PIXMAP, root_window, 0, 0, 1, 1, u32::MAX)
        .context("X11 probe get_image request failed")?
        .reply()
        .context("X11 GetImage is not supported on this display (e.g. XWayland under Wayland)")?;

    let keysym_map = build_keysym_map(&input_conn)?;
    info!("X11 backend ready: {}x{} ({} mapped keysyms)", width, height, keysym_map.len());

    let (frames_tx, frames_rx) = watch::channel(None);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();

    // Dedicated input thread for immediate XTest injection (<1ms)
    std::thread::Builder::new()
        .name("cfrd-x11-input".into())
        .spawn(move || {
            let mut pressed_keys: HashSet<u8> = HashSet::new();

            while let Some(ev) = input_rx.blocking_recv() {
                if let Err(err) = handle_x11_input(
                    &input_conn,
                    input_root,
                    width,
                    height,
                    &keysym_map,
                    &mut pressed_keys,
                    ev,
                ) {
                    warn!("X11 input injection error: {err:#}");
                }
            }

            for keycode in pressed_keys.drain() {
                let _ = input_conn.xtest_fake_input(xproto::KEY_RELEASE_EVENT, keycode, 0, input_root, 0, 0, 0);
            }
            let _ = input_conn.flush();
        })?;

    // Dedicated capture thread producing raw I420 frames at up to 60 FPS
    std::thread::Builder::new()
        .name("cfrd-x11-capture".into())
        .spawn(move || {
            let mut frame_id: u64 = 0;
            let mut last_hash: u64 = 0;
            let mut last_sent = Instant::now();
            let frame_interval = Duration::from_millis(16);

            loop {
                let loop_start = Instant::now();

                let (cur_w, cur_h) = match capture_conn
                    .get_geometry(root_window)
                    .ok()
                    .and_then(|c| c.reply().ok())
                {
                    Some(g) => (g.width as u32, g.height as u32),
                    None => (width, height),
                };

                match capture_conn
                    .get_image(
                        ImageFormat::Z_PIXMAP,
                        root_window,
                        0,
                        0,
                        cur_w as u16,
                        cur_h as u16,
                        u32::MAX,
                    )
                    .map_err(anyhow::Error::from)
                    .and_then(|cookie| cookie.reply().map_err(anyhow::Error::from))
                {
                    Ok(reply) => {
                        let expected_bgra = (cur_w * cur_h * 4) as usize;
                        if reply.data.len() >= expected_bgra {
                            let hash = fast_sample_hash(&reply.data[..expected_bgra]);
                            if hash != last_hash || last_sent.elapsed() > Duration::from_secs(2) {
                                last_hash = hash;
                                frame_id += 1;
                                last_sent = Instant::now();
                                let frame = RawI420Frame::from_bgra(
                                    frame_id,
                                    cur_w,
                                    cur_h,
                                    &reply.data[..expected_bgra],
                                );
                                let _ = frames_tx.send(Some(Arc::new(frame)));
                            }
                        }
                    }
                    Err(err) => {
                        warn!("X11 get_image failed: {err:#}");
                        std::thread::sleep(Duration::from_millis(250));
                    }
                }

                if let Some(rem) = frame_interval.checked_sub(loop_start.elapsed()) {
                    std::thread::sleep(rem);
                }
            }
        })?;

    Ok(DisplayHandle {
        backend_name: format!("X11 ({}x{})", width, height),
        initial_size: (width, height),
        frames_rx,
        input_tx,
    })
}

fn build_keysym_map(conn: &RustConnection) -> Result<HashMap<u32, u8>> {
    let min_kc = conn.setup().min_keycode;
    let max_kc = conn.setup().max_keycode;
    let count = max_kc.saturating_sub(min_kc).saturating_add(1);

    let reply = conn
        .get_keyboard_mapping(min_kc, count)?
        .reply()
        .context("Failed to fetch X11 keyboard mapping")?;

    let per = reply.keysyms_per_keycode as usize;
    let mut map = HashMap::new();
    if per == 0 {
        return Ok(map);
    }

    for i in 0..count as usize {
        let keycode = min_kc.wrapping_add(i as u8);
        let base = i * per;
        for col in 0..per.min(2) {
            if let Some(&sym) = reply.keysyms.get(base + col) {
                if sym != 0 {
                    map.entry(sym).or_insert(keycode);
                }
            }
        }
    }

    Ok(map)
}

fn handle_x11_input(
    conn: &RustConnection,
    root: u32,
    width: u32,
    height: u32,
    keysym_map: &HashMap<u32, u8>,
    pressed_keys: &mut HashSet<u8>,
    event: InputEvent,
) -> Result<()> {
    match event {
        InputEvent::MouseMove { x, y } => {
            let px = (x.clamp(0.0, 1.0) * (width.saturating_sub(1)) as f32).round() as i16;
            let py = (y.clamp(0.0, 1.0) * (height.saturating_sub(1)) as f32).round() as i16;
            conn.xtest_fake_input(xproto::MOTION_NOTIFY_EVENT, 0, 0, root, px, py, 0)?;
        }
        InputEvent::MouseButton { button, pressed } => {
            let ev_type = if pressed {
                xproto::BUTTON_PRESS_EVENT
            } else {
                xproto::BUTTON_RELEASE_EVENT
            };
            conn.xtest_fake_input(ev_type, button.to_x11_button(), 0, root, 0, 0, 0)?;
        }
        InputEvent::MouseScroll { delta_x, delta_y } => {
            let v_steps = delta_y.round() as i32;
            if v_steps != 0 {
                let btn = if v_steps > 0 { 4u8 } else { 5u8 };
                for _ in 0..v_steps.unsigned_abs().min(10) {
                    conn.xtest_fake_input(xproto::BUTTON_PRESS_EVENT, btn, 0, root, 0, 0, 0)?;
                    conn.xtest_fake_input(xproto::BUTTON_RELEASE_EVENT, btn, 0, root, 0, 0, 0)?;
                }
            }
            let h_steps = delta_x.round() as i32;
            if h_steps != 0 {
                let btn = if h_steps < 0 { 6u8 } else { 7u8 };
                for _ in 0..h_steps.unsigned_abs().min(10) {
                    conn.xtest_fake_input(xproto::BUTTON_PRESS_EVENT, btn, 0, root, 0, 0, 0)?;
                    conn.xtest_fake_input(xproto::BUTTON_RELEASE_EVENT, btn, 0, root, 0, 0, 0)?;
                }
            }
        }
        InputEvent::Key { code, pressed } => {
            if let Some(kc) = resolve_x11_keycode(keysym_map, code) {
                let ev_type = if pressed {
                    pressed_keys.insert(kc);
                    xproto::KEY_PRESS_EVENT
                } else {
                    pressed_keys.remove(&kc);
                    xproto::KEY_RELEASE_EVENT
                };
                conn.xtest_fake_input(ev_type, kc, 0, root, 0, 0, 0)?;
            } else {
                debug!("No X11 keycode mapped for {:?}", code);
            }
        }
        InputEvent::ReleaseAllKeys => {
            for kc in pressed_keys.drain() {
                let _ = conn.xtest_fake_input(xproto::KEY_RELEASE_EVENT, kc, 0, root, 0, 0, 0);
            }
        }
    }

    conn.flush()?;
    Ok(())
}

fn resolve_x11_keycode(keysym_map: &HashMap<u32, u8>, code: KeyCode) -> Option<u8> {
    if let Some(&kc) = keysym_map.get(&code.to_x11_keysym()) {
        return Some(kc);
    }
    let evdev = code.to_evdev_keycode();
    u8::try_from(evdev + 8).ok()
}

fn fast_sample_hash(data: &[u8]) -> u64 {
    let mut h: u64 = 0xcbf29ce484222325;
    let mut i = 0;
    while i < data.len() {
        h ^= data[i] as u64;
        h = h.wrapping_mul(0x100000001b3);
        i += 64;
    }
    h
}
