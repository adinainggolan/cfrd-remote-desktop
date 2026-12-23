use std::collections::HashMap;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result};
use cfrd_protocol::{
    generate_nonce, verify_auth_response, ClientMessage, InputEvent, ServerMessage, StreamSettings,
    MAX_MESSAGE_BYTES, PROTOCOL_VERSION,
};
use futures_util::{SinkExt, StreamExt};
use tokio::io::AsyncWriteExt;
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, watch, Semaphore};
use tokio::time::Instant;
use tokio_tungstenite::tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tokio_tungstenite::tungstenite::http::StatusCode;
use tokio_tungstenite::tungstenite::protocol::WebSocketConfig;
use tokio_tungstenite::tungstenite::Message;
use tracing::{debug, info, warn};

use crate::backend::DisplayHandle;
use crate::encoder::{RawI420Frame, SessionEncoder};
use crate::files::FilePolicy;

const MAX_IN_FLIGHT_FRAMES: u64 = 5;
const MAX_CONCURRENT_CONNECTIONS: usize = 32;
const AUTH_MAX_FAILURES: u32 = 5;
const AUTH_WINDOW: Duration = Duration::from_secs(60);
const AUTH_BLOCK_DURATION: Duration = Duration::from_secs(60);
const MAX_UNLOCK_FAILURES_PER_SESSION: u32 = 5;

#[derive(Default)]
struct AuthRateLimiter {
    entries: Mutex<HashMap<IpAddr, (u32, Instant, Option<Instant>)>>,
}

impl AuthRateLimiter {
    fn is_blocked(&self, ip: IpAddr) -> bool {
        let Ok(mut map) = self.entries.lock() else {
            return false;
        };
        if let Some((_, _, Some(until))) = map.get(&ip) {
            if Instant::now() < *until {
                return true;
            }
            map.remove(&ip);
        }
        false
    }

    fn record_failure(&self, ip: IpAddr) {
        let Ok(mut map) = self.entries.lock() else {
            return;
        };
        let now = Instant::now();
        if map.len() > 1024 {
            map.retain(|_, (_, first, blocked)| {
                blocked.map(|u| now < u).unwrap_or_else(|| now.duration_since(*first) < AUTH_WINDOW)
            });
        }
        let entry = map.entry(ip).or_insert((0, now, None));
        if now.duration_since(entry.1) > AUTH_WINDOW {
            *entry = (1, now, None);
        } else {
            entry.0 = entry.0.saturating_add(1);
            if entry.0 >= AUTH_MAX_FAILURES {
                entry.2 = Some(now + AUTH_BLOCK_DURATION);
            }
        }
    }

    fn record_success(&self, ip: IpAddr) {
        if let Ok(mut map) = self.entries.lock() {
            map.remove(&ip);
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct SessionPolicy {
    pub max_sessions: usize,
    pub session_timeout: Option<Duration>,
    pub idle_timeout: Option<Duration>,
}

impl Default for SessionPolicy {
    fn default() -> Self {
        Self {
            max_sessions: MAX_CONCURRENT_CONNECTIONS,
            session_timeout: None,
            idle_timeout: None,
        }
    }
}

pub struct SharedServerState {
    pub password: String,
    pub hostname: String,
    pub backend_name: String,
    pub initial_size: (u32, u32),
    pub default_settings: StreamSettings,
    pub frames_rx: watch::Receiver<Option<Arc<RawI420Frame>>>,
    pub input_tx: mpsc::UnboundedSender<InputEvent>,
    pub locked_rx: watch::Receiver<bool>,
    pub file_policy: FilePolicy,
    pub session_policy: SessionPolicy,
    auth_limiter: AuthRateLimiter,
}

pub async fn run_ws_server(
    listener: TcpListener,
    password: String,
    display: DisplayHandle,
    default_settings: StreamSettings,
    locked_rx: watch::Receiver<bool>,
) -> Result<()> {
    run_ws_server_with_policies(
        listener,
        password,
        display,
        default_settings,
        locked_rx,
        FilePolicy::default(),
        SessionPolicy::default(),
    )
    .await
}

pub async fn run_ws_server_with_file_policy(
    listener: TcpListener,
    password: String,
    display: DisplayHandle,
    default_settings: StreamSettings,
    locked_rx: watch::Receiver<bool>,
    file_policy: FilePolicy,
) -> Result<()> {
    run_ws_server_with_policies(
        listener,
        password,
        display,
        default_settings,
        locked_rx,
        file_policy,
        SessionPolicy::default(),
    )
    .await
}

pub async fn run_ws_server_with_policies(
    listener: TcpListener,
    password: String,
    display: DisplayHandle,
    default_settings: StreamSettings,
    locked_rx: watch::Receiver<bool>,
    file_policy: FilePolicy,
    session_policy: SessionPolicy,
) -> Result<()> {
    let host = std::env::var("CFRD_HOSTNAME")
        .ok()
        .filter(|s| !s.trim().is_empty())
        .or_else(|| {
            hostname::get()
                .ok()
                .and_then(|s| s.into_string().ok())
                .filter(|s| !s.trim().is_empty() && s != "localhost")
        })
        .unwrap_or_else(|| {
            if cfg!(target_os = "android") {
                "android-device".to_string()
            } else if cfg!(target_os = "windows") {
                "windows-host".to_string()
            } else if cfg!(target_os = "macos") {
                "macos-host".to_string()
            } else {
                "linux-host".to_string()
            }
        });

    let max_sessions = session_policy.max_sessions.clamp(1, 64);
    let state = Arc::new(SharedServerState {
        password,
        hostname: host,
        backend_name: display.backend_name,
        initial_size: display.initial_size,
        default_settings: default_settings.clamped(),
        frames_rx: display.frames_rx,
        input_tx: display.input_tx,
        locked_rx,
        file_policy,
        session_policy: SessionPolicy {
            max_sessions,
            ..session_policy
        },
        auth_limiter: AuthRateLimiter::default(),
    });
    let conn_sem = Arc::new(Semaphore::new(max_sessions));

    loop {
        let (stream, peer) = listener.accept().await.context("TCP accept failed")?;
        if state.auth_limiter.is_blocked(peer.ip()) {
            warn!("Blocked rate-limited connection from {peer}");
            drop(stream);
            continue;
        }
        let Ok(permit) = conn_sem.clone().try_acquire_owned() else {
            warn!("Connection limit reached; dropping connection from {peer}");
            drop(stream);
            continue;
        };
        let state = state.clone();
        tokio::spawn(async move {
            let _permit = permit;
            if let Err(err) = handle_tcp_connection(stream, peer, state).await {
                debug!("Connection {peer} closed: {err:#}");
            }
        });
    }
}

async fn handle_tcp_connection(
    mut stream: TcpStream,
    peer: SocketAddr,
    state: Arc<SharedServerState>,
) -> Result<()> {
    let _ = stream.set_nodelay(true);

    let mut peek_buf = [0u8; 512];
    let n = tokio::time::timeout(Duration::from_secs(5), stream.peek(&mut peek_buf))
        .await
        .context("Timed out waiting for HTTP request")??;
    let preview = String::from_utf8_lossy(&peek_buf[..n]);

    if preview.starts_with("GET /health") {
        let resp = "HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK";
        stream.write_all(resp.as_bytes()).await?;
        let _ = stream.shutdown().await;
        return Ok(());
    }

    let is_ws_upgrade = preview
        .to_ascii_lowercase()
        .contains("upgrade: websocket");
    if !is_ws_upgrade && preview.starts_with("GET ") {
        let body = "CFRD Remote Desktop Server is running. Connect using the cfrd-client Windows app over WebSocket (/ws).\n";
        let resp = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
            body.len(),
            body
        );
        stream.write_all(resp.as_bytes()).await?;
        let _ = stream.shutdown().await;
        return Ok(());
    }

    let mut ws_cfg = WebSocketConfig::default();
    ws_cfg.max_message_size = Some(MAX_MESSAGE_BYTES);
    ws_cfg.max_frame_size = Some(MAX_MESSAGE_BYTES);

    let ws_stream = tokio_tungstenite::accept_hdr_async_with_config(
        stream,
        |req: &Request, resp: Response| -> std::result::Result<Response, ErrorResponse> {
            // Reject browser-originated cross-origin WebSocket upgrades (CSWSH defense)
            if req.headers().contains_key("origin") {
                let mut err_resp = ErrorResponse::new(Some("Browser Origin not allowed".into()));
                *err_resp.status_mut() = StatusCode::FORBIDDEN;
                return Err(err_resp);
            }
            Ok(resp)
        },
        Some(ws_cfg),
    )
    .await
    .context("WebSocket handshake failed")?;

    handle_ws_session(ws_stream, peer, state).await
}

enum EncodeJob {
    UpdateSettings(StreamSettings),
    SetViewport(u32, u32),
    Encode {
        raw: Arc<RawI420Frame>,
        wire_frame_id: u64,
        force_keyframe: bool,
    },
}

struct EncodedOutput {
    wire_frame_id: u64,
    payload: Option<Vec<u8>>,
}

async fn handle_ws_session(
    ws_stream: tokio_tungstenite::WebSocketStream<TcpStream>,
    peer: SocketAddr,
    state: Arc<SharedServerState>,
) -> Result<()> {
    let (mut ws_tx, mut ws_rx) = ws_stream.split();

    // Step 1: Send AuthChallenge (do not leak hostname/backend before authentication)
    let nonce = generate_nonce();
    let challenge = ServerMessage::AuthChallenge {
        protocol_version: PROTOCOL_VERSION,
        nonce,
    };
    ws_tx
        .send(Message::Binary(challenge.to_bytes()?))
        .await
        .context("Failed to send auth challenge")?;

    // Step 2: Receive AuthResponse (10s timeout)
    let auth_msg = tokio::time::timeout(Duration::from_secs(10), async {
        while let Some(item) = ws_rx.next().await {
            match item {
                Ok(Message::Binary(bytes)) => {
                    return Ok(ClientMessage::from_bytes(&bytes)?);
                }
                Ok(Message::Ping(p)) => {
                    let _ = ws_tx.send(Message::Pong(p)).await;
                }
                Ok(Message::Close(_)) => anyhow::bail!("Client closed before auth"),
                Ok(_) => {}
                Err(e) => return Err(e.into()),
            }
        }
        anyhow::bail!("EOF during authentication")
    })
    .await
    .context("Authentication timed out")??;

    let (client_proto, response, client_name) = match auth_msg {
        ClientMessage::AuthResponse {
            protocol_version,
            response,
            client_name,
        } => (protocol_version, response, client_name),
        _ => anyhow::bail!("Expected AuthResponse as first message"),
    };

    if client_proto != PROTOCOL_VERSION {
        let fail = ServerMessage::AuthResult {
            ok: false,
            width: 0,
            height: 0,
            hostname: String::new(),
            display_backend: String::new(),
            message: format!(
                "Protocol version mismatch (server={}, client={})",
                PROTOCOL_VERSION, client_proto
            ),
        };
        let _ = ws_tx.send(Message::Binary(fail.to_bytes()?)).await;
        let _ = ws_tx.close().await;
        anyhow::bail!("Protocol mismatch from {peer}");
    }

    if !verify_auth_response(&state.password, &nonce, &response) {
        state.auth_limiter.record_failure(peer.ip());
        warn!("Rejected client '{client_name}' ({peer}): invalid password");
        tokio::time::sleep(Duration::from_secs(1)).await;
        let fail = ServerMessage::AuthResult {
            ok: false,
            width: 0,
            height: 0,
            hostname: String::new(),
            display_backend: String::new(),
            message: "Password salah / Authentication failed".to_string(),
        };
        let _ = ws_tx.send(Message::Binary(fail.to_bytes()?)).await;
        let _ = ws_tx.close().await;
        return Ok(());
    }
    state.auth_limiter.record_success(peer.ip());

    let (cur_w, cur_h) = state
        .frames_rx
        .borrow()
        .as_ref()
        .map(|f| (f.width, f.height))
        .unwrap_or(state.initial_size);

    let ok_msg = ServerMessage::AuthResult {
        ok: true,
        width: cur_w,
        height: cur_h,
        hostname: state.hostname.clone(),
        display_backend: state.backend_name.clone(),
        message: format!("Connected to {} ({})", state.hostname, state.backend_name),
    };
    ws_tx.send(Message::Binary(ok_msg.to_bytes()?)).await?;
    info!("Client '{client_name}' ({peer}) authenticated and streaming started");

    // Step 3: Spawn dedicated per-client encoder thread (H.264 / DeltaTiles / MJPEG)
    // so encoding NEVER blocks Tokio WebSocket I/O or input forwarding.
    let mut client_settings = state.default_settings;
    let (enc_job_tx, enc_job_rx) = std::sync::mpsc::channel::<EncodeJob>();
    let (enc_done_tx, mut enc_done_rx) = mpsc::unbounded_channel::<EncodedOutput>();
    {
        let init_settings = client_settings;
        std::thread::Builder::new()
            .name(format!("cfrd-enc-{peer}"))
            .spawn(move || {
                let mut encoder = SessionEncoder::new(init_settings);
                while let Ok(job) = enc_job_rx.recv() {
                    match job {
                        EncodeJob::UpdateSettings(s) => {
                            encoder.update_settings(s);
                        }
                        EncodeJob::SetViewport(w, h) => {
                            encoder.set_client_viewport(w, h);
                        }
                        EncodeJob::Encode {
                            raw,
                            wire_frame_id,
                            force_keyframe,
                        } => {
                            let payload = match encoder.encode(&raw, wire_frame_id, force_keyframe)
                            {
                                Ok(Some(msg)) => msg.to_bytes().ok(),
                                Ok(None) => None,
                                Err(err) => {
                                    warn!("Session encode error: {err:#}");
                                    None
                                }
                            };
                            if enc_done_tx
                                .send(EncodedOutput {
                                    wire_frame_id,
                                    payload,
                                })
                                .is_err()
                            {
                                break;
                            }
                        }
                    }
                }
            })
            .context("Failed to spawn per-session encoder thread")?;
    }

    // Step 4: Bidirectional streaming loop with strict in-flight & FPS pacing
    let mut frames_rx = state.frames_rx.clone();
    let mut locked_rx = state.locked_rx.clone();
    let mut last_source_id: u64 = 0;
    let mut next_seq: u64 = 0;
    let mut sent_seq: u64 = 0;
    let mut acked_seq: u64 = 0;
    let mut last_send_time = Instant::now();
    let mut last_dispatch_time = Instant::now() - Duration::from_secs(1);
    let mut encoding_busy = false;
    let mut force_keyframe = true;

    // Always sync initial lock state immediately after auth so clients connecting to a
    // locked Ubuntu host immediately display the Ubuntu authentication / unlock screen.
    let initial_locked = *locked_rx.borrow_and_update();
    let initial_state = ServerMessage::SessionState {
        locked: initial_locked,
        message: if initial_locked {
            "Layar Ubuntu sedang terkunci. Masukkan password login Ubuntu untuk membuka kunci.".into()
        } else {
            String::new()
        },
    };
    ws_tx.send(Message::Binary(initial_state.to_bytes()?)).await?;

    let mut tick = tokio::time::interval(Duration::from_millis(5));

    // Auxiliary channel for async file downloads & event-driven clipboard sync.
    // IMPORTANT: Never poll `wl-paste` on a timer under GNOME Wayland — `wl-paste` spawns
    // a brief Wayland window each run, which causes Ubuntu's left Dock to twitch/flicker.
    // Instead, read Ubuntu's clipboard ONLY on demand (`ClipboardGet`) or once (~150ms)
    // after the user actually sends `Ctrl+C` / `Ctrl+X` inside the remote session.
    let (aux_tx, mut aux_rx) = mpsc::unbounded_channel::<ServerMessage>();
    let mut upload_mgr = crate::files::UploadManager::default();
    let mut last_known_clipboard: Option<String> = None;
    let mut remote_ctrl_down = false;
    let mut pending_clip_read: Option<Instant> = None;
    let mut unlock_failures: u32 = 0;
    let session_started = Instant::now();
    let mut last_activity = Instant::now();
    let session_timeout = state.session_policy.session_timeout;
    let idle_timeout = state.session_policy.idle_timeout;

    let session_result: Result<()> = loop {
        // Dispatch next encode job immediately if idle, unlocked, FPS interval met, and ACK window open
        if !encoding_busy && !*locked_rx.borrow() {
            let min_interval = Duration::from_millis((1000 / client_settings.max_fps.max(1) as u64).max(15));
            let fps_ok = force_keyframe || last_dispatch_time.elapsed() >= min_interval;
            if fps_ok && (force_keyframe || can_send(sent_seq, acked_seq, last_send_time)) {
                let candidate = frames_rx.borrow().clone();
                if let Some(raw) = candidate {
                    if force_keyframe || raw.frame_id > last_source_id {
                        next_seq += 1;
                        last_source_id = raw.frame_id;
                        last_dispatch_time = Instant::now();
                        let fk = force_keyframe;
                        force_keyframe = false;
                        encoding_busy = true;
                        if enc_job_tx
                            .send(EncodeJob::Encode {
                                raw,
                                wire_frame_id: next_seq,
                                force_keyframe: fk,
                            })
                            .is_err()
                        {
                            break Ok(());
                        }
                    }
                }
            }
        }

        tokio::select! {
            biased;

            lock_ev = locked_rx.changed() => {
                if lock_ev.is_ok() {
                    let is_locked = *locked_rx.borrow_and_update();
                    let msg = if is_locked {
                        let _ = state.input_tx.send(InputEvent::ReleaseAllKeys);
                        "Layar Ubuntu terkunci. Masukkan password login Ubuntu untuk membuka kunci.".to_string()
                    } else {
                        force_keyframe = true;
                        "Layar Ubuntu terbuka kembali; melanjutkan streaming...".to_string()
                    };
                    let st = ServerMessage::SessionState {
                        locked: is_locked,
                        message: msg,
                    };
                    if let Err(e) = ws_tx.send(Message::Binary(st.to_bytes()?)).await {
                        break Err(e.into());
                    }
                }
            }

            incoming = ws_rx.next() => {
                match incoming {
                    Some(Ok(Message::Binary(bytes))) => {
                        match ClientMessage::from_bytes(&bytes) {
                            Ok(ClientMessage::Input(ev)) => {
                                last_activity = Instant::now();
                                match &ev {
                                    InputEvent::Key {
                                        code:
                                            cfrd_protocol::KeyCode::ControlLeft
                                            | cfrd_protocol::KeyCode::ControlRight,
                                        pressed,
                                    } => {
                                        remote_ctrl_down = *pressed;
                                    }
                                    InputEvent::Key {
                                        code:
                                            cfrd_protocol::KeyCode::C | cfrd_protocol::KeyCode::X,
                                        pressed: false,
                                    } if remote_ctrl_down => {
                                        // User just copied/cut in Ubuntu; sync clipboard once 150ms later
                                        pending_clip_read =
                                            Some(Instant::now() + Duration::from_millis(150));
                                    }
                                    InputEvent::ReleaseAllKeys => {
                                        remote_ctrl_down = false;
                                    }
                                    _ => {}
                                }
                                let _ = state.input_tx.send(ev);
                            }
                            Ok(ClientMessage::FrameAck { frame_id }) => {
                                if frame_id > acked_seq {
                                    acked_seq = frame_id;
                                }
                            }
                            Ok(ClientMessage::UpdateSettings(settings)) => {
                                last_activity = Instant::now();
                                let clamped = settings.clamped();
                                if clamped != client_settings {
                                    info!(
                                        "Client '{client_name}' switched stream settings: codec={}, quality={}, fps={}, scale={}%",
                                        clamped.codec.label(),
                                        clamped.quality,
                                        clamped.max_fps,
                                        clamped.scale_percent
                                    );
                                    client_settings = clamped;
                                    let _ = enc_job_tx.send(EncodeJob::UpdateSettings(clamped));
                                    force_keyframe = true;
                                }
                            }
                            Ok(ClientMessage::Ping { timestamp_ms }) => {
                                let pong = ServerMessage::Pong { timestamp_ms };
                                if let Ok(data) = pong.to_bytes() {
                                    if let Err(e) = ws_tx.send(Message::Binary(data)).await {
                                        break Err(e.into());
                                    }
                                }
                            }
                            Ok(ClientMessage::RequestKeyFrame) => {
                                force_keyframe = true;
                            }
                            Ok(ClientMessage::SetClientViewport { width, height }) => {
                                last_activity = Instant::now();
                                info!("Client '{client_name}' adapted viewport resolution cap: {width}x{height}");
                                let _ = enc_job_tx.send(EncodeJob::SetViewport(width, height));
                                force_keyframe = true;
                            }
                            Ok(ClientMessage::LockSession) => {
                                last_activity = Instant::now();
                                info!("Client '{client_name}' requested Ubuntu screen lock");
                                let _ = state.input_tx.send(InputEvent::ReleaseAllKeys);
                                if let Err(err) = crate::session::lock_screen().await {
                                    let notice = ServerMessage::ServerNotice {
                                        message: format!("Gagal mengunci layar: {err:#}"),
                                    };
                                    if let Ok(b) = notice.to_bytes() {
                                        let _ = ws_tx.send(Message::Binary(b)).await;
                                    }
                                }
                            }
                            Ok(ClientMessage::UnlockSession { os_password }) => {
                                info!("Client '{client_name}' requested PAM-verified Ubuntu session unlock");
                                let result_msg = if unlock_failures >= MAX_UNLOCK_FAILURES_PER_SESSION {
                                    ServerMessage::UnlockResult {
                                        ok: false,
                                        message: "Terlalu banyak percobaan unlock gagal pada sesi ini.".into(),
                                    }
                                } else {
                                    match crate::session::unlock_screen_with_password(&os_password).await {
                                        Ok(()) => {
                                            unlock_failures = 0;
                                            ServerMessage::UnlockResult {
                                                ok: true,
                                                message: "Berhasil membuka kunci Ubuntu! Memulihkan layar...".into(),
                                            }
                                        }
                                        Err(err) => {
                                            unlock_failures += 1;
                                            tokio::time::sleep(Duration::from_secs(1)).await;
                                            ServerMessage::UnlockResult {
                                                ok: false,
                                                message: format!("{err:#}"),
                                            }
                                        }
                                    }
                                };
                                if let Err(e) = ws_tx.send(Message::Binary(result_msg.to_bytes()?)).await {
                                    break Err(e.into());
                                }
                            }
                            Ok(ClientMessage::ClipboardSet { text }) => {
                                if text.len() <= crate::clipboard::MAX_CLIPBOARD_BYTES {
                                    last_known_clipboard = Some(text.clone());
                                    if let Err(err) = crate::clipboard::write_clipboard_text(&text).await {
                                        debug!("Failed to write Ubuntu clipboard: {err:#}");
                                    }
                                }
                            }
                            Ok(ClientMessage::ClipboardGet) => {
                                if let Some(text) = crate::clipboard::read_clipboard_text().await {
                                    last_known_clipboard = Some(text.clone());
                                    let _ = aux_tx.send(ServerMessage::ClipboardText { text });
                                }
                            }
                            Ok(ClientMessage::FileList { path }) => {
                                let policy = state.file_policy.clone();
                                let res = tokio::task::spawn_blocking(move || {
                                    crate::files::list_directory(&path, &policy)
                                })
                                .await;
                                if let Ok(msg) = res {
                                    let _ = aux_tx.send(msg);
                                }
                            }
                            Ok(ClientMessage::FileUploadStart {
                                transfer_id,
                                dir_path,
                                file_name,
                                total_size,
                            }) => {
                                info!(
                                    "Client '{client_name}' uploading '{file_name}' ({total_size} bytes) to '{dir_path}'"
                                );
                                let ack = upload_mgr.start_upload(
                                    transfer_id,
                                    &dir_path,
                                    &file_name,
                                    total_size,
                                    &state.file_policy,
                                );
                                let _ = aux_tx.send(ack);
                            }
                            Ok(ClientMessage::FileUploadChunk {
                                transfer_id,
                                offset,
                                data,
                                eof,
                            }) => {
                                let ack = upload_mgr.write_chunk(transfer_id, offset, &data, eof);
                                let _ = aux_tx.send(ack);
                            }
                            Ok(ClientMessage::FileDownloadRequest {
                                transfer_id,
                                remote_path,
                            }) => {
                                info!("Client '{client_name}' downloading '{remote_path}'");
                                let tx = aux_tx.clone();
                                let policy = state.file_policy.clone();
                                tokio::spawn(async move {
                                    crate::files::stream_download(transfer_id, remote_path, policy, tx).await;
                                });
                            }
                            Ok(ClientMessage::AuthResponse { .. }) => {}
                            Err(err) => {
                                warn!("Failed to deserialize client message from {peer}: {err}");
                            }
                        }
                    }
                    Some(Ok(Message::Ping(payload))) => {
                        if let Err(e) = ws_tx.send(Message::Pong(payload)).await {
                            break Err(e.into());
                        }
                    }
                    Some(Ok(Message::Close(_))) | None => {
                        break Ok(());
                    }
                    Some(Ok(_)) => {}
                    Some(Err(e)) => {
                        break Err(e.into());
                    }
                }
            }

            done = enc_done_rx.recv() => {
                encoding_busy = false;
                match done {
                    Some(EncodedOutput { wire_frame_id, payload: Some(bytes) }) => {
                        if let Err(e) = ws_tx.send(Message::Binary(bytes)).await {
                            break Err(e.into());
                        }
                        sent_seq = wire_frame_id;
                        last_send_time = Instant::now();
                    }
                    Some(EncodedOutput { payload: None, .. }) => {
                        // Frame was unchanged or skipped; nothing sent
                    }
                    None => break Ok(()),
                }
            }

            aux_msg = aux_rx.recv() => {
                if let Some(msg) = aux_msg {
                    if let Ok(bytes) = msg.to_bytes() {
                        if let Err(e) = ws_tx.send(Message::Binary(bytes)).await {
                            break Err(e.into());
                        }
                    }
                }
            }

            changed = frames_rx.changed() => {
                if changed.is_err() {
                    break Ok(());
                }
                let _ = frames_rx.borrow_and_update();
            }

            _ = tick.tick() => {
                // Enforce optional session max duration & inactivity timeouts
                if let Some(max_dur) = session_timeout {
                    if session_started.elapsed() >= max_dur {
                        let reason = format!(
                            "Session expired (max duration {}m reached). Please reconnect.",
                            max_dur.as_secs().div_ceil(60).max(1)
                        );
                        info!("Client '{client_name}' ({peer}) disconnected: {reason}");
                        let _ = ws_tx
                            .send(Message::Close(Some(
                                tokio_tungstenite::tungstenite::protocol::CloseFrame {
                                    code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Normal,
                                    reason: reason.into(),
                                },
                            )))
                            .await;
                        break Ok(());
                    }
                }
                if let Some(idle_dur) = idle_timeout {
                    if last_activity.elapsed() >= idle_dur {
                        let reason = format!(
                            "Session disconnected due to inactivity timeout ({}m).",
                            idle_dur.as_secs().div_ceil(60).max(1)
                        );
                        info!("Client '{client_name}' ({peer}) disconnected: {reason}");
                        let _ = ws_tx
                            .send(Message::Close(Some(
                                tokio_tungstenite::tungstenite::protocol::CloseFrame {
                                    code: tokio_tungstenite::tungstenite::protocol::frame::coding::CloseCode::Normal,
                                    reason: reason.into(),
                                },
                            )))
                            .await;
                        break Ok(());
                    }
                }
                if let Some(due) = pending_clip_read {
                    if Instant::now() >= due {
                        pending_clip_read = None;
                        if !*locked_rx.borrow() {
                            if let Some(current) = crate::clipboard::read_clipboard_text().await {
                                if last_known_clipboard.as_deref() != Some(current.as_str()) {
                                    last_known_clipboard = Some(current.clone());
                                    let _ = aux_tx.send(ServerMessage::ClipboardText { text: current });
                                }
                            }
                        }
                    }
                }
            }
        }
    };

    drop(enc_job_tx);
    let _ = state.input_tx.send(InputEvent::ReleaseAllKeys);
    info!("Client '{client_name}' ({peer}) disconnected");
    session_result
}

fn can_send(sent_seq: u64, acked_seq: u64, last_send_time: Instant) -> bool {
    let in_flight = sent_seq.saturating_sub(acked_seq);
    in_flight < MAX_IN_FLIGHT_FRAMES || last_send_time.elapsed() > Duration::from_millis(250)
}

#[cfg(test)]
mod tests {
    use super::*;
    use cfrd_protocol::{compute_auth_response, FrameEncoding, KeyCode, VideoCodec};

    #[tokio::test]
    async fn e2e_session_timeout_and_max_sessions_policy() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let display = crate::backend::dummy::start().await.unwrap();
        let (_locked_tx, locked_rx) = watch::channel(false);

        let policy = SessionPolicy {
            max_sessions: 1,
            session_timeout: Some(Duration::from_millis(120)),
            idle_timeout: None,
        };
        let srv = tokio::spawn(async move {
            let _ = run_ws_server_with_policies(
                listener,
                "secret-pass".into(),
                display,
                StreamSettings::default(),
                locked_rx,
                FilePolicy::default(),
                policy,
            )
            .await;
        });

        let url = format!("ws://{addr}/ws");
        let (mut ws1, _) = tokio_tungstenite::connect_async(&url).await.unwrap();
        // Authenticate client 1
        let msg = match ws1.next().await.unwrap().unwrap() {
            Message::Binary(b) => ServerMessage::from_bytes(&b).unwrap(),
            other => panic!("unexpected {other:?}"),
        };
        let nonce = match msg {
            ServerMessage::AuthChallenge { nonce, .. } => nonce,
            other => panic!("unexpected {other:?}"),
        };
        let resp = ClientMessage::AuthResponse {
            protocol_version: PROTOCOL_VERSION,
            response: compute_auth_response("secret-pass", &nonce),
            client_name: "timeout-tester".into(),
        };
        ws1.send(Message::Binary(resp.to_bytes().unwrap()))
            .await
            .unwrap();
        let auth_res = match ws1.next().await.unwrap().unwrap() {
            Message::Binary(b) => ServerMessage::from_bytes(&b).unwrap(),
            other => panic!("unexpected {other:?}"),
        };
        assert!(matches!(auth_res, ServerMessage::AuthResult { ok: true, .. }));

        // While client 1 holds the only permit (max_sessions=1), a 2nd connection is dropped
        let second_attempt = tokio_tungstenite::connect_async(&url).await;
        assert!(second_attempt.is_err());

        // Client 1 receives CloseFrame once 120ms session_timeout expires
        let mut saw_expiry_close = false;
        let deadline = tokio::time::sleep(Duration::from_secs(2));
        tokio::pin!(deadline);
        loop {
            tokio::select! {
                _ = &mut deadline => break,
                item = ws1.next() => {
                    match item {
                        Some(Ok(Message::Close(Some(frame)))) if frame.reason.contains("Session expired") => {
                            saw_expiry_close = true;
                            break;
                        }
                        None => break,
                        _ => {}
                    }
                }
            }
        }
        assert!(saw_expiry_close, "expected server CloseFrame on session expiration");
        srv.abort();
    }

    #[tokio::test]
    async fn e2e_ws_auth_h264_and_delta_tiles_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let display = crate::backend::dummy::start().await.unwrap();
        let (_locked_tx, locked_rx) = watch::channel(false);

        let srv = tokio::spawn(async move {
            let _ = run_ws_server(
                listener,
                "super-secret".into(),
                display,
                StreamSettings::default(),
                locked_rx,
            )
            .await;
        });

        let url = format!("ws://{addr}/ws");
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

        // 1. Auth handshake
        let nonce = match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => match ServerMessage::from_bytes(&b).unwrap() {
                ServerMessage::AuthChallenge { nonce, .. } => nonce,
                other => panic!("expected AuthChallenge, got {other:?}"),
            },
            other => panic!("expected binary frame, got {other:?}"),
        };

        let resp = ClientMessage::AuthResponse {
            protocol_version: PROTOCOL_VERSION,
            response: compute_auth_response("super-secret", &nonce),
            client_name: "test-windows-client".into(),
        };
        ws.send(Message::Binary(resp.to_bytes().unwrap()))
            .await
            .unwrap();

        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => match ServerMessage::from_bytes(&b).unwrap() {
                ServerMessage::AuthResult { ok: true, width, height, .. } => {
                    assert_eq!((width, height), (1280, 720));
                }
                other => panic!("expected AuthResult ok, got {other:?}"),
            },
            other => panic!("expected binary frame, got {other:?}"),
        }

        // 2. Receive initial SessionState(locked=false) then default H.264 keyframe
        let mut frame_id = None;
        for _ in 0..5 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                match ServerMessage::from_bytes(&b).unwrap() {
                    ServerMessage::SessionState { locked: false, .. } => continue,
                    ServerMessage::ClipboardText { .. } => continue,
                    ServerMessage::VideoFrame {
                        frame_id: fid,
                        encoding: FrameEncoding::H264 { is_keyframe },
                        data,
                        ..
                    } => {
                        assert!(is_keyframe);
                        assert!(data.len() > 20);
                        frame_id = Some(fid);
                        break;
                    }
                    other => panic!("expected H264 VideoFrame, got {other:?}"),
                }
            }
        }
        let frame_id = frame_id.expect("did not receive initial H264 VideoFrame");

        // 3. Switch live to DeltaTiles and confirm TileFrame arrives with zero restart
        ws.send(Message::Binary(
            ClientMessage::FrameAck { frame_id }.to_bytes().unwrap(),
        ))
        .await
        .unwrap();
        ws.send(Message::Binary(
            ClientMessage::UpdateSettings(StreamSettings {
                codec: VideoCodec::DeltaTiles,
                quality: 70,
                max_fps: 30,
                scale_percent: 100,
            })
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();

        let mut got_tile_frame = false;
        for _ in 0..10 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                if let Ok(ServerMessage::TileFrame { tiles, .. }) = ServerMessage::from_bytes(&b) {
                    assert!(!tiles.is_empty());
                    got_tile_frame = true;
                    break;
                }
            }
        }
        assert!(got_tile_frame, "did not receive TileFrame after switching codec");

        // 4. Input + Ping -> Pong
        ws.send(Message::Binary(
            ClientMessage::Input(InputEvent::Key {
                code: KeyCode::A,
                pressed: true,
            })
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();
        ws.send(Message::Binary(
            ClientMessage::Ping { timestamp_ms: 9999 }
                .to_bytes()
                .unwrap(),
        ))
        .await
        .unwrap();

        let mut got_pong = false;
        for _ in 0..10 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                if let Ok(ServerMessage::Pong { timestamp_ms: 9999 }) = ServerMessage::from_bytes(&b)
                {
                    got_pong = true;
                    break;
                }
            }
        }
        assert!(got_pong, "did not receive Pong response");

        let _ = ws.close(None).await;
        srv.abort();
    }

    #[tokio::test]
    async fn e2e_locked_session_sends_lock_auth_prompt_and_resumes_on_unlock() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let display = crate::backend::dummy::start().await.unwrap();
        let (locked_tx, locked_rx) = watch::channel(true);

        let srv = tokio::spawn(async move {
            let _ = run_ws_server(
                listener,
                "secret".into(),
                display,
                StreamSettings::default(),
                locked_rx,
            )
            .await;
        });

        let url = format!("ws://{addr}/ws");
        let (mut ws, _) = tokio_tungstenite::connect_async(&url).await.unwrap();

        let nonce = match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => match ServerMessage::from_bytes(&b).unwrap() {
                ServerMessage::AuthChallenge { nonce, .. } => nonce,
                other => panic!("expected AuthChallenge, got {other:?}"),
            },
            other => panic!("expected binary, got {other:?}"),
        };

        ws.send(Message::Binary(
            ClientMessage::AuthResponse {
                protocol_version: PROTOCOL_VERSION,
                response: compute_auth_response("secret", &nonce),
                client_name: "lock-test".into(),
            }
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();

        // Expect AuthResult ok
        match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => assert!(matches!(
                ServerMessage::from_bytes(&b).unwrap(),
                ServerMessage::AuthResult { ok: true, .. }
            )),
            other => panic!("expected AuthResult, got {other:?}"),
        }

        // Expect immediate SessionState { locked: true }
        let mut got_locked = false;
        for _ in 0..5 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                match ServerMessage::from_bytes(&b).unwrap() {
                    ServerMessage::ClipboardText { .. } => continue,
                    ServerMessage::SessionState { locked: true, .. } => {
                        got_locked = true;
                        break;
                    }
                    other => panic!("expected SessionState(locked=true), got {other:?}"),
                }
            }
        }
        assert!(got_locked);

        // Now unlock -> expect SessionState { locked: false } followed by live video frame
        locked_tx.send(false).unwrap();
        let mut got_unlocked = false;
        let mut got_video = false;
        for _ in 0..10 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                match ServerMessage::from_bytes(&b).unwrap() {
                    ServerMessage::SessionState { locked: false, .. } => got_unlocked = true,
                    ServerMessage::VideoFrame { .. } => {
                        got_video = true;
                        break;
                    }
                    _ => {}
                }
            }
        }
        assert!(got_unlocked, "did not receive SessionState(locked=false)");
        assert!(got_video, "did not receive video frame after unlock");

        let _ = ws.close(None).await;
        srv.abort();
    }

    #[tokio::test]
    async fn e2e_file_upload_list_and_download_roundtrip() {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let display = crate::backend::dummy::start().await.unwrap();
        let (_locked_tx, locked_rx) = watch::channel(false);

        let tmp_dir = std::env::temp_dir().join(format!(
            "cfrd-file-test-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&tmp_dir);
        std::fs::create_dir_all(&tmp_dir).unwrap();

        let policy = FilePolicy {
            root: Some(tmp_dir.clone()),
            disabled: false,
        };
        let srv = tokio::spawn(async move {
            let _ = run_ws_server_with_file_policy(
                listener,
                "files-pass".into(),
                display,
                StreamSettings::default(),
                locked_rx,
                policy,
            )
            .await;
        });

        let (mut ws, _) = tokio_tungstenite::connect_async(format!("ws://{addr}/ws"))
            .await
            .unwrap();

        let nonce = match ws.next().await.unwrap().unwrap() {
            Message::Binary(b) => match ServerMessage::from_bytes(&b).unwrap() {
                ServerMessage::AuthChallenge { nonce, .. } => nonce,
                other => panic!("expected AuthChallenge, got {other:?}"),
            },
            other => panic!("expected binary, got {other:?}"),
        };
        ws.send(Message::Binary(
            ClientMessage::AuthResponse {
                protocol_version: PROTOCOL_VERSION,
                response: compute_auth_response("files-pass", &nonce),
                client_name: "file-test".into(),
            }
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();

        // Wait for AuthResult
        let _ = ws.next().await;

        // 1. Upload a test payload into tmp_dir
        let payload = b"Halo CFRD File Transfer 2-Arah!".to_vec();
        ws.send(Message::Binary(
            ClientMessage::FileUploadStart {
                transfer_id: 1,
                dir_path: tmp_dir.to_string_lossy().to_string(),
                file_name: "uji.txt".into(),
                total_size: payload.len() as u64,
            }
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();
        ws.send(Message::Binary(
            ClientMessage::FileUploadChunk {
                transfer_id: 1,
                offset: 0,
                data: payload.clone(),
                eof: true,
            }
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();

        let mut saved_path = None;
        for _ in 0..20 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                if let Ok(ServerMessage::FileUploadAck {
                    transfer_id: 1,
                    done: true,
                    saved_path: Some(p),
                    error: None,
                    ..
                }) = ServerMessage::from_bytes(&b)
                {
                    saved_path = Some(p);
                    break;
                }
            }
        }
        let saved_path = saved_path.expect("did not receive upload completion ack");

        // 2. List tmp_dir and confirm uji.txt is present
        ws.send(Message::Binary(
            ClientMessage::FileList {
                path: tmp_dir.to_string_lossy().to_string(),
            }
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();

        let mut found_file = false;
        for _ in 0..20 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                if let Ok(ServerMessage::FileListResult { entries, error: None, .. }) =
                    ServerMessage::from_bytes(&b)
                {
                    found_file = entries.iter().any(|e| e.name == "uji.txt" && !e.is_dir);
                    break;
                }
            }
        }
        assert!(found_file, "uploaded file not found in FileListResult");

        // 3. Download it back and verify exact byte equality
        ws.send(Message::Binary(
            ClientMessage::FileDownloadRequest {
                transfer_id: 2,
                remote_path: saved_path,
            }
            .to_bytes()
            .unwrap(),
        ))
        .await
        .unwrap();

        let mut downloaded = Vec::new();
        for _ in 0..20 {
            if let Some(Ok(Message::Binary(b))) = ws.next().await {
                if let Ok(ServerMessage::FileDownloadChunk {
                    transfer_id: 2,
                    data,
                    eof,
                    error: None,
                    ..
                }) = ServerMessage::from_bytes(&b)
                {
                    downloaded.extend_from_slice(&data);
                    if eof {
                        break;
                    }
                }
            }
        }
        assert_eq!(downloaded, payload);

        let _ = std::fs::remove_dir_all(&tmp_dir);
        let _ = ws.close(None).await;
        srv.abort();
    }
}
