use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum MouseButton {
    Left,
    Right,
    Middle,
    Back,
    Forward,
}

impl MouseButton {
    /// Linux evdev button code (linux/input-event-codes.h) used by Wayland RemoteDesktop portal.
    pub fn to_evdev_code(self) -> i32 {
        match self {
            MouseButton::Left => 0x110,    // BTN_LEFT
            MouseButton::Right => 0x111,   // BTN_RIGHT
            MouseButton::Middle => 0x112,  // BTN_MIDDLE
            MouseButton::Back => 0x113,    // BTN_SIDE
            MouseButton::Forward => 0x114, // BTN_EXTRA
        }
    }

    /// X11 button number used by XTest FakeInput.
    pub fn to_x11_button(self) -> u8 {
        match self {
            MouseButton::Left => 1,
            MouseButton::Middle => 2,
            MouseButton::Right => 3,
            MouseButton::Back => 8,
            MouseButton::Forward => 9,
        }
    }
}

/// Platform-independent key code covering standard US/ISO keyboard keys,
/// modifiers, navigation, function keys, and punctuation.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum KeyCode {
    // Letters
    A, B, C, D, E, F, G, H, I, J, K, L, M,
    N, O, P, Q, R, S, T, U, V, W, X, Y, Z,

    // Top-row digits
    Digit0, Digit1, Digit2, Digit3, Digit4,
    Digit5, Digit6, Digit7, Digit8, Digit9,

    // Function keys
    F1, F2, F3, F4, F5, F6, F7, F8, F9, F10, F11, F12,

    // Modifiers
    ControlLeft,
    ControlRight,
    ShiftLeft,
    ShiftRight,
    AltLeft,
    AltRight,
    SuperLeft,
    SuperRight,

    // Control & whitespace
    Enter,
    Escape,
    Backspace,
    Tab,
    Space,
    CapsLock,
    PrintScreen,
    Pause,

    // Navigation
    ArrowUp,
    ArrowDown,
    ArrowLeft,
    ArrowRight,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,

    // Punctuation
    Minus,
    Equal,
    BracketLeft,
    BracketRight,
    Backslash,
    Semicolon,
    Quote,
    Backquote,
    Comma,
    Period,
    Slash,
}

impl KeyCode {
    /// Linux evdev keycode (from `linux/input-event-codes.h`).
    /// Used by `org.freedesktop.portal.RemoteDesktop.NotifyKeyboardKeycode`.
    pub fn to_evdev_keycode(self) -> i32 {
        match self {
            KeyCode::Escape => 1,
            KeyCode::Digit1 => 2,
            KeyCode::Digit2 => 3,
            KeyCode::Digit3 => 4,
            KeyCode::Digit4 => 5,
            KeyCode::Digit5 => 6,
            KeyCode::Digit6 => 7,
            KeyCode::Digit7 => 8,
            KeyCode::Digit8 => 9,
            KeyCode::Digit9 => 10,
            KeyCode::Digit0 => 11,
            KeyCode::Minus => 12,
            KeyCode::Equal => 13,
            KeyCode::Backspace => 14,
            KeyCode::Tab => 15,
            KeyCode::Q => 16,
            KeyCode::W => 17,
            KeyCode::E => 18,
            KeyCode::R => 19,
            KeyCode::T => 20,
            KeyCode::Y => 21,
            KeyCode::U => 22,
            KeyCode::I => 23,
            KeyCode::O => 24,
            KeyCode::P => 25,
            KeyCode::BracketLeft => 26,
            KeyCode::BracketRight => 27,
            KeyCode::Enter => 28,
            KeyCode::ControlLeft => 29,
            KeyCode::A => 30,
            KeyCode::S => 31,
            KeyCode::D => 32,
            KeyCode::F => 33,
            KeyCode::G => 34,
            KeyCode::H => 35,
            KeyCode::J => 36,
            KeyCode::K => 37,
            KeyCode::L => 38,
            KeyCode::Semicolon => 39,
            KeyCode::Quote => 40,
            KeyCode::Backquote => 41,
            KeyCode::ShiftLeft => 42,
            KeyCode::Backslash => 43,
            KeyCode::Z => 44,
            KeyCode::X => 45,
            KeyCode::C => 46,
            KeyCode::V => 47,
            KeyCode::B => 48,
            KeyCode::N => 49,
            KeyCode::M => 50,
            KeyCode::Comma => 51,
            KeyCode::Period => 52,
            KeyCode::Slash => 53,
            KeyCode::ShiftRight => 54,
            KeyCode::AltLeft => 56,
            KeyCode::Space => 57,
            KeyCode::CapsLock => 58,
            KeyCode::F1 => 59,
            KeyCode::F2 => 60,
            KeyCode::F3 => 61,
            KeyCode::F4 => 62,
            KeyCode::F5 => 63,
            KeyCode::F6 => 64,
            KeyCode::F7 => 65,
            KeyCode::F8 => 66,
            KeyCode::F9 => 67,
            KeyCode::F10 => 68,
            KeyCode::F11 => 87,
            KeyCode::F12 => 88,
            KeyCode::ControlRight => 97,
            KeyCode::PrintScreen => 99,
            KeyCode::AltRight => 100,
            KeyCode::Home => 102,
            KeyCode::ArrowUp => 103,
            KeyCode::PageUp => 104,
            KeyCode::ArrowLeft => 105,
            KeyCode::ArrowRight => 106,
            KeyCode::End => 107,
            KeyCode::ArrowDown => 108,
            KeyCode::PageDown => 109,
            KeyCode::Insert => 110,
            KeyCode::Delete => 111,
            KeyCode::Pause => 119,
            KeyCode::SuperLeft => 125,
            KeyCode::SuperRight => 126,
        }
    }

    /// Standard X11 keysym (from `X11/keysymdef.h`).
    /// Used by X11 backend to resolve active keycodes and Wayland keysym fallback.
    pub fn to_x11_keysym(self) -> u32 {
        match self {
            KeyCode::A => 0x0061,
            KeyCode::B => 0x0062,
            KeyCode::C => 0x0063,
            KeyCode::D => 0x0064,
            KeyCode::E => 0x0065,
            KeyCode::F => 0x0066,
            KeyCode::G => 0x0067,
            KeyCode::H => 0x0068,
            KeyCode::I => 0x0069,
            KeyCode::J => 0x006a,
            KeyCode::K => 0x006b,
            KeyCode::L => 0x006c,
            KeyCode::M => 0x006d,
            KeyCode::N => 0x006e,
            KeyCode::O => 0x006f,
            KeyCode::P => 0x0070,
            KeyCode::Q => 0x0071,
            KeyCode::R => 0x0072,
            KeyCode::S => 0x0073,
            KeyCode::T => 0x0074,
            KeyCode::U => 0x0075,
            KeyCode::V => 0x0076,
            KeyCode::W => 0x0077,
            KeyCode::X => 0x0078,
            KeyCode::Y => 0x0079,
            KeyCode::Z => 0x007a,

            KeyCode::Digit0 => 0x0030,
            KeyCode::Digit1 => 0x0031,
            KeyCode::Digit2 => 0x0032,
            KeyCode::Digit3 => 0x0033,
            KeyCode::Digit4 => 0x0034,
            KeyCode::Digit5 => 0x0035,
            KeyCode::Digit6 => 0x0036,
            KeyCode::Digit7 => 0x0037,
            KeyCode::Digit8 => 0x0038,
            KeyCode::Digit9 => 0x0039,

            KeyCode::F1 => 0xffbe,
            KeyCode::F2 => 0xffbf,
            KeyCode::F3 => 0xffc0,
            KeyCode::F4 => 0xffc1,
            KeyCode::F5 => 0xffc2,
            KeyCode::F6 => 0xffc3,
            KeyCode::F7 => 0xffc4,
            KeyCode::F8 => 0xffc5,
            KeyCode::F9 => 0xffc6,
            KeyCode::F10 => 0xffc7,
            KeyCode::F11 => 0xffc8,
            KeyCode::F12 => 0xffc9,

            KeyCode::ShiftLeft => 0xffe1,
            KeyCode::ShiftRight => 0xffe2,
            KeyCode::ControlLeft => 0xffe3,
            KeyCode::ControlRight => 0xffe4,
            KeyCode::CapsLock => 0xffe5,
            KeyCode::AltLeft => 0xffe9,
            KeyCode::AltRight => 0xffea,
            KeyCode::SuperLeft => 0xffeb,
            KeyCode::SuperRight => 0xffec,

            KeyCode::Backspace => 0xff08,
            KeyCode::Tab => 0xff09,
            KeyCode::Enter => 0xff0d,
            KeyCode::Pause => 0xff13,
            KeyCode::Escape => 0xff1b,
            KeyCode::Space => 0x0020,
            KeyCode::PrintScreen => 0xff61,
            KeyCode::Insert => 0xff63,
            KeyCode::Delete => 0xffff,

            KeyCode::Home => 0xff50,
            KeyCode::ArrowLeft => 0xff51,
            KeyCode::ArrowUp => 0xff52,
            KeyCode::ArrowRight => 0xff53,
            KeyCode::ArrowDown => 0xff54,
            KeyCode::PageUp => 0xff55,
            KeyCode::PageDown => 0xff56,
            KeyCode::End => 0xff57,

            KeyCode::Minus => 0x002d,
            KeyCode::Equal => 0x003d,
            KeyCode::BracketLeft => 0x005b,
            KeyCode::BracketRight => 0x005d,
            KeyCode::Backslash => 0x005c,
            KeyCode::Semicolon => 0x003b,
            KeyCode::Quote => 0x0027,
            KeyCode::Backquote => 0x0060,
            KeyCode::Comma => 0x002c,
            KeyCode::Period => 0x002e,
            KeyCode::Slash => 0x002f,
        }
    }

    pub fn is_modifier(self) -> bool {
        matches!(
            self,
            KeyCode::ControlLeft
                | KeyCode::ControlRight
                | KeyCode::ShiftLeft
                | KeyCode::ShiftRight
                | KeyCode::AltLeft
                | KeyCode::AltRight
                | KeyCode::SuperLeft
                | KeyCode::SuperRight
        )
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub enum InputEvent {
    /// Normalized pointer position in `[0.0, 1.0]` relative to the captured display.
    MouseMove { x: f32, y: f32 },
    MouseButton { button: MouseButton, pressed: bool },
    /// Scroll wheel delta in scroll "notches" (positive y = scroll up, negative y = scroll down).
    MouseScroll { delta_x: f32, delta_y: f32 },
    /// Press or release a physical/logical key.
    Key { code: KeyCode, pressed: bool },
    /// Release all currently pressed keys/modifiers (sent on focus loss or disconnect).
    ReleaseAllKeys,
}
