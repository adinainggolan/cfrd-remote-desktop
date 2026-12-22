pub mod app;
pub mod clipboard;
pub mod config;
pub mod i18n;
pub mod input;
pub mod network;
pub mod tailscale;
pub mod updater;

use std::path::PathBuf;

/// Optional platform-specific callbacks supplied by host entrypoints (e.g. Android `NativeActivity`).
#[derive(Default)]
pub struct PlatformHooks {
    /// Override directory for saving `client_profile.json` (used on Android internal storage).
    pub config_dir: Option<PathBuf>,
    /// Show or hide the platform soft keyboard (Android IME).
    pub set_soft_keyboard: Option<Box<dyn Fn(bool) + Send + Sync>>,
    /// Query current safe-area insets `[left, top, right, bottom]` in physical pixels
    /// (excluding Android status bar, camera cutout, and system navigation buttons).
    pub get_safe_insets: Option<Box<dyn Fn() -> [f32; 4] + Send + Sync>>,
    /// Enter or exit immersive fullscreen mode on mobile platforms (Android system bars).
    pub set_fullscreen: Option<Box<dyn Fn(bool) + Send + Sync>>,
    /// Open an external HTTPS URL in the host OS browser (used on Android via JNI Intent).
    pub open_url: Option<Box<dyn Fn(&str) + Send + Sync>>,
}

/// Ensure rustls has a process-wide crypto provider (`ring`) on non-Windows targets (Ubuntu & Android).
#[allow(deprecated)]
pub fn init_tls_provider() {
    #[cfg(not(windows))]
    {
        let _ = rustls::crypto::ring::default_provider().install_default();
    }
}
