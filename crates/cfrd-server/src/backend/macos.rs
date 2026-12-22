use std::collections::HashSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use cfrd_protocol::{InputEvent, KeyCode, MouseButton};
use core_graphics::display::{CGDisplay, CGPoint};
use core_graphics::event::{
    CGEvent, CGEventFlags, CGEventTapLocation, CGEventType, CGKeyCode, CGMouseButton, EventField,
    ScrollEventUnit,
};
use core_graphics::event_source::{CGEventSource, CGEventSourceStateID};
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};

use crate::backend::DisplayHandle;
use crate::encoder::RawI420Frame;

pub async fn start() -> Result<DisplayHandle> {
    let display = CGDisplay::main();
    let bounds = display.bounds();
    let Some(test_img) = display.image() else {
        bail!(
            "Gagal menangkap layar macOS (CGDisplayCreateImage). \
             Berikan izin 'Screen Recording' untuk Terminal/cfrd-server di \
             System Settings -> Privacy & Security -> Screen Recording."
        );
    };

    let init_w = test_img.width().max(2) as u32;
    let init_h = test_img.height().max(2) as u32;
    let logical_w = bounds.size.width.max(1.0);
    let logical_h = bounds.size.height.max(1.0);
    let origin_x = bounds.origin.x;
    let origin_y = bounds.origin.y;

    info!(
        "macOS display backend ready: {}x{} physical ({:.0}x{:.0} logical) via CoreGraphics + CGEventPost",
        init_w, init_h, logical_w, logical_h
    );

    let (frames_tx, frames_rx) = watch::channel::<Option<Arc<RawI420Frame>>>(None);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();

    // Dedicated macOS screen capture thread
    std::thread::Builder::new()
        .name("cfrd-macos-capture".into())
        .spawn(move || {
            let mut frame_id: u64 = 0;
            let interval = Duration::from_millis(16);
            loop {
                let t0 = Instant::now();
                let main_disp = CGDisplay::main();
                if let Some(img) = main_disp.image() {
                    let w = img.width() as u32;
                    let h = img.height() as u32;
                    let stride = img.bytes_per_row();
                    let data = img.data();
                    let bytes = data.bytes();
                    if w >= 2 && h >= 2 && bytes.len() >= stride * (h as usize) {
                        frame_id += 1;
                        let raw = RawI420Frame::from_bgra_strided(frame_id, w, h, stride, bytes);
                        if frames_tx.send(Some(Arc::new(raw))).is_err() {
                            break;
                        }
                    }
                } else {
                    warn!("macOS CGDisplay::image() returned None; check Screen Recording permission");
                    std::thread::sleep(Duration::from_millis(250));
                }

                let elapsed = t0.elapsed();
                if elapsed < interval {
                    std::thread::sleep(interval - elapsed);
                }
            }
        })?;

    // Dedicated macOS input injection thread
    std::thread::Builder::new()
        .name("cfrd-macos-input".into())
        .spawn(move || {
            let mut state = MacInputState::new(origin_x, origin_y, logical_w, logical_h);
            while let Some(ev) = input_rx.blocking_recv() {
                state.inject(ev);
            }
            state.release_all();
        })?;

    Ok(DisplayHandle {
        backend_name: format!("macOS CoreGraphics ({init_w}x{init_h})"),
        initial_size: (init_w, init_h),
        frames_rx,
        input_tx,
    })
}

struct MacInputState {
    origin_x: f64,
    origin_y: f64,
    logical_w: f64,
    logical_h: f64,
    cursor: CGPoint,
    left_down: bool,
    right_down: bool,
    middle_down: bool,
    last_left_click: Option<(CGPoint, Instant, i64)>,
    pressed_keys: HashSet<CGKeyCode>,
    flags: CGEventFlags,
}

impl MacInputState {
    fn new(origin_x: f64, origin_y: f64, logical_w: f64, logical_h: f64) -> Self {
        Self {
            origin_x,
            origin_y,
            logical_w,
            logical_h,
            cursor: CGPoint::new(origin_x + logical_w * 0.5, origin_y + logical_h * 0.5),
            left_down: false,
            right_down: false,
            middle_down: false,
            last_left_click: None,
            pressed_keys: HashSet::new(),
            flags: CGEventFlags::CGEventFlagNull,
        }
    }

    fn source(&self) -> Option<CGEventSource> {
        CGEventSource::new(CGEventSourceStateID::HIDSystemState).ok()
    }

    fn inject(&mut self, event: InputEvent) {
        match event {
            InputEvent::MouseMove { x, y } => {
                self.cursor = CGPoint::new(
                    self.origin_x + (x.clamp(0.0, 1.0) as f64) * self.logical_w,
                    self.origin_y + (y.clamp(0.0, 1.0) as f64) * self.logical_h,
                );
                let (ev_type, btn) = if self.left_down {
                    (CGEventType::LeftMouseDragged, CGMouseButton::Left)
                } else if self.right_down {
                    (CGEventType::RightMouseDragged, CGMouseButton::Right)
                } else if self.middle_down {
                    (CGEventType::OtherMouseDragged, CGMouseButton::Center)
                } else {
                    (CGEventType::MouseMoved, CGMouseButton::Left)
                };
                if let Some(src) = self.source() {
                    if let Ok(ev) = CGEvent::new_mouse_event(src, ev_type, self.cursor, btn) {
                        ev.set_flags(self.flags);
                        ev.post(CGEventTapLocation::HID);
                    }
                }
            }
            InputEvent::MouseButton { button, pressed } => {
                let (ev_type, cg_btn, click_state) = match button {
                    MouseButton::Left => {
                        self.left_down = pressed;
                        let count = if pressed {
                            let now = Instant::now();
                            let next = match self.last_left_click {
                                Some((prev_pt, prev_t, prev_c))
                                    if prev_t.elapsed() <= Duration::from_millis(500)
                                        && (prev_pt.x - self.cursor.x).hypot(prev_pt.y - self.cursor.y)
                                            <= 12.0 =>
                                {
                                    (prev_c + 1).min(3)
                                }
                                _ => 1,
                            };
                            self.last_left_click = Some((self.cursor, now, next));
                            next
                        } else {
                            self.last_left_click.map(|(_, _, c)| c).unwrap_or(1)
                        };
                        (
                            if pressed {
                                CGEventType::LeftMouseDown
                            } else {
                                CGEventType::LeftMouseUp
                            },
                            CGMouseButton::Left,
                            count,
                        )
                    }
                    MouseButton::Right => {
                        self.right_down = pressed;
                        (
                            if pressed {
                                CGEventType::RightMouseDown
                            } else {
                                CGEventType::RightMouseUp
                            },
                            CGMouseButton::Right,
                            1,
                        )
                    }
                    MouseButton::Middle | MouseButton::Back | MouseButton::Forward => {
                        self.middle_down = pressed;
                        (
                            if pressed {
                                CGEventType::OtherMouseDown
                            } else {
                                CGEventType::OtherMouseUp
                            },
                            CGMouseButton::Center,
                            1,
                        )
                    }
                };
                if let Some(src) = self.source() {
                    if let Ok(ev) = CGEvent::new_mouse_event(src, ev_type, self.cursor, cg_btn) {
                        ev.set_integer_value_field(EventField::MOUSE_EVENT_CLICK_STATE, click_state);
                        ev.set_flags(self.flags);
                        ev.post(CGEventTapLocation::HID);
                    }
                }
            }
            InputEvent::MouseScroll { delta_x, delta_y } => {
                let dy = delta_y.round() as i32;
                let dx = delta_x.round() as i32;
                if dy != 0 || dx != 0 {
                    if let Some(src) = self.source() {
                        if let Ok(ev) =
                            CGEvent::new_scroll_event(src, ScrollEventUnit::LINE, 2, dy, dx, 0)
                        {
                            ev.post(CGEventTapLocation::HID);
                        }
                    }
                }
            }
            InputEvent::Key { code, pressed } => {
                self.update_modifier_flags(code, pressed);
                if let Some(kc) = map_keycode_to_mac(code) {
                    if pressed {
                        self.pressed_keys.insert(kc);
                    } else {
                        self.pressed_keys.remove(&kc);
                    }
                    if let Some(src) = self.source() {
                        if let Ok(ev) = CGEvent::new_keyboard_event(src, kc, pressed) {
                            ev.set_flags(self.flags);
                            ev.post(CGEventTapLocation::HID);
                        }
                    }
                }
            }
            InputEvent::ReleaseAllKeys => self.release_all(),
        }
    }

    fn update_modifier_flags(&mut self, code: KeyCode, pressed: bool) {
        let flag = match code {
            KeyCode::ShiftLeft | KeyCode::ShiftRight => CGEventFlags::CGEventFlagShift,
            KeyCode::ControlLeft | KeyCode::ControlRight => CGEventFlags::CGEventFlagControl,
            KeyCode::AltLeft | KeyCode::AltRight => CGEventFlags::CGEventFlagAlternate,
            KeyCode::SuperLeft | KeyCode::SuperRight => CGEventFlags::CGEventFlagCommand,
            _ => return,
        };
        if pressed {
            self.flags.insert(flag);
        } else {
            self.flags.remove(flag);
        }
    }

    fn release_all(&mut self) {
        self.flags = CGEventFlags::CGEventFlagNull;
        if let Some(src) = self.source() {
            for kc in self.pressed_keys.drain() {
                if let Ok(ev) = CGEvent::new_keyboard_event(src.clone(), kc, false) {
                    ev.post(CGEventTapLocation::HID);
                }
            }
        }
        self.left_down = false;
        self.right_down = false;
        self.middle_down = false;
    }
}

/// Carbon virtual keycode table (`HIToolbox/Events.h` kVK_* constants, US ANSI layout).
fn map_keycode_to_mac(code: KeyCode) -> Option<CGKeyCode> {
    use KeyCode as K;
    let kc: u16 = match code {
        K::A => 0x00,
        K::S => 0x01,
        K::D => 0x02,
        K::F => 0x03,
        K::H => 0x04,
        K::G => 0x05,
        K::Z => 0x06,
        K::X => 0x07,
        K::C => 0x08,
        K::V => 0x09,
        K::B => 0x0B,
        K::Q => 0x0C,
        K::W => 0x0D,
        K::E => 0x0E,
        K::R => 0x0F,
        K::Y => 0x10,
        K::T => 0x11,
        K::Digit1 => 0x12,
        K::Digit2 => 0x13,
        K::Digit3 => 0x14,
        K::Digit4 => 0x15,
        K::Digit6 => 0x16,
        K::Digit5 => 0x17,
        K::Equal => 0x18,
        K::Digit9 => 0x19,
        K::Digit7 => 0x1A,
        K::Minus => 0x1B,
        K::Digit8 => 0x1C,
        K::Digit0 => 0x1D,
        K::BracketRight => 0x1E,
        K::O => 0x1F,
        K::U => 0x20,
        K::BracketLeft => 0x21,
        K::I => 0x22,
        K::P => 0x23,
        K::Enter => 0x24,
        K::L => 0x25,
        K::J => 0x26,
        K::Quote => 0x27,
        K::K => 0x28,
        K::Semicolon => 0x29,
        K::Backslash => 0x2A,
        K::Comma => 0x2B,
        K::Slash => 0x2C,
        K::N => 0x2D,
        K::M => 0x2E,
        K::Period => 0x2F,
        K::Tab => 0x30,
        K::Space => 0x31,
        K::Backquote => 0x32,
        K::Backspace => 0x33,
        K::Escape => 0x35,
        K::SuperLeft => 0x37,
        K::SuperRight => 0x36,
        K::ShiftLeft => 0x38,
        K::CapsLock => 0x39,
        K::AltLeft => 0x3A,
        K::ControlLeft => 0x3B,
        K::ShiftRight => 0x3C,
        K::AltRight => 0x3D,
        K::ControlRight => 0x3E,

        K::F1 => 0x7A,
        K::F2 => 0x78,
        K::F3 => 0x63,
        K::F4 => 0x76,
        K::F5 => 0x60,
        K::F6 => 0x61,
        K::F7 => 0x62,
        K::F8 => 0x64,
        K::F9 => 0x65,
        K::F10 => 0x6D,
        K::F11 => 0x67,
        K::F12 => 0x6F,

        K::Home => 0x73,
        K::PageUp => 0x74,
        K::Delete => 0x75,
        K::End => 0x77,
        K::PageDown => 0x79,
        K::ArrowLeft => 0x7B,
        K::ArrowRight => 0x7C,
        K::ArrowDown => 0x7D,
        K::ArrowUp => 0x7E,
        _ => return None,
    };
    Some(kc)
}
