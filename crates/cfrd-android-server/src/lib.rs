use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, Once, OnceLock};

use cfrd_protocol::{InputEvent, MouseButton, StreamSettings, VideoCodec};
use cfrd_server::backend::DisplayHandle;
use cfrd_server::config::{BackendChoice, CodecChoice, ServerConfig, TunnelMode};
use cfrd_server::encoder::RawI420Frame;
use cfrd_server::server::run_ws_server;
use cfrd_server::tunnel::TunnelGuard;
use jni::objects::{GlobalRef, JByteBuffer, JClass, JObject, JString, JValue};
use jni::sys::{jboolean, jint, JNI_FALSE, JNI_TRUE};
use jni::{JNIEnv, JavaVM};
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot, watch};
use tracing::{info, warn};

static LOGGER_INIT: Once = Once::new();
static ACTIVE_SERVER: OnceLock<Mutex<Option<ActiveAndroidServer>>> = OnceLock::new();

struct ActiveAndroidServer {
    frames_tx: watch::Sender<Option<Arc<RawI420Frame>>>,
    frame_counter: AtomicU64,
    shutdown_tx: Option<oneshot::Sender<()>>,
}

fn active_server() -> &'static Mutex<Option<ActiveAndroidServer>> {
    ACTIVE_SERVER.get_or_init(|| Mutex::new(None))
}

fn init_logger() {
    LOGGER_INIT.call_once(|| {
        android_logger::init_once(
            android_logger::Config::default()
                .with_max_level(log::LevelFilter::Info)
                .with_tag("CFRD-Server"),
        );
    });
}

fn get_jstring(env: &mut JNIEnv, s: JString) -> String {
    if s.is_null() {
        return String::new();
    }
    env.get_string(&s)
        .map(|js| js.into())
        .unwrap_or_default()
}

fn notify_status(vm: &JavaVM, cb: &GlobalRef, running: bool, status: &str, ws_url: &str) {
    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let Ok(j_status) = env.new_string(status) else {
        return;
    };
    let Ok(j_url) = env.new_string(ws_url) else {
        return;
    };
    let _ = env.call_method(
        cb.as_obj(),
        "onServerStatus",
        "(ZLjava/lang/String;Ljava/lang/String;)V",
        &[
            JValue::Bool(if running { JNI_TRUE } else { JNI_FALSE }),
            JValue::Object(&j_status),
            JValue::Object(&j_url),
        ],
    );
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

fn forward_input_to_java(vm: &JavaVM, cb: &GlobalRef, event: InputEvent) {
    let (kind, a, b, c, d): (i32, f32, f32, i32, i32) = match event {
        InputEvent::MouseMove { x, y } => (1, x as f32, y as f32, 0, 0),
        InputEvent::MouseButton { button, pressed } => {
            let btn_code = match button {
                MouseButton::Left => 1,
                MouseButton::Right => 2,
                MouseButton::Middle => 3,
                MouseButton::Back => 4,
                MouseButton::Forward => 5,
            };
            (2, 0.0, 0.0, btn_code, if pressed { 1 } else { 0 })
        }
        InputEvent::MouseScroll { delta_x, delta_y } => (3, delta_x as f32, delta_y as f32, 0, 0),
        InputEvent::Key { code, pressed } => {
            (4, 0.0, 0.0, code.to_x11_keysym() as i32, if pressed { 1 } else { 0 })
        }
        InputEvent::ReleaseAllKeys => (5, 0.0, 0.0, 0, 0),
    };

    let Ok(mut env) = vm.attach_current_thread() else {
        return;
    };
    let _ = env.call_method(
        cb.as_obj(),
        "onRemoteInput",
        "(IFFII)V",
        &[
            JValue::Int(kind),
            JValue::Float(a),
            JValue::Float(b),
            JValue::Int(c),
            JValue::Int(d),
        ],
    );
    if env.exception_check().unwrap_or(false) {
        let _ = env.exception_clear();
    }
}

#[cfg(target_os = "android")]
fn register_clipboard_hooks(vm: Arc<JavaVM>, cb: Arc<GlobalRef>) {
    let vm_read = vm.clone();
    let cb_read = cb.clone();
    let vm_write = vm;
    let cb_write = cb;

    cfrd_server::clipboard::set_android_clipboard_hooks(
        move || {
            let mut env = vm_read.attach_current_thread().ok()?;
            let result = env
                .call_method(cb_read.as_obj(), "onReadClipboard", "()Ljava/lang/String;", &[])
                .ok()?;
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
                return None;
            }
            let obj = result.l().ok()?;
            if obj.is_null() {
                return None;
            }
            let jstr = JString::from(obj);
            let text: String = env.get_string(&jstr).ok()?.into();
            if text.is_empty() { None } else { Some(text) }
        },
        move |text: &str| {
            let mut env = vm_write
                .attach_current_thread()
                .map_err(|e| anyhow::anyhow!("JNI attach failed: {e}"))?;
            let jtext = env
                .new_string(text)
                .map_err(|e| anyhow::anyhow!("JNI string failed: {e}"))?;
            env.call_method(
                cb_write.as_obj(),
                "onWriteClipboard",
                "(Ljava/lang/String;)V",
                &[JValue::Object(&jtext)],
            )
            .map_err(|e| anyhow::anyhow!("JNI onWriteClipboard failed: {e}"))?;
            if env.exception_check().unwrap_or(false) {
                let _ = env.exception_clear();
            }
            Ok(())
        },
    );
}

#[no_mangle]
pub extern "system" fn Java_com_cfrd_server_NativeServer_nativeStartServer<'local>(
    mut env: JNIEnv<'local>,
    _class: JClass<'local>,
    password: JString<'local>,
    port: jint,
    tunnel_mode: JString<'local>,
    tunnel_token: JString<'local>,
    public_url: JString<'local>,
    cloudflared_path: JString<'local>,
    home_dir: JString<'local>,
    device_name: JString<'local>,
    init_width: jint,
    init_height: jint,
    callback: JObject<'local>,
) -> jboolean {
    init_logger();

    let password_str = get_jstring(&mut env, password);
    let tunnel_mode_str = get_jstring(&mut env, tunnel_mode);
    let tunnel_token_str = get_jstring(&mut env, tunnel_token);
    let public_url_str = get_jstring(&mut env, public_url);
    let cloudflared_bin = get_jstring(&mut env, cloudflared_path);
    let home_dir_str = get_jstring(&mut env, home_dir);
    let device_name_str = get_jstring(&mut env, device_name);

    if !home_dir_str.trim().is_empty() {
        std::env::set_var("CFRD_HOME_DIR", home_dir_str.trim());
    }
    if !device_name_str.trim().is_empty() {
        std::env::set_var("CFRD_HOSTNAME", device_name_str.trim());
    }

    let Ok(vm) = env.get_java_vm() else {
        return JNI_FALSE;
    };
    let Ok(cb_ref) = env.new_global_ref(callback) else {
        return JNI_FALSE;
    };

    let vm = Arc::new(vm);
    let cb = Arc::new(cb_ref);

    #[cfg(target_os = "android")]
    register_clipboard_hooks(vm.clone(), cb.clone());

    // Stop any previously active instance first.
    if let Ok(mut slot) = active_server().lock() {
        if let Some(mut prev) = slot.take() {
            if let Some(tx) = prev.shutdown_tx.take() {
                let _ = tx.send(());
            }
        }
    }

    let (frames_tx, frames_rx) = watch::channel::<Option<Arc<RawI420Frame>>>(None);
    let (input_tx, mut input_rx) = mpsc::unbounded_channel::<InputEvent>();
    let (_locked_tx, locked_rx) = watch::channel::<bool>(false);
    let (shutdown_tx, shutdown_rx) = oneshot::channel::<()>();

    if let Ok(mut slot) = active_server().lock() {
        *slot = Some(ActiveAndroidServer {
            frames_tx,
            frame_counter: AtomicU64::new(1),
            shutdown_tx: Some(shutdown_tx),
        });
    }

    let is_tailscale_mode = tunnel_mode_str.trim().eq_ignore_ascii_case("tailscale");
    let mode = match tunnel_mode_str.trim().to_ascii_lowercase().as_str() {
        "quick" => TunnelMode::Quick,
        "named" => TunnelMode::Named,
        // On Android, Tailscale runs via the Android Tailscale VPN app (no separate CLI binary),
        // so we bind directly on 0.0.0.0:<port> and expose the detected 100.64.0.0/10 VPN IP.
        _ => TunnelMode::None,
    };
    let bind_port = if port > 0 && port <= 65535 {
        port as u16
    } else {
        8443
    };
    let w = (init_width.max(2) as u32) & !1;
    let h = (init_height.max(2) as u32) & !1;

    let cfg = ServerConfig {
        bind: "0.0.0.0".to_string(),
        port: bind_port,
        password: Some(password_str.clone()),
        tunnel: mode,
        tunnel_token: if tunnel_token_str.trim().is_empty() {
            None
        } else {
            Some(tunnel_token_str.trim().to_string())
        },
        public_url: if public_url_str.trim().is_empty() {
            None
        } else {
            Some(public_url_str.trim().to_string())
        },
        cloudflared_bin: if cloudflared_bin.trim().is_empty() {
            "cloudflared".to_string()
        } else {
            cloudflared_bin.trim().to_string()
        },
        tailscale_bin: "tailscale".to_string(),
        tailscale_serve: false,
        backend: BackendChoice::Auto,
        codec: CodecChoice::H264,
        quality: 68,
        fps: 30,
        scale: 100,
        file_root: if home_dir_str.trim().is_empty() {
            None
        } else {
            Some(std::path::PathBuf::from(home_dir_str.trim()))
        },
        disable_file_transfer: false,
        session_timeout_mins: 0,
        idle_timeout_mins: 0,
        max_sessions: 32,
        install_autostart: false,
        uninstall_autostart: false,
        autostart_status: false,
    };

    std::thread::Builder::new()
        .name("cfrd-android-server".to_string())
        .spawn(move || {
            let rt = match tokio::runtime::Builder::new_multi_thread()
                .worker_threads(3)
                .enable_all()
                .build()
            {
                Ok(rt) => rt,
                Err(err) => {
                    notify_status(&vm, &cb, false, &format!("Gagal memulai runtime: {err}"), "");
                    return;
                }
            };

            rt.block_on(async move {
                let bind_addr = format!("0.0.0.0:{bind_port}");
                let listener = match TcpListener::bind(&bind_addr).await {
                    Ok(l) => l,
                    Err(err) => {
                        notify_status(
                            &vm,
                            &cb,
                            false,
                            &format!("Gagal membuka port {bind_port}: {err}"),
                            "",
                        );
                        return;
                    }
                };
                info!("CFRD Android Server listening on ws://{bind_addr}/ws");

                let display = DisplayHandle {
                    backend_name: format!("Android MediaProjection ({w}x{h})"),
                    initial_size: (w, h),
                    frames_rx,
                    input_tx,
                };

                let default_settings = StreamSettings {
                    codec: VideoCodec::H264,
                    quality: 68,
                    max_fps: 30,
                    scale_percent: 100,
                };

                // Forward incoming remote input events to Java AccessibilityService
                let vm_input = vm.clone();
                let cb_input = cb.clone();
                let input_task = tokio::task::spawn_blocking(move || {
                    while let Some(ev) = input_rx.blocking_recv() {
                        forward_input_to_java(&vm_input, &cb_input, ev);
                    }
                });

                notify_status(
                    &vm,
                    &cb,
                    true,
                    match mode {
                        TunnelMode::Quick => "Menghubungkan Cloudflare Quick Tunnel...",
                        TunnelMode::Named => "Menghubungkan Cloudflare Named Tunnel...",
                        TunnelMode::Tailscale => "Server Aktif (Tailscale WireGuard P2P)",
                        TunnelMode::None if is_tailscale_mode => {
                            "Server Aktif (Tailscale WireGuard P2P + LAN)"
                        }
                        TunnelMode::None => "Server Aktif (Mode LAN / Wi-Fi)",
                    },
                    "",
                );

                // Start WebSocket server immediately so LAN connections work even while tunnel connects
                let ws_password = password_str;
                let ws_handle = tokio::spawn(async move {
                    if let Err(err) =
                        run_ws_server(listener, ws_password, display, default_settings, locked_rx)
                            .await
                    {
                        warn!("WebSocket server ended: {err:#}");
                    }
                });

                // Start Cloudflare tunnel (with graceful fallback to LAN if tunnel fails on Android)
                let mut tunnel_opt: Option<TunnelGuard> = if mode != TunnelMode::None {
                    match TunnelGuard::start(&cfg).await {
                        Ok(guard) => {
                            let ws_url = guard.public_ws_url.clone().unwrap_or_default();
                            let msg = if ws_url.is_empty() {
                                "Cloudflare Named Tunnel Aktif".to_string()
                            } else {
                                "Aktif (Cloudflare Tunnel + LAN)".to_string()
                            };
                            notify_status(&vm, &cb, true, &msg, &ws_url);
                            Some(guard)
                        }
                        Err(err) => {
                            warn!("Cloudflare tunnel failed on Android, staying active on LAN: {err:#}");
                            notify_status(
                                &vm,
                                &cb,
                                true,
                                &format!("Server LAN Aktif (Tunnel gagal: {err})"),
                                "",
                            );
                            None
                        }
                    }
                } else {
                    None
                };

                // Wait until nativeStopServer() triggers shutdown
                let _ = shutdown_rx.await;
                info!("Stopping CFRD Android Server...");

                ws_handle.abort();
                input_task.abort();
                if let Some(mut tunnel) = tunnel_opt.take() {
                    tunnel.shutdown().await;
                }
                notify_status(&vm, &cb, false, "Server dihentikan", "");
            });
        })
        .ok();

    JNI_TRUE
}

#[no_mangle]
pub extern "system" fn Java_com_cfrd_server_NativeServer_nativePushFrameRgba<'local>(
    env: JNIEnv<'local>,
    _class: JClass<'local>,
    rgba_buffer: JByteBuffer<'local>,
    width: jint,
    height: jint,
    row_stride: jint,
) {
    if width <= 0 || height <= 0 || row_stride <= 0 {
        return;
    }
    let Ok(ptr) = env.get_direct_buffer_address(&rgba_buffer) else {
        return;
    };
    let Ok(cap) = env.get_direct_buffer_capacity(&rgba_buffer) else {
        return;
    };
    if ptr.is_null() || cap == 0 {
        return;
    }

    let rgba = unsafe { std::slice::from_raw_parts(ptr as *const u8, cap) };

    let Ok(slot) = active_server().lock() else {
        return;
    };
    let Some(server) = slot.as_ref() else {
        return;
    };

    let frame_id = server.frame_counter.fetch_add(1, Ordering::Relaxed);
    let frame = RawI420Frame::from_rgba_strided(
        frame_id,
        width as u32,
        height as u32,
        row_stride as usize,
        rgba,
    );
    let _ = server.frames_tx.send(Some(Arc::new(frame)));
}

#[no_mangle]
pub extern "system" fn Java_com_cfrd_server_NativeServer_nativeStopServer<'local>(
    _env: JNIEnv<'local>,
    _class: JClass<'local>,
) {
    if let Ok(mut slot) = active_server().lock() {
        if let Some(mut server) = slot.take() {
            if let Some(tx) = server.shutdown_tx.take() {
                let _ = tx.send(());
            }
        }
    }
}
