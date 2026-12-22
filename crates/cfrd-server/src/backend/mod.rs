pub mod dummy;

#[cfg(target_os = "linux")]
pub mod wayland;
#[cfg(target_os = "linux")]
pub mod x11;
#[cfg(target_os = "windows")]
pub mod windows;
#[cfg(target_os = "macos")]
pub mod macos;

use std::sync::Arc;

use anyhow::Result;
use cfrd_protocol::InputEvent;
use tokio::sync::{mpsc, watch};
#[cfg(any(target_os = "linux", target_os = "windows", target_os = "macos"))]
use tracing::info;
use tracing::warn;

use crate::config::BackendChoice;
use crate::encoder::RawI420Frame;

pub struct DisplayHandle {
    pub backend_name: String,
    pub initial_size: (u32, u32),
    pub frames_rx: watch::Receiver<Option<Arc<RawI420Frame>>>,
    pub input_tx: mpsc::UnboundedSender<InputEvent>,
}

pub async fn start_backend(
    choice: BackendChoice,
    locked_rx: watch::Receiver<bool>,
) -> Result<DisplayHandle> {
    let _ = &locked_rx;
    match choice {
        BackendChoice::Dummy => dummy::start().await,

        #[cfg(target_os = "linux")]
        BackendChoice::Wayland => wayland::start(locked_rx).await,
        #[cfg(target_os = "linux")]
        BackendChoice::X11 => x11::start().await,
        #[cfg(target_os = "linux")]
        BackendChoice::Auto => {
            let session_type = std::env::var("XDG_SESSION_TYPE").unwrap_or_default();
            let has_wayland = std::env::var("WAYLAND_DISPLAY").is_ok()
                || session_type.eq_ignore_ascii_case("wayland");
            let has_x11 = std::env::var("DISPLAY").is_ok();

            if has_wayland {
                info!("Detected Wayland session; initializing Wayland Portal + PipeWire backend...");
                match wayland::start(locked_rx).await {
                    Ok(handle) => return Ok(handle),
                    Err(err) => {
                        warn!("Wayland backend initialization failed: {err:#}");
                        if has_x11 {
                            warn!("Falling back to X11 backend...");
                            return x11::start().await;
                        }
                        return Err(err);
                    }
                }
            }

            if has_x11 {
                info!("Detected X11 session; initializing X11 (x11rb + XTest) backend...");
                return x11::start().await;
            }

            anyhow::bail!(
                "No Wayland (WAYLAND_DISPLAY) or X11 (DISPLAY) session detected. \
                 Run inside an Ubuntu desktop session, set DISPLAY=:0, or use --backend dummy for testing."
            );
        }

        #[cfg(target_os = "windows")]
        BackendChoice::Auto | BackendChoice::Windows => {
            info!("Initializing Windows native display backend (GDI + SendInput)...");
            windows::start().await
        }

        #[cfg(target_os = "macos")]
        BackendChoice::Auto | BackendChoice::Macos => {
            info!("Initializing macOS native display backend (CoreGraphics + CGEventPost)...");
            macos::start().await
        }

        other => {
            warn!("Backend {other:?} is not supported on this OS; falling back to dummy backend.");
            dummy::start().await
        }
    }
}
