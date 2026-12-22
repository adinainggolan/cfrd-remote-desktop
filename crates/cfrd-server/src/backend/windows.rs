use std::collections::HashSet;
use std::ffi::c_void;
use std::mem::{size_of, zeroed};
use std::ptr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{bail, Result};
use cfrd_protocol::{InputEvent, KeyCode, MouseButton};
use tokio::sync::{mpsc, watch};
use tracing::{info, warn};
use windows_sys::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleDC, CreateDIBSection, DeleteDC, DeleteObject, GetDC, ReleaseDC,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, CAPTUREBLT, DIB_RGB_COLORS, HBITMAP, HDC,
    SRCCOPY,
};
use windows_sys::Win32::UI::Input::KeyboardAndMouse::{
    SendInput, INPUT, INPUT_0, INPUT_KEYBOARD, INPUT_MOUSE, KEYBDINPUT, KEYEVENTF_EXTENDEDKEY,
    KEYEVENTF_KEYUP, MOUSEEVENTF_ABSOLUTE, MOUSEEVENTF_HWHEEL, MOUSEEVENTF_LEFTDOWN,
    MOUSEEVENTF_LEFTUP, MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, MOUSEEVENTF_MOVE,
    MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, MOUSEEVENTF_VIRTUALDESK, MOUSEEVENTF_WHEEL,
    MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, MOUSEINPUT, VK_ADD, VK_APPS, VK_BACK, VK_CAPITAL,
    VK_CONTROL, VK_DELETE, VK_DOWN, VK_END, VK_ESCAPE, VK_F1, VK_F10, VK_F11, VK_F12, VK_F2,
    VK_F3, VK_F4, VK_F5, VK_F6, VK_F7, VK_F8, VK_F9, VK_HOME, VK_INSERT, VK_LCONTROL, VK_LEFT,
    VK_LMENU, VK_LSHIFT, VK_LWIN, VK_NEXT, VK_OEM_1, VK_OEM_2, VK_OEM_3, VK_OEM_4,
    VK_OEM_5, VK_OEM_6, VK_OEM_7, VK_OEM_COMMA, VK_OEM_MINUS, VK_OEM_PERIOD, VK_OEM_PLUS,
    VK_PRIOR, VK_RCONTROL, VK_RETURN, VK_RIGHT, VK_RMENU, VK_RSHIFT, VK_RWIN, VK_SNAPSHOT,
    VK_SPACE, VK_TAB, VK_UP,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{
    DrawIconEx, GetCursorInfo, GetIconInfo, GetSystemMetrics, SetProcessDPIAware, CURSORINFO,
    CURSOR_SHOWING, DI_NORMAL, ICONINFO, SM_CXSCREEN, SM_CYSCREEN, XBUTTON1, XBUTTON2,
};

use crate::backend::DisplayHandle;
use crate::encoder::RawI420Frame;

struct GdiCapture {
    mem_dc: HDC,
    bitmap: HBITMAP,
    bits: *mut u8,
    width: i32,
    height: i32,
}

impl GdiCapture {
    fn new(width: i32, height: i32) -> Result<Self> {
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                bail!("Win32 GetDC(NULL) failed");
            }
            let mem_dc = CreateCompatibleDC(screen_dc);
            if mem_dc.is_null() {
                ReleaseDC(ptr::null_mut(), screen_dc);
                bail!("Win32 CreateCompatibleDC failed");
            }

            let mut bmi: BITMAPINFO = zeroed();
            bmi.bmiHeader = BITMAPINFOHEADER {
                biSize: size_of::<BITMAPINFOHEADER>() as u32,
                biWidth: width,
                biHeight: -height, // negative height = top-down DIB
                biPlanes: 1,
                biBitCount: 32,
                biCompression: BI_RGB,
                ..zeroed()
            };

            let mut bits: *mut c_void = ptr::null_mut();
            let bitmap = CreateDIBSection(
                screen_dc,
                &bmi,
                DIB_RGB_COLORS,
                &mut bits,
                ptr::null_mut(),
                0,
            );
            ReleaseDC(ptr::null_mut(), screen_dc);

            if bitmap.is_null() || bits.is_null() {
                DeleteDC(mem_dc);
                bail!("Win32 CreateDIBSection({width}x{height}) failed");
            }

            SelectObject(mem_dc, bitmap as *mut c_void);
            Ok(Self {
                mem_dc,
                bitmap,
                bits: bits as *mut u8,
                width,
                height,
            })
        }
    }

    fn capture_bgra(&self) -> Result<&[u8]> {
        unsafe {
            let screen_dc = GetDC(ptr::null_mut());
            if screen_dc.is_null() {
                bail!("Win32 GetDC(NULL) failed");
            }
            let ok = BitBlt(
                self.mem_dc,
                0,
                0,
                self.width,
                self.height,
                screen_dc,
                0,
                0,
                SRCCOPY | CAPTUREBLT,
            );
            ReleaseDC(ptr::null_mut(), screen_dc);
            if ok == 0 {
                bail!("Win32 BitBlt failed (desktop may be locked/UAC)");
            }

            // Composite the live Windows mouse cursor onto the captured frame
            let mut ci: CURSORINFO = zeroed();
            ci.cbSize = size_of::<CURSORINFO>() as u32;
            if GetCursorInfo(&mut ci) != 0 && (ci.flags & CURSOR_SHOWING) != 0 && !ci.hCursor.is_null()
            {
                let mut ii: ICONINFO = zeroed();
                let (hx, hy) = if GetIconInfo(ci.hCursor, &mut ii) != 0 {
                    if !ii.hbmMask.is_null() {
                        DeleteObject(ii.hbmMask as *mut c_void);
                    }
                    if !ii.hbmColor.is_null() {
                        DeleteObject(ii.hbmColor as *mut c_void);
                    }
                    (ii.xHotspot as i32, ii.yHotspot as i32)
                } else {
                    (0, 0)
                };
                let _ = DrawIconEx(
                    self.mem_dc,
                    ci.ptScreenPos.x - hx,
                    ci.ptScreenPos.y - hy,
                    ci.hCursor,
                    0,
                    0,
                    0,
                    ptr::null_mut(),
                    DI_NORMAL,
                );
            }

            let byte_len = (self.width as usize) * (self.height as usize) * 4;
            Ok(std::slice::from_raw_parts(self.bits, byte_len))
        }
    }
}

impl Drop for GdiCapture {
    fn drop(&mut self) {
        unsafe {
            if !self.bitmap.is_null() {
                DeleteObject(self.bitmap as *mut c_void);
            }
            if !self.mem_dc.is_null() {
                DeleteDC(self.mem_dc);
            }
        }
    }
}

pub async fn start() -> Result<DisplayHandle> {
    unsafe {
        let _ = SetProcessDPIAware();
    }

    let init_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(2) as u32;
    let init_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(2) as u32;

    // Verify we can allocate a capture surface immediately on startup
    {
        let probe = GdiCapture::new(init_w as i32, init_h as i32)?;
        let _ = probe.capture_bgra();
    }

    info!("Windows display backend ready: {init_w}x{init_h} (Win32 GDI + SendInput)");

    let (frames_tx, frames_rx) = watch::channel::<Option<Arc<RawI420Frame>>>(None);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();

    // Dedicated screen capture thread (allocates GdiCapture on its own thread; up to 60 FPS)
    std::thread::Builder::new()
        .name("cfrd-win-capture".into())
        .spawn(move || {
            let mut cap = match GdiCapture::new(init_w as i32, init_h as i32) {
                Ok(c) => c,
                Err(err) => {
                    warn!("Windows GDI capture init failed: {err:#}");
                    return;
                }
            };
            let mut frame_id: u64 = 0;
            let interval = Duration::from_millis(16);

            loop {
                let t0 = Instant::now();

                let cur_w = unsafe { GetSystemMetrics(SM_CXSCREEN) }.max(2);
                let cur_h = unsafe { GetSystemMetrics(SM_CYSCREEN) }.max(2);
                if cur_w != cap.width || cur_h != cap.height {
                    if let Ok(new_cap) = GdiCapture::new(cur_w, cur_h) {
                        info!("Windows display resolution changed to {cur_w}x{cur_h}");
                        cap = new_cap;
                    }
                }

                match cap.capture_bgra() {
                    Ok(bgra) => {
                        frame_id += 1;
                        let raw = RawI420Frame::from_bgra(
                            frame_id,
                            cap.width as u32,
                            cap.height as u32,
                            bgra,
                        );
                        if frames_tx.send(Some(Arc::new(raw))).is_err() {
                            break;
                        }
                    }
                    Err(err) => {
                        warn!("Windows capture frame skipped: {err:#}");
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }

                let elapsed = t0.elapsed();
                if elapsed < interval {
                    std::thread::sleep(interval - elapsed);
                }
            }
        })?;

    // Dedicated input injection thread
    std::thread::Builder::new()
        .name("cfrd-win-input".into())
        .spawn(move || {
            let mut pressed_keys: HashSet<(u16, bool)> = HashSet::new();
            while let Some(ev) = input_rx.blocking_recv() {
                inject_windows_input(ev, &mut pressed_keys);
            }
            for (vk, ext) in pressed_keys.drain() {
                send_vk(vk, ext, false);
            }
        })?;

    Ok(DisplayHandle {
        backend_name: format!("Windows Native ({init_w}x{init_h})"),
        initial_size: (init_w, init_h),
        frames_rx,
        input_tx,
    })
}

fn send_mouse(dx: i32, dy: i32, mouse_data: u32, flags: u32) {
    let input = INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: mouse_data,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

fn send_vk(vk: u16, extended: bool, pressed: bool) {
    let mut flags = 0u32;
    if extended {
        flags |= KEYEVENTF_EXTENDEDKEY;
    }
    if !pressed {
        flags |= KEYEVENTF_KEYUP;
    }
    let input = INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: 0,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    unsafe {
        SendInput(1, &input, size_of::<INPUT>() as i32);
    }
}

fn inject_windows_input(event: InputEvent, pressed_keys: &mut HashSet<(u16, bool)>) {
    match event {
        InputEvent::MouseMove { x, y } => {
            let dx = (x.clamp(0.0, 1.0) * 65535.0).round() as i32;
            let dy = (y.clamp(0.0, 1.0) * 65535.0).round() as i32;
            send_mouse(
                dx,
                dy,
                0,
                MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK,
            );
        }
        InputEvent::MouseButton { button, pressed } => {
            let (flags, data) = match (button, pressed) {
                (MouseButton::Left, true) => (MOUSEEVENTF_LEFTDOWN, 0),
                (MouseButton::Left, false) => (MOUSEEVENTF_LEFTUP, 0),
                (MouseButton::Right, true) => (MOUSEEVENTF_RIGHTDOWN, 0),
                (MouseButton::Right, false) => (MOUSEEVENTF_RIGHTUP, 0),
                (MouseButton::Middle, true) => (MOUSEEVENTF_MIDDLEDOWN, 0),
                (MouseButton::Middle, false) => (MOUSEEVENTF_MIDDLEUP, 0),
                (MouseButton::Back, true) => (MOUSEEVENTF_XDOWN, XBUTTON1 as u32),
                (MouseButton::Back, false) => (MOUSEEVENTF_XUP, XBUTTON1 as u32),
                (MouseButton::Forward, true) => (MOUSEEVENTF_XDOWN, XBUTTON2 as u32),
                (MouseButton::Forward, false) => (MOUSEEVENTF_XUP, XBUTTON2 as u32),
            };
            send_mouse(0, 0, data, flags);
        }
        InputEvent::MouseScroll { delta_x, delta_y } => {
            let v = (delta_y * 120.0).round() as i32;
            if v != 0 {
                send_mouse(0, 0, v as u32, MOUSEEVENTF_WHEEL);
            }
            let h = (delta_x * 120.0).round() as i32;
            if h != 0 {
                send_mouse(0, 0, h as u32, MOUSEEVENTF_HWHEEL);
            }
        }
        InputEvent::Key { code, pressed } => {
            if let Some((vk, ext)) = map_keycode_to_vk(code) {
                if pressed {
                    pressed_keys.insert((vk, ext));
                } else {
                    pressed_keys.remove(&(vk, ext));
                }
                send_vk(vk, ext, pressed);
            }
        }
        InputEvent::ReleaseAllKeys => {
            for (vk, ext) in pressed_keys.drain() {
                send_vk(vk, ext, false);
            }
        }
    }
}

fn map_keycode_to_vk(code: KeyCode) -> Option<(u16, bool)> {
    use KeyCode as K;
    let res = match code {
        K::A => (0x41, false),
        K::B => (0x42, false),
        K::C => (0x43, false),
        K::D => (0x44, false),
        K::E => (0x45, false),
        K::F => (0x46, false),
        K::G => (0x47, false),
        K::H => (0x48, false),
        K::I => (0x49, false),
        K::J => (0x4A, false),
        K::K => (0x4B, false),
        K::L => (0x4C, false),
        K::M => (0x4D, false),
        K::N => (0x4E, false),
        K::O => (0x4F, false),
        K::P => (0x50, false),
        K::Q => (0x51, false),
        K::R => (0x52, false),
        K::S => (0x53, false),
        K::T => (0x54, false),
        K::U => (0x55, false),
        K::V => (0x56, false),
        K::W => (0x57, false),
        K::X => (0x58, false),
        K::Y => (0x59, false),
        K::Z => (0x5A, false),

        K::Digit0 => (0x30, false),
        K::Digit1 => (0x31, false),
        K::Digit2 => (0x32, false),
        K::Digit3 => (0x33, false),
        K::Digit4 => (0x34, false),
        K::Digit5 => (0x35, false),
        K::Digit6 => (0x36, false),
        K::Digit7 => (0x37, false),
        K::Digit8 => (0x38, false),
        K::Digit9 => (0x39, false),

        K::F1 => (VK_F1, false),
        K::F2 => (VK_F2, false),
        K::F3 => (VK_F3, false),
        K::F4 => (VK_F4, false),
        K::F5 => (VK_F5, false),
        K::F6 => (VK_F6, false),
        K::F7 => (VK_F7, false),
        K::F8 => (VK_F8, false),
        K::F9 => (VK_F9, false),
        K::F10 => (VK_F10, false),
        K::F11 => (VK_F11, false),
        K::F12 => (VK_F12, false),

        K::Escape => (VK_ESCAPE, false),
        K::Tab => (VK_TAB, false),
        K::CapsLock => (VK_CAPITAL, false),
        K::ShiftLeft => (VK_LSHIFT, false),
        K::ShiftRight => (VK_RSHIFT, true),
        K::ControlLeft => (VK_LCONTROL, false),
        K::ControlRight => (VK_RCONTROL, true),
        K::AltLeft => (VK_LMENU, false),
        K::AltRight => (VK_RMENU, true),
        K::SuperLeft => (VK_LWIN, true),
        K::SuperRight => (VK_RWIN, true),
        K::Space => (VK_SPACE, false),
        K::Enter => (VK_RETURN, false),
        K::Backspace => (VK_BACK, false),

        K::ArrowUp => (VK_UP, true),
        K::ArrowDown => (VK_DOWN, true),
        K::ArrowLeft => (VK_LEFT, true),
        K::ArrowRight => (VK_RIGHT, true),
        K::Home => (VK_HOME, true),
        K::End => (VK_END, true),
        K::PageUp => (VK_PRIOR, true),
        K::PageDown => (VK_NEXT, true),
        K::Insert => (VK_INSERT, true),
        K::Delete => (VK_DELETE, true),
        K::PrintScreen => (VK_SNAPSHOT, true),

        K::Minus => (VK_OEM_MINUS, false),
        K::Equal => (VK_OEM_PLUS, false),
        K::BracketLeft => (VK_OEM_4, false),
        K::BracketRight => (VK_OEM_6, false),
        K::Backslash => (VK_OEM_5, false),
        K::Semicolon => (VK_OEM_1, false),
        K::Quote => (VK_OEM_7, false),
        K::Backquote => (VK_OEM_3, false),
        K::Comma => (VK_OEM_COMMA, false),
        K::Period => (VK_OEM_PERIOD, false),
        K::Slash => (VK_OEM_2, false),
        _ => {
            let _ = (VK_ADD, VK_APPS, VK_CONTROL);
            return None;
        }
    };
    Some(res)
}
