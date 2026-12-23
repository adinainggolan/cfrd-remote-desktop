use cfrd_protocol::VideoCodec;
use clap::{Parser, ValueEnum};

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum CodecChoice {
    /// H.264 video stream (lowest bandwidth, recommended for Cloudflare Tunnel)
    H264,
    /// Dirty-Tile JPEG region delta (sharpest text, tiny updates on desktop work)
    DeltaTiles,
    /// Classic full-frame MJPEG
    Mjpeg,
}

impl From<CodecChoice> for VideoCodec {
    fn from(c: CodecChoice) -> Self {
        match c {
            CodecChoice::H264 => VideoCodec::H264,
            CodecChoice::DeltaTiles => VideoCodec::DeltaTiles,
            CodecChoice::Mjpeg => VideoCodec::Mjpeg,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum TunnelMode {
    /// Instant free TryCloudflare tunnel (https://<random>.trycloudflare.com)
    Quick,
    /// Named Cloudflare Tunnel using a token from Cloudflare Zero Trust Dashboard
    Named,
    /// Direct WireGuard P2P mesh via Tailscale (ws://<100.x.y.z>:port/ws or Tailscale Serve wss://<host>.ts.net/ws)
    Tailscale,
    /// Do not spawn cloudflared (use external cloudflared service or direct LAN)
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum BackendChoice {
    /// Automatically detect the native display backend (Wayland/X11 on Linux, Win32 on Windows, CoreGraphics on macOS)
    Auto,
    /// Wayland desktop via xdg-desktop-portal RemoteDesktop + PipeWire/GStreamer (Linux)
    Wayland,
    /// X11 desktop via pure-Rust x11rb GetImage + XTest (Linux)
    X11,
    /// Windows desktop via Win32 GDI capture + SendInput (Windows)
    Windows,
    /// macOS desktop via CoreGraphics screen capture + CGEventPost (macOS)
    Macos,
    /// Synthetic test screen (useful for headless testing without a display)
    Dummy,
}

#[derive(Debug, Clone, Parser)]
#[command(
    name = "cfrd-server",
    about = "Cross-Platform Remote Desktop Server (Ubuntu / Windows / macOS) over Cloudflare Tunnel (Rust)",
    version
)]
pub struct ServerConfig {
    /// Local bind address (keep 127.0.0.1 when using Cloudflare Tunnel)
    #[arg(long, default_value = "127.0.0.1", env = "CFRD_BIND")]
    pub bind: String,

    /// Local TCP port for the WebSocket server
    #[arg(short, long, default_value_t = 8443, env = "CFRD_PORT")]
    pub port: u16,

    /// Shared password required for client authentication (auto-generated if omitted)
    #[arg(long, env = "CFRD_PASSWORD")]
    pub password: Option<String>,

    /// Cloudflare Tunnel mode
    #[arg(long, value_enum, default_value_t = TunnelMode::None, env = "CFRD_TUNNEL")]
    pub tunnel: TunnelMode,

    /// Cloudflare Named Tunnel token (required when --tunnel=named)
    #[arg(long, env = "CF_TUNNEL_TOKEN")]
    pub tunnel_token: Option<String>,

    /// Public URL configured in Cloudflare Zero Trust Tunnel (optional)
    #[arg(long, env = "CFRD_PUBLIC_URL")]
    pub public_url: Option<String>,

    /// Path to the cloudflared binary
    #[arg(long, default_value = "cloudflared", env = "CLOUDFLARED_BIN")]
    pub cloudflared_bin: String,

    /// Path to the tailscale CLI binary (used when --tunnel=tailscale)
    #[arg(long, default_value = "tailscale", env = "TAILSCALE_BIN")]
    pub tailscale_bin: String,

    /// Use `tailscale serve` for HTTPS/WSS inside your tailnet (requires HTTPS enabled in Tailscale)
    #[arg(long, default_value_t = false, env = "CFRD_TAILSCALE_SERVE")]
    pub tailscale_serve: bool,

    /// Display capture & input backend
    #[arg(long, value_enum, default_value_t = BackendChoice::Auto, env = "CFRD_BACKEND")]
    pub backend: BackendChoice,

    /// Default video codec for new clients (clients can switch live at any time)
    #[arg(long, value_enum, default_value_t = CodecChoice::H264, env = "CFRD_CODEC")]
    pub codec: CodecChoice,

    /// Initial JPEG/H.264 quality (20-95)
    #[arg(long, default_value_t = 68, env = "CFRD_QUALITY")]
    pub quality: u8,

    /// Initial maximum FPS (5-60)
    #[arg(long, default_value_t = 60, env = "CFRD_FPS")]
    pub fps: u8,

    /// Initial resolution scale percentage (25-100)
    #[arg(long, default_value_t = 100, env = "CFRD_SCALE")]
    pub scale: u8,

    /// Confine file browser & file transfers to this directory (defaults to $HOME)
    #[arg(long, env = "CFRD_FILE_ROOT")]
    pub file_root: Option<std::path::PathBuf>,

    /// Disable remote file listing, upload, and download completely
    #[arg(long, default_value_t = false, env = "CFRD_DISABLE_FILE_TRANSFER")]
    pub disable_file_transfer: bool,

    /// Maximum authenticated session duration in minutes (0 = unlimited)
    #[arg(long = "session-timeout", default_value_t = 0, env = "CFRD_SESSION_TIMEOUT_MINS")]
    pub session_timeout_mins: u64,

    /// Disconnect client automatically after N minutes of input inactivity (0 = unlimited)
    #[arg(long = "idle-timeout", default_value_t = 0, env = "CFRD_IDLE_TIMEOUT_MINS")]
    pub idle_timeout_mins: u64,

    /// Maximum simultaneous client sessions allowed on this server (1-64)
    #[arg(long = "max-sessions", default_value_t = 32, env = "CFRD_MAX_SESSIONS")]
    pub max_sessions: usize,

    /// Install & enable OS auto-start on boot/login (Ubuntu systemd, Windows Registry, macOS LaunchAgent)
    #[arg(long, default_value_t = false)]
    pub install_autostart: bool,

    /// Disable & remove OS auto-start entry
    #[arg(long, default_value_t = false)]
    pub uninstall_autostart: bool,

    /// Show current OS auto-start status and exit
    #[arg(long, default_value_t = false)]
    pub autostart_status: bool,
}
