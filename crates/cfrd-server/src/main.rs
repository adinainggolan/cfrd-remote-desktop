use anyhow::{Context, Result};
use cfrd_protocol::{generate_password, StreamSettings};
use cfrd_server::config::{ServerConfig, TunnelMode};
use cfrd_server::tunnel::TunnelGuard;
use cfrd_server::{backend, server, session};
use clap::Parser;
use tokio::net::TcpListener;
use tracing::{error, info};
use tracing_subscriber::EnvFilter;

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .with_env_filter(
            EnvFilter::try_from_default_env().unwrap_or_else(|_| EnvFilter::new("info")),
        )
        .with_target(false)
        .init();

    let mut cfg = ServerConfig::parse();

    let password = match cfg.password.clone() {
        Some(p) if !p.trim().is_empty() => p,
        _ => generate_password(),
    };

    let initial_settings = StreamSettings {
        codec: cfg.codec.into(),
        quality: cfg.quality,
        max_fps: cfg.fps,
        scale_percent: cfg.scale,
    }
    .clamped();

    // If Tailscale Direct P2P mode is selected and --bind is still loopback, bind directly
    // to the host's Tailscale IPv4 (100.64.0.0/10) so only tailnet peers can connect (zero LAN leak).
    if cfg.tunnel == TunnelMode::Tailscale && !cfg.tailscale_serve && cfg.bind == "127.0.0.1" {
        let ts = cfrd_server::tailscale::detect_tailscale(&cfg.tailscale_bin).await?;
        info!(
            "Tailscale Direct P2P: binding WebSocket listener directly to Tailscale IP {}",
            ts.ipv4
        );
        cfg.bind = ts.ipv4;
    }

    // 1. Bind local TCP listener first so cloudflared / tailscale serve can immediately connect to it
    let bind_addr = format!("{}:{}", cfg.bind, cfg.port);
    let listener = TcpListener::bind(&bind_addr)
        .await
        .with_context(|| format!("Failed to bind local WebSocket listener on {bind_addr}"))?;
    info!("Local WebSocket server listening on ws://{bind_addr}/ws");

    // 2. Start desktop lock monitor & prevent Ubuntu idle auto-lock while running
    let locked_rx = session::spawn_lock_monitor().await;
    let mut idle_inhibitor = session::IdleInhibitor::acquire().await;

    // 3. Initialize display capture & input backend (Wayland/X11 / Windows / macOS / Dummy)
    let display = backend::start_backend(cfg.backend, locked_rx.clone())
        .await
        .context("Failed to initialize display backend")?;
    let backend_name = display.backend_name.clone();

    // 4. Start Cloudflare Tunnel (Quick / Named / None)
    let mut tunnel = TunnelGuard::start(&cfg).await?;

    // 5. Print clear connection instructions for the Windows client
    print_startup_banner(&cfg, &backend_name, &password, &tunnel);

    // 6. Run server until Ctrl+C / SIGTERM
    let file_policy = cfrd_server::files::FilePolicy {
        root: cfg.file_root.clone(),
        disabled: cfg.disable_file_transfer,
    };
    tokio::select! {
        res = server::run_ws_server_with_file_policy(listener, password, display, initial_settings, locked_rx, file_policy) => {
            if let Err(err) = res {
                error!("WebSocket server error: {err:#}");
            }
        }
        _ = shutdown_signal() => {
            info!("Shutdown signal received, cleaning up...");
        }
    }

    idle_inhibitor.release().await;
    tunnel.shutdown().await;
    Ok(())
}

fn print_startup_banner(
    cfg: &ServerConfig,
    backend_name: &str,
    password: &str,
    tunnel: &TunnelGuard,
) {
    let tunnel_label = match cfg.tunnel {
        TunnelMode::Quick => "Cloudflare Quick Tunnel (TryCloudflare)",
        TunnelMode::Named => "Cloudflare Named Tunnel (Token)",
        TunnelMode::Tailscale if cfg.tailscale_serve => "Tailscale Serve (HTTPS / WSS)",
        TunnelMode::Tailscale => "Tailscale Direct P2P (WireGuard Mesh)",
        TunnelMode::None => "Disabled (Local / External Tunnel)",
    };

    let connect_url = tunnel
        .public_ws_url
        .as_deref()
        .unwrap_or("<Gunakan domain Named Tunnel Anda, mis. wss://remote.domain.com/ws>");

    let host_os = if cfg!(target_os = "windows") {
        "Windows"
    } else if cfg!(target_os = "macos") {
        "macOS"
    } else {
        "Ubuntu/Linux"
    };

    println!();
    println!("==================================================================");
    println!("  CFRD v{} - Rust Remote Desktop Server ({host_os})", env!("CARGO_PKG_VERSION"));
    println!("==================================================================");
    println!("  Display Backend : {backend_name}");
    println!("  Tunnel Mode     : {tunnel_label}");
    println!("  Local Address   : ws://{}:{}/ws", cfg.bind, cfg.port);
    if let Some(ts_ip) = &tunnel.tailscale_ip {
        println!("  Tailscale IP    : {ts_ip}");
    }
    if let Some(ts_dns) = &tunnel.tailscale_dns {
        println!("  Tailscale DNS   : {ts_dns}");
    }
    if let Some(http_url) = &tunnel.public_http_url {
        println!("  Public HTTPS    : {http_url}");
    }
    let hide_pw = std::env::var("CFRD_HIDE_PASSWORD_LOG")
        .map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
        .unwrap_or(false);
    let display_pw = if hide_pw { "<hidden (CFRD_HIDE_PASSWORD_LOG=1)>" } else { password };
    println!("  Client URL      : {connect_url}");
    if let Some(alt_url) = &tunnel.tailscale_alt_ws_url {
        println!("  Tailscale Alt   : {alt_url}");
    }
    println!("  Password        : {display_pw}");
    println!("==================================================================");
    println!("  Buka CFRD Client (Windows/macOS/Ubuntu/Android), masukkan URL & Password.");
    println!("  Tekan Ctrl+C untuk menghentikan server dan tunnel.");
    println!("==================================================================");
    println!();
}

async fn shutdown_signal() {
    let ctrl_c = async {
        let _ = tokio::signal::ctrl_c().await;
    };

    #[cfg(unix)]
    let terminate = async {
        use tokio::signal::unix::{signal, SignalKind};
        if let Ok(mut sig) = signal(SignalKind::terminate()) {
            sig.recv().await;
        }
    };

    #[cfg(not(unix))]
    let terminate = std::future::pending::<()>();

    tokio::select! {
        _ = ctrl_c => {},
        _ = terminate => {},
    }
}
