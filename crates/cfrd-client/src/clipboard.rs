/// Cross-platform local OS clipboard helper (Windows & Ubuntu via `arboard`;
/// Android relies on the in-app Clipboard panel & IME paste).
#[cfg(not(target_os = "android"))]
pub fn get_local_text() -> Option<String> {
    let mut cb = arboard::Clipboard::new().ok()?;
    let text = cb.get_text().ok()?;
    if text.is_empty() || text.len() > 1024 * 1024 {
        return None;
    }
    Some(text)
}

#[cfg(target_os = "android")]
pub fn get_local_text() -> Option<String> {
    None
}

#[cfg(not(target_os = "android"))]
pub fn set_local_text(text: &str) -> bool {
    if text.len() > 1024 * 1024 {
        return false;
    }
    if let Ok(mut cb) = arboard::Clipboard::new() {
        return cb.set_text(text.to_string()).is_ok();
    }
    false
}

#[cfg(target_os = "android")]
pub fn set_local_text(_text: &str) -> bool {
    false
}
