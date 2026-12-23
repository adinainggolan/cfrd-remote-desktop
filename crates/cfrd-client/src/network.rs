use std::collections::HashMap;
use std::fs::File;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use anyhow::{bail, Context, Result};
use cfrd_protocol::{
    compute_auth_response, ClientMessage, DirtyTile, FileEntry, FrameEncoding, InputEvent,
    MouseButton, ServerMessage, StreamSettings, MAX_MESSAGE_BYTES, PROTOCOL_VERSION,
};
use eframe::egui;
use futures_util::{SinkExt, StreamExt};
use openh264::decoder::Decoder as H264Decoder;
use openh264::formats::YUVSource;
use tokio::io::AsyncReadExt;
use tokio::sync::mpsc;
use tokio_tungstenite::tungstenite::client::IntoClientRequest;
use tokio_tungstenite::tungstenite::http::HeaderValue;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tracing::{info, warn};
use zune_jpeg::zune_core::colorspace::ColorSpace;
use zune_jpeg::zune_core::options::DecoderOptions;
use zune_jpeg::JpegDecoder;

use crate::i18n::Language;

#[derive(Debug, Clone)]
pub struct ConnectParams {
    pub server_url: String,
    pub password: String,
    pub cf_access_client_id: String,
    pub cf_access_client_secret: String,
    pub initial_settings: StreamSettings,
    pub language: Language,
}

#[derive(Debug)]
pub enum NetworkCommand {
    Input(InputEvent),
    DoubleClick,
    UpdateSettings(StreamSettings),
    SetViewport {
        width: u32,
        height: u32,
    },
    LockSession,
    UnlockSession(String),
    ClipboardSet(String),
    ClipboardGet,
    FileList(String),
    UploadFile {
        transfer_id: u64,
        local_path: PathBuf,
        remote_dir: String,
    },
    DownloadFile {
        transfer_id: u64,
        remote_path: String,
        local_dest_dir: PathBuf,
    },
    Disconnect,
}

pub enum FrameUpdate {
    Full(egui::ColorImage),
    Partial {
        screen_size: [usize; 2],
        patches: Vec<([usize; 2], egui::ColorImage)>,
    },
}

pub type FrameQueue = Arc<Mutex<Vec<FrameUpdate>>>;

fn push_full_frame(queue: &FrameQueue, image: egui::ColorImage) {
    if let Ok(mut q) = queue.lock() {
        // Full frame supersedes any older queued frames/patches -> zero lag buildup
        q.clear();
        q.push(FrameUpdate::Full(image));
    }
}

fn push_partial_frame(
    queue: &FrameQueue,
    screen_size: [usize; 2],
    patches: Vec<([usize; 2], egui::ColorImage)>,
) {
    if patches.is_empty() {
        return;
    }
    if let Ok(mut q) = queue.lock() {
        q.push(FrameUpdate::Partial {
            screen_size,
            patches,
        });
    }
}

#[derive(Debug)]
pub enum NetworkEvent {
    Connecting(String),
    Connected {
        hostname: String,
        display_backend: String,
        width: u32,
        height: u32,
    },
    FrameReady {
        compressed_bytes: usize,
    },
    SessionState {
        locked: bool,
        message: String,
    },
    UnlockResult {
        ok: bool,
        message: String,
    },
    ClipboardReceived(String),
    FileList {
        path: String,
        parent_path: Option<String>,
        entries: Vec<FileEntry>,
        error: Option<String>,
    },
    TransferProgress {
        transfer_id: u64,
        is_upload: bool,
        file_name: String,
        transferred: u64,
        total: u64,
        done: bool,
        saved_path: Option<String>,
        error: Option<String>,
    },
    RttMs(u64),
    Notice(String),
    Disconnected {
        reason: String,
        auth_rejected: bool,
        user_requested: bool,
    },
}

enum DecodeJob {
    H264 {
        frame_id: u64,
        data: Vec<u8>,
    },
    Jpeg {
        frame_id: u64,
        data: Vec<u8>,
    },
    TileFrame {
        frame_id: u64,
        screen_width: u32,
        screen_height: u32,
        is_full: bool,
        tiles: Vec<DirtyTile>,
        compressed_bytes: usize,
    },
}

/// Normalize user-entered URL into a valid WebSocket URL (`wss://.../ws` or `ws://.../ws`).
/// Supports Cloudflare Tunnel domains (`https://`, `wss://`, bare domain), Tailscale CGNAT IPs
/// (`100.64.0.0/10`, defaulting to `:8443`), Tailscale MagicDNS (`*.ts.net`), and local LAN IPs.
pub fn normalize_ws_url(raw: &str) -> Result<String> {
    normalize_ws_url_with_lang(raw, Language::Id)
}

pub fn normalize_ws_url_with_lang(raw: &str, lang: Language) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!(
            "{}",
            lang.tr(
                "Server URL tidak boleh kosong.",
                "Server URL cannot be empty.",
                "服务器地址不能为空。",
            )
        );
    }

    let with_scheme = if trimmed.starts_with("wss://") || trimmed.starts_with("ws://") {
        trimmed.to_string()
    } else if let Some(rest) = trimmed.strip_prefix("https://") {
        format!("wss://{rest}")
    } else if let Some(rest) = trimmed.strip_prefix("http://") {
        format!("ws://{rest}")
    } else if trimmed.contains("://") {
        bail!(
            "{}",
            lang.tr(
                "Skema URL tidak didukung (harus ws://, wss://, http://, atau https://)",
                "Unsupported URL scheme (must be ws://, wss://, http://, or https://)",
                "不支持的 URL 协议（必须为 ws://、wss://、http:// 或 https://）",
            )
        );
    } else {
        let host_port = trimmed.split('/').next().unwrap_or(trimmed);
        let (host_only, has_port) = match host_port.rsplit_once(':') {
            Some((h, p)) if !h.contains(':') && p.parse::<u16>().is_ok() => (h, true),
            _ => (host_port, false),
        };

        if crate::tailscale::is_tailscale_ipv4(host_only) {
            if has_port {
                format!("ws://{trimmed}")
            } else {
                let path = trimmed.strip_prefix(host_port).unwrap_or("");
                format!("ws://{host_only}:8443{path}")
            }
        } else if crate::tailscale::is_tailscale_magic_dns(host_only) {
            if has_port {
                format!("ws://{trimmed}")
            } else {
                format!("wss://{trimmed}")
            }
        } else if trimmed.starts_with("127.0.0.1")
            || trimmed.starts_with("localhost")
            || trimmed.starts_with("192.168.")
            || trimmed.starts_with("10.")
        {
            if has_port {
                format!("ws://{trimmed}")
            } else {
                let path = trimmed.strip_prefix(host_port).unwrap_or("");
                format!("ws://{host_only}:8443{path}")
            }
        } else {
            format!("wss://{trimmed}")
        }
    };

    let mut parsed = url::Url::parse(&with_scheme).with_context(|| {
        format!(
            "{}: '{raw}'",
            lang.tr("URL tidak valid", "Invalid URL", "无效的 URL")
        )
    })?;

    if parsed.scheme() != "ws" && parsed.scheme() != "wss" {
        bail!(
            "{}",
            lang.tr(
                "Skema URL tidak didukung (harus ws:// atau wss://)",
                "Unsupported URL scheme (must be ws:// or wss://)",
                "不支持的 URL 协议（必须为 ws:// 或 wss://）",
            )
        );
    }

    if parsed.path().is_empty() || parsed.path() == "/" {
        parsed.set_path("/ws");
    }

    Ok(parsed.to_string())
}

pub fn spawn_network_session(
    rt: &tokio::runtime::Handle,
    params: ConnectParams,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
    frame_queue: FrameQueue,
    repaint_ctx: egui::Context,
) -> mpsc::UnboundedSender<NetworkCommand> {
    let (cmd_tx, cmd_rx) = mpsc::unbounded_channel();

    rt.spawn(async move {
        if let Err(err) = run_session(
            params,
            cmd_rx,
            event_tx.clone(),
            frame_queue,
            repaint_ctx.clone(),
        )
        .await
        {
            let reason = format!("{err:#}");
            let auth_rejected = reason.contains("Autentikasi ditolak")
                || reason.contains("Authentication rejected")
                || reason.contains("身份验证被拒绝")
                || reason.contains("Versi protokol tidak cocok")
                || reason.contains("Protocol version mismatch")
                || reason.contains("协议版本不匹配");
            let _ = event_tx.send(NetworkEvent::Disconnected {
                reason,
                auth_rejected,
                user_requested: false,
            });
            repaint_ctx.request_repaint();
        }
    });

    cmd_tx
}

async fn run_session(
    params: ConnectParams,
    mut cmd_rx: mpsc::UnboundedReceiver<NetworkCommand>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
    frame_queue: FrameQueue,
    repaint_ctx: egui::Context,
) -> Result<()> {
    crate::init_tls_provider();
    let lang = params.language;
    let ws_url = normalize_ws_url_with_lang(&params.server_url, lang)?;
    let _ = event_tx.send(NetworkEvent::Connecting(ws_url.clone()));
    repaint_ctx.request_repaint();

    let mut request = ws_url
        .as_str()
        .into_client_request()
        .context("Failed to construct WebSocket request")?;

    let cf_id = params.cf_access_client_id.trim();
    let cf_secret = params.cf_access_client_secret.trim();
    if !cf_id.is_empty() && !cf_secret.is_empty() {
        request.headers_mut().insert(
            "CF-Access-Client-Id",
            HeaderValue::from_str(cf_id).context("Invalid CF-Access-Client-Id header")?,
        );
        request.headers_mut().insert(
            "CF-Access-Client-Secret",
            HeaderValue::from_str(cf_secret).context("Invalid CF-Access-Client-Secret header")?,
        );
    }

    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(MAX_MESSAGE_BYTES);
    ws_cfg.max_frame_size = Some(MAX_MESSAGE_BYTES);

    info!("Connecting to {ws_url}...");
    let (ws_stream, _resp) = tokio::time::timeout(
        Duration::from_secs(15),
        tokio_tungstenite::connect_async_with_config(request, Some(ws_cfg), true),
    )
    .await
    .context(lang.tr(
        "Koneksi timeout (15 detik). Pastikan tunnel / server aktif.",
        "Connection timed out (15s). Make sure the server / tunnel is active.",
        "连接超时（15秒）。请确保服务器或隧道已启动。",
    ))?
    .context(lang.tr(
        "Gagal terhubung ke server WebSocket",
        "Failed to connect to WebSocket server",
        "无法连接到 WebSocket 服务器",
    ))?;

    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    // Step 1: Receive AuthChallenge
    let challenge = tokio::time::timeout(Duration::from_secs(10), read_server_msg(&mut ws_rx, lang))
        .await
        .context(lang.tr(
            "Timeout menunggu challenge autentikasi dari server",
            "Timed out waiting for authentication challenge from server",
            "等待服务器身份验证质询超时",
        ))??;

    let (server_proto, nonce) = match challenge {
        ServerMessage::AuthChallenge {
            protocol_version,
            nonce,
        } => (protocol_version, nonce),
        other => bail!(
            "{}: {other:?}",
            lang.tr(
                "Pesan awal tak terduga dari server",
                "Unexpected initial message from server",
                "收到来自服务器的意外初始消息",
            )
        ),
    };

    if server_proto != PROTOCOL_VERSION {
        bail!(
            "{} (server={server_proto}, client={PROTOCOL_VERSION})",
            lang.tr(
                "Versi protokol tidak cocok",
                "Protocol version mismatch",
                "协议版本不匹配",
            )
        );
    }

    // Step 2: Send HMAC-SHA256 AuthResponse
    let default_client_name = if cfg!(target_os = "android") {
        "android-client"
    } else if cfg!(target_os = "linux") {
        "ubuntu-client"
    } else if cfg!(target_os = "macos") {
        "macos-client"
    } else {
        "windows-client"
    };
    let client_name = std::env::var("COMPUTERNAME")
        .or_else(|_| std::env::var("HOSTNAME"))
        .or_else(|_| std::fs::read_to_string("/etc/hostname").map(|s| s.trim().to_string()))
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| default_client_name.to_string());

    let response = compute_auth_response(&params.password, &nonce);
    let auth_resp = ClientMessage::AuthResponse {
        protocol_version: PROTOCOL_VERSION,
        response,
        client_name,
    };
    ws_tx.send(Message::Binary(auth_resp.to_bytes()?)).await?;

    // Step 3: Receive AuthResult
    let auth_result = tokio::time::timeout(Duration::from_secs(10), read_server_msg(&mut ws_rx, lang))
        .await
        .context(lang.tr(
            "Timeout menunggu hasil autentikasi",
            "Timed out waiting for authentication result",
            "等待身份验证结果超时",
        ))??;

    let (width, height, hostname, display_backend) = match auth_result {
        ServerMessage::AuthResult {
            ok: true,
            width,
            height,
            hostname,
            display_backend,
            message,
        } => {
            info!("Authenticated: {message}");
            (width, height, hostname, display_backend)
        }
        ServerMessage::AuthResult {
            ok: false,
            message,
            ..
        } => {
            bail!(
                "{}: {message}",
                lang.tr(
                    "Autentikasi ditolak",
                    "Authentication rejected",
                    "身份验证被拒绝",
                )
            );
        }
        other => bail!(
            "{}: {other:?}",
            lang.tr(
                "Respon autentikasi tak terduga",
                "Unexpected authentication response",
                "收到意外的身份验证响应",
            )
        ),
    };

    // Send initial preferred stream settings (codec, quality, fps, scale)
    let settings_msg = ClientMessage::UpdateSettings(params.initial_settings.clamped());
    ws_tx.send(Message::Binary(settings_msg.to_bytes()?)).await?;

    let _ = event_tx.send(NetworkEvent::Connected {
        hostname,
        display_backend,
        width,
        height,
    });
    repaint_ctx.request_repaint();

    // Spawn dedicated FIFO off-loop decoder thread supporting H.264, Dirty-Tile Delta (set_partial), and MJPEG.
    let (dec_tx, dec_rx) = std::sync::mpsc::channel::<DecodeJob>();
    let (ack_tx, mut ack_rx) = mpsc::unbounded_channel::<(u64, bool)>(); // (frame_id, need_keyframe)
    {
        let queue_dec = frame_queue.clone();
        let event_tx_dec = event_tx.clone();
        let ack_tx_dec = ack_tx.clone();
        let repaint_dec = repaint_ctx.clone();

        std::thread::Builder::new()
            .name("cfrd-video-decoder".into())
            .spawn(move || {
                let mut h264_decoder: Option<H264Decoder> = None;
                let mut rgb_scratch: Vec<u8> = Vec::new();

                while let Ok(job) = dec_rx.recv() {
                    match job {
                        DecodeJob::H264 { frame_id, data } => {
                            let compressed_bytes = data.len();
                            // Send ACK early as soon as decode begins so network RTT overlaps with CPU decode
                            let _ = ack_tx_dec.send((frame_id, false));

                            if h264_decoder.is_none() {
                                match H264Decoder::new() {
                                    Ok(d) => h264_decoder = Some(d),
                                    Err(err) => {
                                        warn!("Failed to init OpenH264 decoder: {err:?}");
                                        let _ = ack_tx_dec.send((frame_id, true));
                                        continue;
                                    }
                                }
                            }

                            let dec = h264_decoder.as_mut().unwrap();
                            match dec.decode(&data) {
                                Ok(Some(yuv)) => {
                                    let (w, h) = yuv.dimensions();
                                    rgb_scratch.resize(w * h * 3, 0);
                                    yuv.write_rgb8(&mut rgb_scratch);
                                    let image = egui::ColorImage::from_rgb([w, h], &rgb_scratch);
                                    push_full_frame(&queue_dec, image);
                                    let _ = event_tx_dec.send(NetworkEvent::FrameReady {
                                        compressed_bytes,
                                    });
                                    repaint_dec.request_repaint();
                                }
                                Ok(None) => {}
                                Err(err) => {
                                    warn!("H.264 decode error on frame #{frame_id}: {err:?}; requesting fresh keyframe");
                                    h264_decoder = None;
                                    let _ = ack_tx_dec.send((frame_id, true));
                                }
                            }
                        }

                        DecodeJob::TileFrame {
                            frame_id,
                            screen_width,
                            screen_height,
                            is_full,
                            tiles,
                            compressed_bytes,
                        } => {
                            let _ = ack_tx_dec.send((frame_id, false));
                            let sw = screen_width as usize;
                            let sh = screen_height as usize;

                            if is_full && tiles.len() == 1 && tiles[0].x == 0 && tiles[0].y == 0 {
                                match decode_jpeg_color_image(&tiles[0].jpeg_data) {
                                    Ok(image) => {
                                        push_full_frame(&queue_dec, image);
                                        let _ = event_tx_dec.send(NetworkEvent::FrameReady {
                                            compressed_bytes,
                                        });
                                        repaint_dec.request_repaint();
                                    }
                                    Err(err) => {
                                        warn!("Full tile JPEG decode error on frame #{frame_id}: {err:#}");
                                        let _ = ack_tx_dec.send((frame_id, true));
                                    }
                                }
                            } else {
                                // Zero-copy partial GPU patches: only decode & upload changed tiles!
                                let mut patches = Vec::with_capacity(tiles.len());
                                let mut decode_ok = true;
                                for tile in &tiles {
                                    match decode_jpeg_color_image(&tile.jpeg_data) {
                                        Ok(img) => {
                                            patches.push(([tile.x as usize, tile.y as usize], img));
                                        }
                                        Err(err) => {
                                            warn!("Tile JPEG decode error on frame #{frame_id}: {err:#}");
                                            decode_ok = false;
                                        }
                                    }
                                }
                                if !patches.is_empty() {
                                    push_partial_frame(&queue_dec, [sw, sh], patches);
                                    let _ = event_tx_dec.send(NetworkEvent::FrameReady {
                                        compressed_bytes,
                                    });
                                    repaint_dec.request_repaint();
                                }
                                if !decode_ok {
                                    let _ = ack_tx_dec.send((frame_id, true));
                                }
                            }
                        }

                        DecodeJob::Jpeg { frame_id, data } => {
                            let compressed_bytes = data.len();
                            let _ = ack_tx_dec.send((frame_id, false));
                            match decode_jpeg_color_image(&data) {
                                Ok(image) => {
                                    push_full_frame(&queue_dec, image);
                                    let _ = event_tx_dec.send(NetworkEvent::FrameReady {
                                        compressed_bytes,
                                    });
                                    repaint_dec.request_repaint();
                                }
                                Err(err) => {
                                    warn!("JPEG decode error on frame #{frame_id}: {err:#}");
                                    let _ = event_tx_dec.send(NetworkEvent::Notice(format!(
                                        "Decode error frame #{frame_id}: {err:#}"
                                    )));
                                    repaint_dec.request_repaint();
                                }
                            }
                        }
                    }
                }
            })
            .context("Failed to spawn video decoder thread")?;
    }

    // Step 4: Main non-blocking WebSocket I/O loop
    let mut ping_interval = tokio::time::interval(Duration::from_secs(2));
    let mut last_btn_press: Option<(MouseButton, Instant)> = None;
    let mut last_btn_release: Option<(MouseButton, Instant)> = None;
    let (upload_wire_tx, mut upload_wire_rx) = mpsc::channel::<Vec<u8>>(8);
    let mut upload_meta: HashMap<u64, (String, u64)> = HashMap::new(); // transfer_id -> (file_name, total)
    let mut active_downloads: HashMap<u64, ActiveDownload> = HashMap::new();

    let loop_res: Result<()> = loop {
        tokio::select! {
            biased;

            cmd = cmd_rx.recv() => {
                match cmd {
                    Some(NetworkCommand::Input(ev)) => {
                        // Ensure synthetic touch taps (press + release queued back-to-back) have
                        // realistic dwell (~22ms) and inter-click gap (~35ms) so Ubuntu Wayland,
                        // Windows, and macOS reliably recognize clicks and double-clicks.
                        if let InputEvent::MouseButton { button, pressed } = &ev {
                            if *pressed {
                                if let Some((prev_btn, released_at)) = last_btn_release {
                                    if prev_btn == *button {
                                        let gap = released_at.elapsed();
                                        let min_gap = Duration::from_millis(35);
                                        if gap < min_gap {
                                            tokio::time::sleep(min_gap - gap).await;
                                        }
                                    }
                                }
                                last_btn_press = Some((*button, Instant::now()));
                            } else if let Some((prev_btn, pressed_at)) = last_btn_press {
                                if prev_btn == *button {
                                    let elapsed = pressed_at.elapsed();
                                    let min_dwell = Duration::from_millis(22);
                                    if elapsed < min_dwell {
                                        tokio::time::sleep(min_dwell - elapsed).await;
                                    }
                                    last_btn_press = None;
                                }
                                last_btn_release = Some((*button, Instant::now()));
                            }
                        }
                        let msg = ClientMessage::Input(ev);
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::DoubleClick) => {
                        let press = ClientMessage::Input(InputEvent::MouseButton {
                            button: MouseButton::Left,
                            pressed: true,
                        }).to_bytes()?;
                        let release = ClientMessage::Input(InputEvent::MouseButton {
                            button: MouseButton::Left,
                            pressed: false,
                        }).to_bytes()?;
                        if let Err(e) = ws_tx.send(Message::Binary(press.clone())).await {
                            break Err(e.into());
                        }
                        tokio::time::sleep(Duration::from_millis(18)).await;
                        if let Err(e) = ws_tx.send(Message::Binary(release.clone())).await {
                            break Err(e.into());
                        }
                        tokio::time::sleep(Duration::from_millis(55)).await;
                        if let Err(e) = ws_tx.send(Message::Binary(press)).await {
                            break Err(e.into());
                        }
                        tokio::time::sleep(Duration::from_millis(18)).await;
                        if let Err(e) = ws_tx.send(Message::Binary(release)).await {
                            break Err(e.into());
                        }
                        last_btn_press = None;
                    }
                    Some(NetworkCommand::UpdateSettings(s)) => {
                        let msg = ClientMessage::UpdateSettings(s.clamped());
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::SetViewport { width, height }) => {
                        let msg = ClientMessage::SetClientViewport { width, height };
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::LockSession) => {
                        let msg = ClientMessage::LockSession;
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::UnlockSession(os_password)) => {
                        let msg = ClientMessage::UnlockSession { os_password };
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::ClipboardSet(text)) => {
                        let msg = ClientMessage::ClipboardSet { text };
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::ClipboardGet) => {
                        let msg = ClientMessage::ClipboardGet;
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::FileList(path)) => {
                        let msg = ClientMessage::FileList { path };
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::UploadFile {
                        transfer_id,
                        local_path,
                        remote_dir,
                    }) => {
                        let file_name = local_path
                            .file_name()
                            .map(|s| s.to_string_lossy().to_string())
                            .unwrap_or_else(|| "upload.bin".to_string());
                        let total = std::fs::metadata(&local_path).map(|m| m.len()).unwrap_or(0);
                        upload_meta.insert(transfer_id, (file_name.clone(), total));
                        let wire_tx = upload_wire_tx.clone();
                        let ev_tx = event_tx.clone();
                        let rp = repaint_ctx.clone();
                        tokio::spawn(async move {
                            run_file_upload_task(
                                transfer_id,
                                local_path,
                                file_name,
                                remote_dir,
                                wire_tx,
                                ev_tx,
                                rp,
                                lang,
                            )
                            .await;
                        });
                    }
                    Some(NetworkCommand::DownloadFile {
                        transfer_id,
                        remote_path,
                        local_dest_dir,
                    }) => {
                        active_downloads.insert(
                            transfer_id,
                            ActiveDownload {
                                dest_dir: local_dest_dir,
                                file: None,
                                saved_path: None,
                                expected_total: 0,
                                received: 0,
                            },
                        );
                        let msg = ClientMessage::FileDownloadRequest {
                            transfer_id,
                            remote_path,
                        };
                        if let Err(e) = ws_tx.send(Message::Binary(msg.to_bytes()?)).await {
                            break Err(e.into());
                        }
                    }
                    Some(NetworkCommand::Disconnect) | None => {
                        let _ = ws_tx.send(Message::Binary(
                            ClientMessage::Input(InputEvent::ReleaseAllKeys).to_bytes()?
                        )).await;
                        let _ = ws_tx.close().await;
                        let _ = event_tx.send(NetworkEvent::Disconnected {
                            reason: lang
                                .tr(
                                    "Terputus oleh pengguna.",
                                    "Disconnected by user.",
                                    "用户已断开连接。",
                                )
                                .into(),
                            auth_rejected: false,
                            user_requested: true,
                        });
                        repaint_ctx.request_repaint();
                        break Ok(());
                    }
                }
            }

            Some(upload_bytes) = upload_wire_rx.recv() => {
                if let Err(e) = ws_tx.send(Message::Binary(upload_bytes)).await {
                    break Err(e.into());
                }
            }

            Some((acked_id, mut need_keyframe)) = ack_rx.recv() => {
                let mut highest = acked_id;
                while let Ok((next_id, kf)) = ack_rx.try_recv() {
                    if next_id > highest {
                        highest = next_id;
                    }
                    need_keyframe |= kf;
                }
                let ack = ClientMessage::FrameAck { frame_id: highest };
                if let Err(e) = ws_tx.send(Message::Binary(ack.to_bytes()?)).await {
                    break Err(e.into());
                }
                if need_keyframe {
                    let req = ClientMessage::RequestKeyFrame;
                    if let Err(e) = ws_tx.send(Message::Binary(req.to_bytes()?)).await {
                        break Err(e.into());
                    }
                }
            }

            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Binary(bytes))) => {
                        let wire_len = bytes.len();
                        match ServerMessage::from_bytes(&bytes) {
                            Ok(ServerMessage::VideoFrame { frame_id, encoding, data, .. }) => {
                                let job = match encoding {
                                    FrameEncoding::H264 { .. } => DecodeJob::H264 { frame_id, data },
                                    FrameEncoding::Jpeg => DecodeJob::Jpeg { frame_id, data },
                                };
                                let _ = dec_tx.send(job);
                            }
                            Ok(ServerMessage::TileFrame {
                                frame_id,
                                screen_width,
                                screen_height,
                                is_full,
                                tiles,
                            }) => {
                                let _ = dec_tx.send(DecodeJob::TileFrame {
                                    frame_id,
                                    screen_width,
                                    screen_height,
                                    is_full,
                                    tiles,
                                    compressed_bytes: wire_len,
                                });
                            }
                            Ok(ServerMessage::Pong { timestamp_ms }) => {
                                let now = now_ms();
                                let rtt = now.saturating_sub(timestamp_ms);
                                let _ = event_tx.send(NetworkEvent::RttMs(rtt));
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::ServerNotice { message }) => {
                                let _ = event_tx.send(NetworkEvent::Notice(message));
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::SessionState { locked, message }) => {
                                let _ = event_tx.send(NetworkEvent::SessionState { locked, message });
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::UnlockResult { ok, message }) => {
                                let _ = event_tx.send(NetworkEvent::UnlockResult { ok, message });
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::ClipboardText { text }) => {
                                let _ = event_tx.send(NetworkEvent::ClipboardReceived(text));
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::FileListResult {
                                path,
                                parent_path,
                                entries,
                                error,
                            }) => {
                                let _ = event_tx.send(NetworkEvent::FileList {
                                    path,
                                    parent_path,
                                    entries,
                                    error,
                                });
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::FileUploadAck {
                                transfer_id,
                                received_bytes,
                                done,
                                saved_path,
                                error,
                            }) => {
                                let (file_name, total) = if done {
                                    upload_meta
                                        .remove(&transfer_id)
                                        .unwrap_or_else(|| ("file".into(), received_bytes))
                                } else {
                                    upload_meta
                                        .get(&transfer_id)
                                        .cloned()
                                        .unwrap_or_else(|| ("file".into(), received_bytes))
                                };
                                let _ = event_tx.send(NetworkEvent::TransferProgress {
                                    transfer_id,
                                    is_upload: true,
                                    file_name,
                                    transferred: received_bytes,
                                    total,
                                    done,
                                    saved_path,
                                    error,
                                });
                                repaint_ctx.request_repaint();
                            }
                            Ok(ServerMessage::FileDownloadChunk {
                                transfer_id,
                                file_name,
                                total_size,
                                data,
                                eof,
                                error,
                                ..
                            }) => {
                                handle_download_chunk(
                                    &mut active_downloads,
                                    transfer_id,
                                    file_name,
                                    total_size,
                                    &data,
                                    eof,
                                    error,
                                    &event_tx,
                                    lang,
                                );
                                repaint_ctx.request_repaint();
                            }
                            Ok(_) => {}
                            Err(err) => {
                                warn!("Failed to parse server message: {err}");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(p))) => {
                        if let Err(e) = ws_tx.send(Message::Pong(p)).await {
                            break Err(e.into());
                        }
                    }
                    Some(Ok(Message::Close(frame))) => {
                        let reason = frame
                            .map(|f| f.reason.to_string())
                            .filter(|s| !s.is_empty())
                            .unwrap_or_else(|| {
                                lang.tr(
                                    "Koneksi ditutup oleh server.",
                                    "Connection closed by server.",
                                    "服务器已关闭连接。",
                                )
                                .to_string()
                            });
                        let expired_or_idle = reason.contains("Session expired")
                            || reason.contains("inactivity timeout");
                        let _ = event_tx.send(NetworkEvent::Disconnected {
                            reason,
                            auth_rejected: expired_or_idle,
                            user_requested: false,
                        });
                        repaint_ctx.request_repaint();
                        break Ok(());
                    }
                    Some(Ok(_)) => {}
                    Some(Err(err)) => {
                        break Err(err).context(lang.tr(
                            "Koneksi WebSocket terputus",
                            "WebSocket connection lost",
                            "WebSocket 连接已断开",
                        ));
                    }
                    None => {
                        let _ = event_tx.send(NetworkEvent::Disconnected {
                            reason: lang
                                .tr(
                                    "Koneksi ke server terputus.",
                                    "Connection to server lost.",
                                    "与服务器的连接已断开。",
                                )
                                .into(),
                            auth_rejected: false,
                            user_requested: false,
                        });
                        repaint_ctx.request_repaint();
                        break Ok(());
                    }
                }
            }

            _ = ping_interval.tick() => {
                let ping = ClientMessage::Ping { timestamp_ms: now_ms() };
                if let Err(e) = ws_tx.send(Message::Binary(ping.to_bytes()?)).await {
                    break Err(e.into());
                }
            }
        }
    };

    drop(dec_tx);
    loop_res
}

async fn read_server_msg<S>(ws_rx: &mut S, lang: Language) -> Result<ServerMessage>
where
    S: StreamExt<Item = std::result::Result<Message, tokio_tungstenite::tungstenite::Error>>
        + Unpin,
{
    while let Some(item) = ws_rx.next().await {
        match item? {
            Message::Binary(bytes) => {
                return Ok(ServerMessage::from_bytes(&bytes)?);
            }
            Message::Close(_) => bail!(
                "{}",
                lang.tr(
                    "Server menutup koneksi sebelum handshake selesai",
                    "Server closed connection before handshake completed",
                    "握手完成前服务器关闭了连接",
                )
            ),
            _ => {}
        }
    }
    bail!(
        "{}",
        lang.tr(
            "Koneksi tertutup tak terduga",
            "Connection closed unexpectedly",
            "连接意外关闭",
        )
    )
}

fn decode_jpeg_rgba_raw(jpeg_bytes: &[u8]) -> Result<(usize, usize, Vec<u8>)> {
    let options = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGBA);
    let mut decoder = JpegDecoder::new_with_options(jpeg_bytes, options);
    match decoder.decode() {
        Ok(rgba) => {
            let info = decoder
                .info()
                .context("Missing JPEG image info after decode")?;
            Ok((info.width as usize, info.height as usize, rgba))
        }
        Err(_) => {
            let rgb_opts = DecoderOptions::default().jpeg_set_out_colorspace(ColorSpace::RGB);
            let mut rgb_dec = JpegDecoder::new_with_options(jpeg_bytes, rgb_opts);
            let rgb = rgb_dec
                .decode()
                .map_err(|e| anyhow::anyhow!("zune-jpeg decode error: {e:?}"))?;
            let info = rgb_dec
                .info()
                .context("Missing JPEG image info after RGB decode")?;
            let mut rgba = Vec::with_capacity((rgb.len() / 3) * 4);
            for px in rgb.chunks_exact(3) {
                rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
            }
            Ok((info.width as usize, info.height as usize, rgba))
        }
    }
}

fn decode_jpeg_color_image(jpeg_bytes: &[u8]) -> Result<egui::ColorImage> {
    let (w, h, rgba) = decode_jpeg_rgba_raw(jpeg_bytes)?;
    Ok(egui::ColorImage::from_rgba_unmultiplied([w, h], &rgba))
}

fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0)
}

const MAX_DOWNLOAD_BYTES: u64 = 512 * 1024 * 1024; // 512 MiB safety cap

struct ActiveDownload {
    dest_dir: PathBuf,
    file: Option<File>,
    saved_path: Option<PathBuf>,
    expected_total: u64,
    received: u64,
}

fn sanitize_local_filename(raw: &str) -> String {
    let base = Path::new(raw)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("")
        .trim();
    let clean: String = base
        .chars()
        .filter(|c| !c.is_control() && *c != '/' && *c != '\\' && *c != ':' && *c != '*' && *c != '?' && *c != '"' && *c != '<' && *c != '>' && *c != '|')
        .collect();
    let clean = clean.trim_matches(|c| c == '.' || c == ' ');
    if clean.is_empty() || clean == "." || clean == ".." {
        return "download.bin".to_string();
    }
    let stem_upper = Path::new(clean)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or(clean)
        .to_ascii_uppercase();
    let is_win_reserved = matches!(
        stem_upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL"
            | "COM1" | "COM2" | "COM3" | "COM4" | "COM5" | "COM6" | "COM7" | "COM8" | "COM9"
            | "LPT1" | "LPT2" | "LPT3" | "LPT4" | "LPT5" | "LPT6" | "LPT7" | "LPT8" | "LPT9"
    );
    if is_win_reserved {
        format!("_{clean}")
    } else {
        clean.to_string()
    }
}

fn unique_local_path(dir: &Path, file_name: &str) -> PathBuf {
    let base = sanitize_local_filename(file_name);
    let candidate = dir.join(&base);
    if !candidate.exists() {
        return candidate;
    }
    let p = Path::new(&base);
    let stem = p.file_stem().and_then(|s| s.to_str()).unwrap_or(&base);
    let ext = p.extension().and_then(|s| s.to_str());
    for i in 1..=999 {
        let name = match ext {
            Some(e) if !e.is_empty() => format!("{stem} ({i}).{e}"),
            _ => format!("{stem} ({i})"),
        };
        let next = dir.join(name);
        if !next.exists() {
            return next;
        }
    }
    dir.join(format!("{base}.new"))
}

#[allow(clippy::too_many_arguments)]
fn handle_download_chunk(
    active: &mut HashMap<u64, ActiveDownload>,
    transfer_id: u64,
    file_name: String,
    total_size: u64,
    data: &[u8],
    eof: bool,
    error: Option<String>,
    event_tx: &mpsc::UnboundedSender<NetworkEvent>,
    lang: Language,
) {
    if let Some(err) = error {
        if let Some(removed) = active.remove(&transfer_id) {
            drop(removed.file);
            if let Some(p) = removed.saved_path {
                let _ = std::fs::remove_file(p);
            }
        }
        let _ = event_tx.send(NetworkEvent::TransferProgress {
            transfer_id,
            is_upload: false,
            file_name,
            transferred: 0,
            total: total_size,
            done: true,
            saved_path: None,
            error: Some(err),
        });
        return;
    }

    if total_size > MAX_DOWNLOAD_BYTES {
        if let Some(removed) = active.remove(&transfer_id) {
            drop(removed.file);
            if let Some(p) = removed.saved_path {
                let _ = std::fs::remove_file(p);
            }
        }
        let _ = event_tx.send(NetworkEvent::TransferProgress {
            transfer_id,
            is_upload: false,
            file_name,
            transferred: 0,
            total: total_size,
            done: true,
            saved_path: None,
            error: Some(
                lang.tr(
                    "Ukuran file unduhan melebihi batas aman 512 MiB.",
                    "Download file exceeds the 512 MiB safety limit.",
                    "下载文件超过 512 MiB 安全限制。",
                )
                .into(),
            ),
        });
        return;
    }

    let Some(dl) = active.get_mut(&transfer_id) else {
        return;
    };
    if dl.expected_total == 0 && total_size > 0 {
        dl.expected_total = total_size;
    }

    let next_received = dl.received.saturating_add(data.len() as u64);
    if next_received > MAX_DOWNLOAD_BYTES
        || (dl.expected_total > 0 && next_received > dl.expected_total)
    {
        if let Some(removed) = active.remove(&transfer_id) {
            drop(removed.file);
            if let Some(p) = removed.saved_path {
                let _ = std::fs::remove_file(p);
            }
        }
        let _ = event_tx.send(NetworkEvent::TransferProgress {
            transfer_id,
            is_upload: false,
            file_name,
            transferred: 0,
            total: total_size,
            done: true,
            saved_path: None,
            error: Some(
                lang.tr(
                    "Server mengirim data melebihi ukuran file yang dijanjikan.",
                    "Server sent more bytes than the declared file size.",
                    "服务器发送的数据超过了声明的文件大小。",
                )
                .into(),
            ),
        });
        return;
    }

    if dl.file.is_none() {
        let _ = std::fs::create_dir_all(&dl.dest_dir);
        let dest = unique_local_path(&dl.dest_dir, &file_name);
        match File::create(&dest) {
            Ok(f) => {
                dl.file = Some(f);
                dl.saved_path = Some(dest);
            }
            Err(err) => {
                active.remove(&transfer_id);
                let _ = event_tx.send(NetworkEvent::TransferProgress {
                    transfer_id,
                    is_upload: false,
                    file_name,
                    transferred: 0,
                    total: total_size,
                    done: true,
                    saved_path: None,
                    error: Some(format!(
                        "{}: {err}",
                        lang.tr(
                            "Gagal menyimpan file lokal",
                            "Failed to save local file",
                            "保存本地文件失败",
                        )
                    )),
                });
                return;
            }
        }
    }

    if !data.is_empty() {
        if let Some(f) = dl.file.as_mut() {
            if let Err(err) = f.write_all(data) {
                active.remove(&transfer_id);
                let _ = event_tx.send(NetworkEvent::TransferProgress {
                    transfer_id,
                    is_upload: false,
                    file_name,
                    transferred: 0,
                    total: total_size,
                    done: true,
                    saved_path: None,
                    error: Some(format!(
                        "{}: {err}",
                        lang.tr(
                            "Gagal menulis file lokal",
                            "Failed to write local file",
                            "写入本地文件失败",
                        )
                    )),
                });
                return;
            }
            dl.received += data.len() as u64;
        }
    }

    let transferred = dl.received;
    if eof {
        if let Some(f) = dl.file.as_mut() {
            let _ = f.flush();
        }
        let saved = dl
            .saved_path
            .as_ref()
            .map(|p| p.to_string_lossy().to_string());
        active.remove(&transfer_id);
        let _ = event_tx.send(NetworkEvent::TransferProgress {
            transfer_id,
            is_upload: false,
            file_name,
            transferred,
            total: total_size,
            done: true,
            saved_path: saved,
            error: None,
        });
    } else {
        let _ = event_tx.send(NetworkEvent::TransferProgress {
            transfer_id,
            is_upload: false,
            file_name,
            transferred,
            total: total_size,
            done: false,
            saved_path: None,
            error: None,
        });
    }
}

async fn run_file_upload_task(
    transfer_id: u64,
    local_path: PathBuf,
    file_name: String,
    remote_dir: String,
    wire_tx: mpsc::Sender<Vec<u8>>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
    repaint_ctx: egui::Context,
    lang: Language,
) {
    const CHUNK_SIZE: usize = 256 * 1024;
    let meta = match tokio::fs::metadata(&local_path).await {
        Ok(m) if m.is_file() => m,
        Ok(_) => {
            let _ = event_tx.send(NetworkEvent::TransferProgress {
                transfer_id,
                is_upload: true,
                file_name,
                transferred: 0,
                total: 0,
                done: true,
                saved_path: None,
                error: Some(
                    lang.tr(
                        "Path yang dipilih adalah folder, bukan file.",
                        "Selected path is a folder, not a file.",
                        "所选路径是文件夹，不是文件。",
                    )
                    .into(),
                ),
            });
            repaint_ctx.request_repaint();
            return;
        }
        Err(err) => {
            let _ = event_tx.send(NetworkEvent::TransferProgress {
                transfer_id,
                is_upload: true,
                file_name,
                transferred: 0,
                total: 0,
                done: true,
                saved_path: None,
                error: Some(format!(
                    "{}: {err}",
                    lang.tr(
                        "Gagal membaca file lokal",
                        "Failed to read local file",
                        "读取本地文件失败",
                    )
                )),
            });
            repaint_ctx.request_repaint();
            return;
        }
    };

    let total_size = meta.len();
    let mut file = match tokio::fs::File::open(&local_path).await {
        Ok(f) => f,
        Err(err) => {
            let _ = event_tx.send(NetworkEvent::TransferProgress {
                transfer_id,
                is_upload: true,
                file_name,
                transferred: 0,
                total: total_size,
                done: true,
                saved_path: None,
                error: Some(format!(
                    "{}: {err}",
                    lang.tr(
                        "Gagal membuka file lokal",
                        "Failed to open local file",
                        "打开本地文件失败",
                    )
                )),
            });
            repaint_ctx.request_repaint();
            return;
        }
    };

    let start_msg = ClientMessage::FileUploadStart {
        transfer_id,
        dir_path: remote_dir,
        file_name: file_name.clone(),
        total_size,
    };
    let Ok(start_bytes) = start_msg.to_bytes() else {
        return;
    };
    if wire_tx.send(start_bytes).await.is_err() {
        return;
    }

    if total_size == 0 {
        return;
    }

    let mut buf = vec![0u8; CHUNK_SIZE];
    let mut offset: u64 = 0;

    loop {
        match file.read(&mut buf).await {
            Ok(0) => break,
            Ok(n) => {
                let next_offset = offset + n as u64;
                let eof = next_offset >= total_size;
                let chunk_msg = ClientMessage::FileUploadChunk {
                    transfer_id,
                    offset,
                    data: buf[..n].to_vec(),
                    eof,
                };
                let Ok(bytes) = chunk_msg.to_bytes() else {
                    break;
                };
                if wire_tx.send(bytes).await.is_err() {
                    break;
                }
                offset = next_offset;
                if eof {
                    break;
                }
            }
            Err(err) => {
                let _ = event_tx.send(NetworkEvent::TransferProgress {
                    transfer_id,
                    is_upload: true,
                    file_name,
                    transferred: offset,
                    total: total_size,
                    done: true,
                    saved_path: None,
                    error: Some(format!(
                        "{}: {err}",
                        lang.tr(
                            "Gagal membaca file saat upload",
                            "Failed to read file during upload",
                            "上传时读取文件失败",
                        )
                    )),
                });
                repaint_ctx.request_repaint();
                break;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_various_user_urls() {
        assert_eq!(
            normalize_ws_url("https://demo-app.trycloudflare.com").unwrap(),
            "wss://demo-app.trycloudflare.com/ws"
        );
        assert_eq!(
            normalize_ws_url("remote.example.com").unwrap(),
            "wss://remote.example.com/ws"
        );
        assert_eq!(
            normalize_ws_url("127.0.0.1:8443").unwrap(),
            "ws://127.0.0.1:8443/ws"
        );
        assert_eq!(
            normalize_ws_url("wss://remote.example.com/ws").unwrap(),
            "wss://remote.example.com/ws"
        );
        // Tailscale CGNAT IPs & MagicDNS
        assert_eq!(
            normalize_ws_url("100.88.12.34").unwrap(),
            "ws://100.88.12.34:8443/ws"
        );
        assert_eq!(
            normalize_ws_url("100.88.12.34:9000").unwrap(),
            "ws://100.88.12.34:9000/ws"
        );
        assert_eq!(
            normalize_ws_url("ubuntu-dev.tail1234.ts.net:8443").unwrap(),
            "ws://ubuntu-dev.tail1234.ts.net:8443/ws"
        );
        assert_eq!(
            normalize_ws_url("ubuntu-dev.tail1234.ts.net").unwrap(),
            "wss://ubuntu-dev.tail1234.ts.net/ws"
        );
        assert!(normalize_ws_url("ftp://remote.example.com").is_err());
        assert!(normalize_ws_url("file:///etc/passwd").is_err());
    }

    #[test]
    fn sanitizes_local_download_filenames() {
        assert_eq!(sanitize_local_filename("../../etc/passwd"), "passwd");
        assert_eq!(sanitize_local_filename("CON.txt"), "_CON.txt");
        assert_eq!(sanitize_local_filename(".."), "download.bin");
        assert_eq!(sanitize_local_filename("report\x00.pdf"), "report.pdf");
    }
}
