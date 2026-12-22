use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cfrd_protocol::{FileEntry, InputEvent, KeyCode, VideoCodec};
use eframe::egui;
use tokio::sync::mpsc;

use crate::clipboard;
use crate::config::{ClientProfile, ConnectionMode};
use crate::input::{InputTranslator, TouchPointerMode, TouchVisualKind};
use crate::network::{
    spawn_network_session, ConnectParams, FrameQueue, FrameUpdate, NetworkCommand, NetworkEvent,
};
use crate::tailscale::{
    build_peer_ws_url, query_local_tailscale_status, TailscaleStatus,
};
use crate::PlatformHooks;

const MIN_VIEW_ZOOM: f32 = 1.0;
const MAX_VIEW_ZOOM: f32 = 5.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FilePanelTab {
    RemoteUbuntu,
    LocalUpload,
}

#[derive(Debug, Clone)]
struct TransferStatus {
    transfer_id: u64,
    is_upload: bool,
    file_name: String,
    transferred: u64,
    total: u64,
    done: bool,
    saved_path: Option<String>,
    error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum ConnectionState {
    Disconnected,
    Connecting(String),
    Connected {
        hostname: String,
        display_backend: String,
    },
}

pub struct CfrdApp {
    rt: tokio::runtime::Runtime,
    profile: ClientProfile,
    password: String,
    show_password: bool,
    cf_access_client_secret: String,
    show_cf_access: bool,

    state: ConnectionState,
    status_message: Option<String>,
    is_error: bool,

    cmd_tx: Option<mpsc::UnboundedSender<NetworkCommand>>,
    event_rx: mpsc::UnboundedReceiver<NetworkEvent>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
    frame_queue: FrameQueue,

    texture: Option<egui::TextureHandle>,
    frame_size: (usize, usize),

    // Live telemetry
    rtt_ms: Option<u64>,
    fps_counter: u32,
    bytes_counter: usize,
    stats_window_start: Instant,
    current_fps: f32,
    current_kbps: f32,

    // UI & input state
    #[allow(dead_code)]
    fullscreen: bool,
    was_focused: bool,
    input_translator: InputTranslator,

    // Zoom & pan viewport state (pinch-to-zoom on Android + zoom buttons on all platforms)
    view_zoom: f32,
    view_pan: egui::Vec2,
    touch_fx: Option<(egui::Pos2, TouchVisualKind, Instant)>,
    long_press_charge: Option<(egui::Pos2, f32)>,

    // Platform hooks & mobile/touch virtual controls (Android + optional on desktop)
    hooks: PlatformHooks,
    frame_text_edit_focused: bool,
    was_text_edit_focused: bool,
    show_touch_bar: bool,
    show_quick_type: bool,
    focus_quick_type_next: bool,
    touch_pointer_mode: TouchPointerMode,
    quick_type_text: String,
    sticky_ctrl: bool,
    sticky_shift: bool,
    sticky_alt: bool,

    // Remote Ubuntu lock screen state
    remote_locked: bool,
    lock_message: String,
    ubuntu_password: String,
    unlock_in_progress: bool,
    unlock_feedback: Option<(bool, String)>,

    // Feature #3: Multi-profile & Auto-Reconnect
    profile_name_draft: String,
    was_authenticated_once: bool,
    reconnect_attempt: u32,
    next_reconnect_at: Option<Instant>,

    // Feature #1: 2-Way Clipboard Sync
    show_clipboard_panel: bool,
    clipboard_editor_text: String,
    last_synced_clipboard: String,
    #[allow(dead_code)]
    last_clipboard_poll: Instant,
    clipboard_notice: Option<String>,

    // Feature #2: 2-Way File Transfer Manager
    show_file_panel: bool,
    file_tab: FilePanelTab,
    remote_dir: String,
    remote_parent: Option<String>,
    remote_entries: Vec<FileEntry>,
    remote_list_error: Option<String>,
    remote_list_loading: bool,
    local_dir: PathBuf,
    local_path_input: String,
    local_entries: Vec<FileEntry>,
    local_list_error: Option<String>,
    next_transfer_id: u64,
    transfers: Vec<TransferStatus>,

    // Tailscale peer discovery state (async background refresh)
    tailscale_status: Arc<Mutex<Option<TailscaleStatus>>>,
    tailscale_loading: Arc<Mutex<bool>>,
    tailscale_port: u16,
    tailscale_use_serve_https: bool,
    tailscale_initial_queried: bool,
}

impl CfrdApp {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        Self::new_with_hooks(cc, PlatformHooks::default())
    }

    pub fn new_with_hooks(cc: &eframe::CreationContext<'_>, hooks: PlatformHooks) -> Self {
        // Prevent egui from hijacking Ctrl++ / Ctrl+- / Ctrl+0 so zoom shortcuts pass to Ubuntu.
        cc.egui_ctx.options_mut(|o| {
            o.zoom_with_keyboard = false;
        });

        let rt = tokio::runtime::Builder::new_multi_thread()
            .enable_all()
            .build()
            .expect("Failed to create Tokio runtime");

        let (event_tx, event_rx) = mpsc::unbounded_channel();
        let profile = ClientProfile::load_with_dir(hooks.config_dir.clone());
        let show_cf_access = !profile.cf_access_client_id.trim().is_empty();
        let profile_name_draft = profile.active_profile_name();
        let initial_local_dir = resolve_default_local_dir(hooks.config_dir.as_deref());
        let local_path_input = initial_local_dir.to_string_lossy().to_string();

        let mut app = Self {
            rt,
            profile,
            password: String::new(),
            show_password: false,
            cf_access_client_secret: String::new(),
            show_cf_access,
            state: ConnectionState::Disconnected,
            status_message: None,
            is_error: false,
            cmd_tx: None,
            event_rx,
            event_tx,
            frame_queue: Arc::new(Mutex::new(Vec::new())),
            texture: None,
            frame_size: (0, 0),
            rtt_ms: None,
            fps_counter: 0,
            bytes_counter: 0,
            stats_window_start: Instant::now(),
            current_fps: 0.0,
            current_kbps: 0.0,
            fullscreen: false,
            was_focused: true,
            input_translator: InputTranslator::default(),
            view_zoom: 1.0,
            view_pan: egui::Vec2::ZERO,
            touch_fx: None,
            long_press_charge: None,
            hooks,
            frame_text_edit_focused: false,
            was_text_edit_focused: false,
            show_touch_bar: cfg!(target_os = "android"),
            show_quick_type: false,
            focus_quick_type_next: false,
            touch_pointer_mode: TouchPointerMode::LeftClick,
            quick_type_text: String::new(),
            sticky_ctrl: false,
            sticky_shift: false,
            sticky_alt: false,
            remote_locked: false,
            lock_message: String::new(),
            ubuntu_password: String::new(),
            unlock_in_progress: false,
            unlock_feedback: None,
            profile_name_draft,
            was_authenticated_once: false,
            reconnect_attempt: 0,
            next_reconnect_at: None,
            show_clipboard_panel: false,
            clipboard_editor_text: String::new(),
            last_synced_clipboard: String::new(),
            last_clipboard_poll: Instant::now(),
            clipboard_notice: None,
            show_file_panel: false,
            file_tab: FilePanelTab::RemoteUbuntu,
            remote_dir: String::new(),
            remote_parent: None,
            remote_entries: Vec::new(),
            remote_list_error: None,
            remote_list_loading: false,
            local_dir: initial_local_dir,
            local_path_input,
            local_entries: Vec::new(),
            local_list_error: None,
            next_transfer_id: 1,
            transfers: Vec::new(),
            tailscale_status: Arc::new(Mutex::new(None)),
            tailscale_loading: Arc::new(Mutex::new(false)),
            tailscale_port: 8443,
            tailscale_use_serve_https: false,
            tailscale_initial_queried: false,
        };
        app.refresh_local_dir();
        app
    }

    fn refresh_tailscale_peers(&mut self, ctx: &egui::Context) {
        if let Ok(mut loading) = self.tailscale_loading.lock() {
            if *loading {
                return;
            }
            *loading = true;
        }
        let status_slot = self.tailscale_status.clone();
        let loading_slot = self.tailscale_loading.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn_blocking(move || {
            let status = query_local_tailscale_status();
            if let Ok(mut s) = status_slot.lock() {
                *s = Some(status);
            }
            if let Ok(mut l) = loading_slot.lock() {
                *l = false;
            }
            repaint_ctx.request_repaint();
        });
    }

    fn connect(&mut self, ctx: &egui::Context) {
        if self.profile.server_url.trim().is_empty() {
            self.status_message = Some(match self.profile.connection_mode {
                ConnectionMode::Cloudflare => {
                    "Masukkan URL Cloudflare Tunnel terlebih dahulu.".into()
                }
                ConnectionMode::Tailscale => {
                    "Masukkan IP Tailscale (100.x.y.z) atau pilih peer terlebih dahulu.".into()
                }
            });
            self.is_error = true;
            return;
        }
        if self.password.is_empty() {
            self.status_message = Some("Masukkan Password server terlebih dahulu.".into());
            self.is_error = true;
            return;
        }

        self.profile.save();
        self.status_message = None;
        self.is_error = false;
        self.texture = None;
        self.rtt_ms = None;
        self.current_fps = 0.0;
        self.current_kbps = 0.0;
        self.remote_locked = false;
        self.lock_message.clear();
        self.ubuntu_password.clear();
        self.unlock_in_progress = false;
        self.unlock_feedback = None;
        self.view_zoom = 1.0;
        self.view_pan = egui::Vec2::ZERO;
        self.show_quick_type = false;
        self.next_reconnect_at = None;
        self.input_translator.reset();

        let params = ConnectParams {
            server_url: self.profile.server_url.clone(),
            password: self.password.clone(),
            cf_access_client_id: self.profile.cf_access_client_id.clone(),
            cf_access_client_secret: self.cf_access_client_secret.clone(),
            initial_settings: self.profile.stream_settings(),
        };

        if let Ok(mut q) = self.frame_queue.lock() {
            q.clear();
        }

        let tx = spawn_network_session(
            self.rt.handle(),
            params,
            self.event_tx.clone(),
            self.frame_queue.clone(),
            ctx.clone(),
        );
        self.cmd_tx = Some(tx);
        self.state = ConnectionState::Connecting(self.profile.server_url.clone());
    }

    fn disconnect(&mut self) {
        self.was_authenticated_once = false;
        self.reconnect_attempt = 0;
        self.next_reconnect_at = None;
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(NetworkCommand::Disconnect);
        }
        self.state = ConnectionState::Disconnected;
        self.texture = None;
        self.remote_locked = false;
        self.ubuntu_password.clear();
        self.unlock_in_progress = false;
        self.unlock_feedback = None;
        self.view_zoom = 1.0;
        self.view_pan = egui::Vec2::ZERO;
        self.show_quick_type = false;
        self.show_clipboard_panel = false;
        self.show_file_panel = false;
        self.input_translator.reset();
    }

    fn request_remote_dir(&mut self, path: &str) {
        if let Some(tx) = &self.cmd_tx {
            self.remote_list_loading = true;
            self.remote_list_error = None;
            let _ = tx.send(NetworkCommand::FileList(path.to_string()));
        }
    }

    fn refresh_local_dir(&mut self) {
        self.local_path_input = self.local_dir.to_string_lossy().to_string();
        match std::fs::read_dir(&self.local_dir) {
            Ok(rd) => {
                let mut entries = Vec::new();
                for entry in rd.flatten() {
                    let name = entry.file_name().to_string_lossy().to_string();
                    let meta = entry.metadata().ok();
                    let is_dir = meta.as_ref().map(|m| m.is_dir()).unwrap_or(false);
                    let size = if is_dir {
                        0
                    } else {
                        meta.as_ref().map(|m| m.len()).unwrap_or(0)
                    };
                    entries.push(FileEntry { name, is_dir, size });
                    if entries.len() >= 1000 {
                        break;
                    }
                }
                entries.sort_by(|a, b| {
                    b.is_dir
                        .cmp(&a.is_dir)
                        .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
                });
                self.local_entries = entries;
                self.local_list_error = None;
            }
            Err(err) => {
                self.local_entries.clear();
                self.local_list_error = Some(format!("Gagal membaca folder lokal: {err}"));
            }
        }
    }

    fn start_upload_file(&mut self, local_path: PathBuf) {
        let Some(tx) = &self.cmd_tx else {
            return;
        };
        let file_name = local_path
            .file_name()
            .map(|s| s.to_string_lossy().to_string())
            .unwrap_or_else(|| "upload.bin".to_string());
        let total = std::fs::metadata(&local_path).map(|m| m.len()).unwrap_or(0);
        let id = self.next_transfer_id;
        self.next_transfer_id += 1;

        let remote_dir = if self.remote_dir.trim().is_empty() {
            "~/Downloads".to_string()
        } else {
            self.remote_dir.clone()
        };

        self.transfers.insert(
            0,
            TransferStatus {
                transfer_id: id,
                is_upload: true,
                file_name,
                transferred: 0,
                total,
                done: false,
                saved_path: None,
                error: None,
            },
        );
        self.transfers.truncate(12);

        let _ = tx.send(NetworkCommand::UploadFile {
            transfer_id: id,
            local_path,
            remote_dir,
        });
    }

    fn start_download_file(&mut self, remote_path: String, file_name: String, total: u64) {
        let Some(tx) = &self.cmd_tx else {
            return;
        };
        let id = self.next_transfer_id;
        self.next_transfer_id += 1;
        let dest_dir = resolve_default_download_dir(self.hooks.config_dir.as_deref());

        self.transfers.insert(
            0,
            TransferStatus {
                transfer_id: id,
                is_upload: false,
                file_name,
                transferred: 0,
                total,
                done: false,
                saved_path: None,
                error: None,
            },
        );
        self.transfers.truncate(12);

        let _ = tx.send(NetworkCommand::DownloadFile {
            transfer_id: id,
            remote_path,
            local_dest_dir: dest_dir,
        });
    }

    fn push_local_clipboard_to_ubuntu(&mut self, force: bool) {
        let Some(tx) = &self.cmd_tx else {
            return;
        };
        if let Some(local_text) = clipboard::get_local_text() {
            if force || local_text != self.last_synced_clipboard {
                self.last_synced_clipboard = local_text.clone();
                self.clipboard_editor_text = local_text.clone();
                let _ = tx.send(NetworkCommand::ClipboardSet(local_text));
            }
        }
    }

    fn base_fit_size(&self, avail: egui::Vec2, tex_size: egui::Vec2) -> egui::Vec2 {
        if self.profile.fit_to_window || cfg!(target_os = "android") {
            let scale = (avail.x / tex_size.x.max(1.0))
                .min(avail.y / tex_size.y.max(1.0))
                .max(0.05);
            tex_size * scale
        } else {
            tex_size
        }
    }

    fn clamp_pan(&mut self, avail: egui::Vec2, draw_size: egui::Vec2) {
        let max_x = ((draw_size.x - avail.x) * 0.5).max(0.0);
        let max_y = ((draw_size.y - avail.y) * 0.5).max(0.0);
        self.view_pan.x = self.view_pan.x.clamp(-max_x, max_x);
        self.view_pan.y = self.view_pan.y.clamp(-max_y, max_y);
    }

    fn apply_zoom_pan(
        &mut self,
        viewport_rect: egui::Rect,
        tex_size: egui::Vec2,
        zoom_delta: f32,
        pivot: Option<egui::Pos2>,
        pan_delta: egui::Vec2,
    ) {
        let avail = viewport_rect.size();
        let base_size = self.base_fit_size(avail, tex_size);
        let old_zoom = self.view_zoom;
        let new_zoom = (old_zoom * zoom_delta).clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM);

        if (new_zoom - old_zoom).abs() > 0.0005 {
            let pivot = pivot.unwrap_or_else(|| viewport_rect.center());
            let old_draw = base_size * old_zoom;
            let old_origin = viewport_rect.center() - old_draw * 0.5 + self.view_pan;
            let u = (pivot.x - old_origin.x) / old_draw.x.max(1.0);
            let v = (pivot.y - old_origin.y) / old_draw.y.max(1.0);

            let new_draw = base_size * new_zoom;
            let new_origin = pivot + pan_delta - egui::vec2(u * new_draw.x, v * new_draw.y);
            self.view_zoom = new_zoom;
            self.view_pan = new_origin - (viewport_rect.center() - new_draw * 0.5);
            self.clamp_pan(avail, new_draw);
        } else if pan_delta != egui::Vec2::ZERO {
            let draw = base_size * self.view_zoom;
            self.view_pan += pan_delta;
            self.clamp_pan(avail, draw);
        }
    }

    fn adjust_zoom_step(&mut self, factor: f32) {
        self.view_zoom = (self.view_zoom * factor).clamp(MIN_VIEW_ZOOM, MAX_VIEW_ZOOM);
        if self.view_zoom <= 1.001 {
            self.view_zoom = 1.0;
            self.view_pan = egui::Vec2::ZERO;
        }
    }

    fn send_settings(&self) {
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(NetworkCommand::UpdateSettings(self.profile.stream_settings()));
        }
    }

    fn send_shortcut(&self, keys: &[KeyCode]) {
        if let Some(tx) = &self.cmd_tx {
            for ev in InputTranslator::make_shortcut_events(keys) {
                let _ = tx.send(NetworkCommand::Input(ev));
            }
        }
    }

    fn send_key_with_sticky(&mut self, key: KeyCode) {
        let mut combo = Vec::with_capacity(4);
        if self.sticky_ctrl {
            combo.push(KeyCode::ControlLeft);
        }
        if self.sticky_shift {
            combo.push(KeyCode::ShiftLeft);
        }
        if self.sticky_alt {
            combo.push(KeyCode::AltLeft);
        }
        combo.push(key);
        self.send_shortcut(&combo);
        self.sticky_ctrl = false;
        self.sticky_shift = false;
        self.sticky_alt = false;
    }

    fn send_quick_text(&mut self, append_enter: bool) {
        let text = std::mem::take(&mut self.quick_type_text);
        if text.is_empty() && !append_enter {
            return;
        }
        if let Some(tx) = &self.cmd_tx {
            if self.sticky_ctrl {
                let _ = tx.send(NetworkCommand::Input(InputEvent::Key {
                    code: KeyCode::ControlLeft,
                    pressed: true,
                }));
            }
            if self.sticky_alt {
                let _ = tx.send(NetworkCommand::Input(InputEvent::Key {
                    code: KeyCode::AltLeft,
                    pressed: true,
                }));
            }
            for ev in InputTranslator::text_to_input_events(&text) {
                let _ = tx.send(NetworkCommand::Input(ev));
            }
            if append_enter {
                for ev in InputTranslator::make_shortcut_events(&[KeyCode::Enter]) {
                    let _ = tx.send(NetworkCommand::Input(ev));
                }
            }
            if self.sticky_alt {
                let _ = tx.send(NetworkCommand::Input(InputEvent::Key {
                    code: KeyCode::AltLeft,
                    pressed: false,
                }));
                self.sticky_alt = false;
            }
            if self.sticky_ctrl {
                let _ = tx.send(NetworkCommand::Input(InputEvent::Key {
                    code: KeyCode::ControlLeft,
                    pressed: false,
                }));
                self.sticky_ctrl = false;
            }
        }
    }

    fn sync_platform_keyboard(&mut self) {
        // ONLY open Android soft keyboard when an actual TextEdit widget has focus!
        // Never use `ctx.wants_keyboard_input()` because focusing the remote canvas would
        // cause the soft keyboard to pop up and down endlessly.
        if self.frame_text_edit_focused != self.was_text_edit_focused {
            self.was_text_edit_focused = self.frame_text_edit_focused;
            if let Some(cb) = &self.hooks.set_soft_keyboard {
                cb(self.frame_text_edit_focused);
            }
        }
    }

    fn apply_safe_area_panels(&self, ctx: &egui::Context) {
        let Some(get_insets) = &self.hooks.get_safe_insets else {
            return;
        };
        let ppp = ctx.pixels_per_point().max(0.5);
        let [left_px, top_px, right_px, bottom_px] = get_insets();
        let left = (left_px / ppp).clamp(0.0, 120.0).ceil();
        let top = (top_px / ppp).clamp(0.0, 120.0).ceil();
        let right = (right_px / ppp).clamp(0.0, 120.0).ceil();
        let bottom = (bottom_px / ppp).clamp(0.0, 120.0).ceil();
        let bg = egui::Frame::none().fill(egui::Color32::from_rgb(12, 14, 18));

        if top > 0.5 {
            egui::TopBottomPanel::top("cfrd_safe_top")
                .frame(bg)
                .exact_height(top)
                .show(ctx, |_| {});
        }
        if bottom > 0.5 {
            egui::TopBottomPanel::bottom("cfrd_safe_bottom")
                .frame(bg)
                .exact_height(bottom)
                .show(ctx, |_| {});
        }
        if left > 0.5 {
            egui::SidePanel::left("cfrd_safe_left")
                .frame(bg)
                .resizable(false)
                .exact_width(left)
                .show(ctx, |_| {});
        }
        if right > 0.5 {
            egui::SidePanel::right("cfrd_safe_right")
                .frame(bg)
                .resizable(false)
                .exact_width(right)
                .show(ctx, |_| {});
        }
    }

    fn poll_network_events(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.event_rx.try_recv() {
            match ev {
                NetworkEvent::Connecting(url) => {
                    self.state = ConnectionState::Connecting(url);
                }
                NetworkEvent::Connected {
                    hostname,
                    display_backend,
                    width,
                    height,
                } => {
                    self.state = ConnectionState::Connected {
                        hostname,
                        display_backend,
                    };
                    self.frame_size = (width as usize, height as usize);
                    self.status_message = None;
                    self.is_error = false;
                    self.was_authenticated_once = true;
                    self.reconnect_attempt = 0;
                    self.next_reconnect_at = None;
                    self.stats_window_start = Instant::now();
                    self.fps_counter = 0;
                    self.bytes_counter = 0;
                    if self.profile.auto_clipboard_sync {
                        self.push_local_clipboard_to_ubuntu(false);
                    }
                }
                NetworkEvent::FrameReady { compressed_bytes } => {
                    self.fps_counter += 1;
                    self.bytes_counter += compressed_bytes;
                }
                NetworkEvent::SessionState { locked, message } => {
                    self.remote_locked = locked;
                    self.lock_message = message;
                    if !locked {
                        self.ubuntu_password.clear();
                        self.unlock_in_progress = false;
                        self.unlock_feedback = None;
                    } else {
                        self.input_translator.reset();
                    }
                }
                NetworkEvent::UnlockResult { ok, message } => {
                    self.unlock_in_progress = false;
                    if ok {
                        self.ubuntu_password.clear();
                    }
                    self.unlock_feedback = Some((ok, message));
                }
                NetworkEvent::ClipboardReceived(text) => {
                    self.last_synced_clipboard = text.clone();
                    self.clipboard_editor_text = text.clone();
                    if self.profile.auto_clipboard_sync {
                        let _ = clipboard::set_local_text(&text);
                        ctx.copy_text(text);
                    }
                    self.clipboard_notice = Some("Clipboard diperbarui dari Ubuntu.".into());
                }
                NetworkEvent::FileList {
                    path,
                    parent_path,
                    entries,
                    error,
                } => {
                    self.remote_dir = path;
                    self.remote_parent = parent_path;
                    self.remote_entries = entries;
                    self.remote_list_error = error;
                    self.remote_list_loading = false;
                }
                NetworkEvent::TransferProgress {
                    transfer_id,
                    is_upload,
                    file_name,
                    transferred,
                    total,
                    done,
                    saved_path,
                    error,
                } => {
                    if let Some(item) = self
                        .transfers
                        .iter_mut()
                        .find(|t| t.transfer_id == transfer_id)
                    {
                        item.transferred = transferred;
                        if total > 0 {
                            item.total = total;
                        }
                        item.done = done;
                        item.saved_path = saved_path;
                        item.error = error;
                    } else {
                        self.transfers.insert(
                            0,
                            TransferStatus {
                                transfer_id,
                                is_upload,
                                file_name,
                                transferred,
                                total,
                                done,
                                saved_path,
                                error,
                            },
                        );
                        self.transfers.truncate(12);
                    }
                    if is_upload && done && self.show_file_panel && !self.remote_dir.is_empty() {
                        let dir = self.remote_dir.clone();
                        self.request_remote_dir(&dir);
                    }
                }
                NetworkEvent::RttMs(ms) => {
                    self.rtt_ms = Some(ms);
                }
                NetworkEvent::Notice(msg) => {
                    self.status_message = Some(msg);
                    self.is_error = false;
                }
                NetworkEvent::Disconnected {
                    reason,
                    auth_rejected,
                    user_requested,
                } => {
                    self.cmd_tx = None;
                    self.state = ConnectionState::Disconnected;
                    self.texture = None;
                    if let Ok(mut q) = self.frame_queue.lock() {
                        q.clear();
                    }
                    self.input_translator.reset();
                    self.is_error = !user_requested;
                    self.status_message = Some(reason);

                    if user_requested || auth_rejected {
                        self.was_authenticated_once = false;
                        self.reconnect_attempt = 0;
                        self.next_reconnect_at = None;
                    } else if self.was_authenticated_once
                        && self.profile.auto_reconnect
                        && !self.password.is_empty()
                    {
                        self.reconnect_attempt = self.reconnect_attempt.saturating_add(1);
                        let backoff_secs = match self.reconnect_attempt {
                            1 => 2,
                            2 => 4,
                            3 => 6,
                            4 => 10,
                            _ => 15,
                        };
                        self.next_reconnect_at =
                            Some(Instant::now() + Duration::from_secs(backoff_secs));
                    }
                }
            }
        }

        // Apply pending full or GPU-partial tile updates (set_partial avoids 8.3 MB full uploads!)
        let updates: Vec<FrameUpdate> = self
            .frame_queue
            .lock()
            .map(|mut q| std::mem::take(&mut *q))
            .unwrap_or_default();

        for upd in updates {
            match upd {
                FrameUpdate::Full(image) => {
                    self.frame_size = (image.size[0], image.size[1]);
                    match &mut self.texture {
                        Some(handle) if handle.size() == image.size => {
                            handle.set(image, egui::TextureOptions::LINEAR);
                        }
                        _ => {
                            self.texture = Some(ctx.load_texture(
                                "remote_desktop_frame",
                                image,
                                egui::TextureOptions::LINEAR,
                            ));
                        }
                    }
                }
                FrameUpdate::Partial {
                    screen_size,
                    patches,
                } => {
                    let need_alloc = match &self.texture {
                        Some(handle) => handle.size() != screen_size,
                        None => true,
                    };
                    if need_alloc {
                        let blank = egui::ColorImage::new(
                            screen_size,
                            egui::Color32::from_rgb(16, 18, 22),
                        );
                        self.texture = Some(ctx.load_texture(
                            "remote_desktop_frame",
                            blank,
                            egui::TextureOptions::LINEAR,
                        ));
                    }
                    self.frame_size = (screen_size[0], screen_size[1]);
                    if let Some(handle) = &mut self.texture {
                        for (pos, tile_img) in patches {
                            handle.set_partial(pos, tile_img, egui::TextureOptions::LINEAR);
                        }
                    }
                }
            }
        }

        let elapsed = self.stats_window_start.elapsed();
        if elapsed >= Duration::from_secs(1) {
            let secs = elapsed.as_secs_f32().max(0.001);
            self.current_fps = self.fps_counter as f32 / secs;
            self.current_kbps = (self.bytes_counter as f32 / 1024.0) / secs;
            self.fps_counter = 0;
            self.bytes_counter = 0;
            self.stats_window_start = Instant::now();
        }
    }

    fn render_login_screen(&mut self, ctx: &egui::Context) {
        let client_platform = if cfg!(target_os = "android") {
            "Android Client"
        } else if cfg!(target_os = "linux") {
            "Ubuntu / Linux Client"
        } else if cfg!(target_os = "macos") {
            "macOS Client"
        } else {
            "Windows Client"
        };

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let top_pad = if cfg!(target_os = "android") { 16.0 } else { 36.0 };
                ui.vertical_centered(|ui| {
                    ui.add_space(top_pad);
                    ui.heading(
                        egui::RichText::new("CFRD — Cloudflare & Tailscale Remote Desktop")
                            .size(if cfg!(target_os = "android") { 19.0 } else { 25.0 })
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "{client_platform} v{}  •  Cloudflare Tunnel (WSS) & Tailscale WireGuard P2P",
                            env!("CARGO_PKG_VERSION")
                        ))
                        .color(egui::Color32::GRAY),
                    );
                    ui.add_space(18.0);
                });

                let card_width = 520.0_f32.min((ui.available_width() - 24.0).max(260.0));
                ui.vertical_centered(|ui| {
                    egui::Frame::group(ui.style())
                        .inner_margin(egui::Margin::same(18.0))
                        .rounding(egui::Rounding::same(8.0))
                        .show(ui, |ui| {
                            ui.set_width(card_width);
                            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                let is_connecting =
                                    matches!(self.state, ConnectionState::Connecting(_));

                                // Multi-profile selector (Feature #3)
                                ui.label(egui::RichText::new("Profil Server Tersimpan").strong());
                                ui.horizontal_wrapped(|ui| {
                                    let selected_label = self.profile.active_profile_name();
                                    let mut pick_id: Option<String> = None;
                                    egui::ComboBox::from_id_salt("saved_profile_select")
                                        .width((card_width - 135.0).max(150.0))
                                        .selected_text(selected_label)
                                        .show_ui(ui, |ui| {
                                            for prof in &self.profile.saved_profiles {
                                                let active = self.profile.active_profile_id.as_deref()
                                                    == Some(prof.id.as_str());
                                                if ui
                                                    .selectable_label(
                                                        active,
                                                        format!("{} ({})", prof.name, prof.server_url),
                                                    )
                                                    .clicked()
                                                {
                                                    pick_id = Some(prof.id.clone());
                                                }
                                            }
                                        });
                                    if let Some(id) = pick_id {
                                        self.profile.select_profile(&id);
                                        self.profile_name_draft = self.profile.active_profile_name();
                                        self.show_cf_access =
                                            !self.profile.cf_access_client_id.trim().is_empty();
                                    }

                                    if ui
                                        .add_enabled(!is_connecting, egui::Button::new("+ Baru"))
                                        .clicked()
                                    {
                                        self.profile.create_blank_profile();
                                        self.profile_name_draft = "Server Baru".to_string();
                                        self.show_cf_access = false;
                                    }

                                    if ui
                                        .add_enabled(
                                            !is_connecting
                                                && self.profile.saved_profiles.len() > 1
                                                && self.profile.active_profile_id.is_some(),
                                            egui::Button::new("Hapus"),
                                        )
                                        .clicked()
                                    {
                                        self.profile.delete_active_profile();
                                        self.profile_name_draft = self.profile.active_profile_name();
                                    }
                                });

                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    let name_resp = ui.add_enabled(
                                        !is_connecting,
                                        egui::TextEdit::singleline(&mut self.profile_name_draft)
                                            .desired_width((card_width - 108.0).max(120.0))
                                            .hint_text("Nama profil (misal: PC Kantor)"),
                                    );
                                    self.frame_text_edit_focused |= name_resp.has_focus();
                                    if ui
                                        .add_enabled(
                                            !is_connecting
                                                && !self.profile.server_url.trim().is_empty(),
                                            egui::Button::new("Simpan Profil"),
                                        )
                                        .clicked()
                                    {
                                        let draft = self.profile_name_draft.clone();
                                        self.profile.save_current_as_profile(&draft);
                                        self.profile_name_draft = self.profile.active_profile_name();
                                        self.status_message = Some(format!(
                                            "Profil '{}' tersimpan.",
                                            self.profile_name_draft
                                        ));
                                        self.is_error = false;
                                    }
                                });

                                ui.add_space(10.0);
                                ui.label(egui::RichText::new("Jalur Koneksi (Transport)").strong());
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_enabled_ui(!is_connecting, |ui| {
                                        if ui
                                            .selectable_value(
                                                &mut self.profile.connection_mode,
                                                ConnectionMode::Cloudflare,
                                                "Cloudflare Tunnel (WSS)",
                                            )
                                            .changed()
                                        {
                                            self.profile.save();
                                        }
                                        if ui
                                            .selectable_value(
                                                &mut self.profile.connection_mode,
                                                ConnectionMode::Tailscale,
                                                "Tailscale (Direct P2P)",
                                            )
                                            .changed()
                                        {
                                            self.profile.save();
                                            self.show_cf_access = false;
                                            if !self.tailscale_initial_queried {
                                                self.tailscale_initial_queried = true;
                                                self.refresh_tailscale_peers(ctx);
                                            }
                                        }
                                    });
                                });

                                if self.profile.connection_mode == ConnectionMode::Tailscale {
                                    if !self.tailscale_initial_queried {
                                        self.tailscale_initial_queried = true;
                                        self.refresh_tailscale_peers(ctx);
                                    }
                                    ui.add_space(6.0);
                                    egui::Frame::group(ui.style())
                                        .fill(egui::Color32::from_rgb(24, 30, 42))
                                        .inner_margin(egui::Margin::same(10.0))
                                        .rounding(egui::Rounding::same(6.0))
                                        .show(ui, |ui| {
                                            let is_loading = self
                                                .tailscale_loading
                                                .lock()
                                                .map(|g| *g)
                                                .unwrap_or(false);
                                            let ts_snapshot = self
                                                .tailscale_status
                                                .lock()
                                                .ok()
                                                .and_then(|g| g.clone());

                                            ui.horizontal_wrapped(|ui| {
                                                if let Some(st) = &ts_snapshot {
                                                    if st.running {
                                                        let ip = st
                                                            .self_ip
                                                            .as_deref()
                                                            .unwrap_or("100.x.x.x");
                                                        ui.label(
                                                            egui::RichText::new(format!(
                                                                "● Tailscale Aktif ({ip})"
                                                            ))
                                                            .color(egui::Color32::from_rgb(
                                                                76, 217, 100,
                                                            ))
                                                            .strong(),
                                                        );
                                                    } else {
                                                        ui.label(
                                                            egui::RichText::new(
                                                                "○ Tailscale Lokal Tidak Aktif",
                                                            )
                                                            .color(egui::Color32::from_rgb(
                                                                240, 175, 70,
                                                            ))
                                                            .strong(),
                                                        );
                                                    }
                                                } else {
                                                    ui.label("Memeriksa status Tailscale...");
                                                }

                                                if is_loading {
                                                    ui.spinner();
                                                } else if ui
                                                    .add_enabled(
                                                        !is_connecting,
                                                        egui::Button::new("Refresh Peer"),
                                                    )
                                                    .clicked()
                                                {
                                                    self.refresh_tailscale_peers(ctx);
                                                }
                                            });

                                            ui.horizontal_wrapped(|ui| {
                                                ui.label("Port:");
                                                ui.add_enabled(
                                                    !is_connecting && !self.tailscale_use_serve_https,
                                                    egui::DragValue::new(&mut self.tailscale_port)
                                                        .range(1..=65535)
                                                        .speed(1.0),
                                                );
                                                ui.checkbox(
                                                    &mut self.tailscale_use_serve_https,
                                                    "Tailscale Serve (HTTPS/WSS)",
                                                );
                                            });

                                            if let Some(st) = &ts_snapshot {
                                                if let Some(err) = &st.error {
                                                    ui.label(
                                                        egui::RichText::new(err)
                                                            .small()
                                                            .color(egui::Color32::GRAY),
                                                    );
                                                }
                                                if !st.peers.is_empty() {
                                                    ui.add_space(4.0);
                                                    ui.label(
                                                        egui::RichText::new(
                                                            "Klik perangkat Tailscale untuk mengisi URL:",
                                                        )
                                                        .small()
                                                        .color(egui::Color32::GRAY),
                                                    );
                                                    egui::ScrollArea::vertical()
                                                        .id_salt("tailscale_peers_scroll")
                                                        .max_height(130.0)
                                                        .show(ui, |ui| {
                                                            for peer in &st.peers {
                                                                let dot = if peer.online {
                                                                    "●"
                                                                } else {
                                                                    "○"
                                                                };
                                                                let label = format!(
                                                                    "{dot} {}  ({})  [{}]",
                                                                    peer.hostname,
                                                                    peer.ipv4,
                                                                    peer.os
                                                                );
                                                                let color = if peer.online {
                                                                    egui::Color32::from_rgb(
                                                                        225, 240, 255,
                                                                    )
                                                                } else {
                                                                    egui::Color32::GRAY
                                                                };
                                                                if ui
                                                                    .add_enabled(
                                                                        !is_connecting,
                                                                        egui::Button::new(
                                                                            egui::RichText::new(
                                                                                label,
                                                                            )
                                                                            .color(color),
                                                                        )
                                                                        .min_size(egui::vec2(
                                                                            ui.available_width(),
                                                                            24.0,
                                                                        )),
                                                                    )
                                                                    .clicked()
                                                                {
                                                                    self.profile.server_url =
                                                                        build_peer_ws_url(
                                                                            peer,
                                                                            self.tailscale_port,
                                                                            self.tailscale_use_serve_https,
                                                                        );
                                                                    self.profile_name_draft =
                                                                        format!(
                                                                            "TS: {}",
                                                                            peer.hostname
                                                                        );
                                                                }
                                                            }
                                                        });
                                                }
                                            }
                                        });
                                }

                                ui.add_space(10.0);
                                let (url_label, url_hint) = match self.profile.connection_mode {
                                    ConnectionMode::Cloudflare => (
                                        "Server URL (Cloudflare Tunnel)",
                                        "https://remote.example.com",
                                    ),
                                    ConnectionMode::Tailscale => (
                                        "Alamat Server Tailscale (IP 100.x.y.z / MagicDNS)",
                                        "100.x.y.z atau nama-pc.tailxxxx.ts.net",
                                    ),
                                };
                                ui.label(egui::RichText::new(url_label).strong());
                                let url_resp = ui.add_enabled(
                                    !is_connecting,
                                    egui::TextEdit::singleline(&mut self.profile.server_url)
                                        .desired_width(f32::INFINITY)
                                        .hint_text(url_hint),
                                );
                                self.frame_text_edit_focused |= url_resp.has_focus();

                                ui.add_space(12.0);
                                ui.label(egui::RichText::new("Password Server").strong());
                                ui.horizontal(|ui| {
                                    let resp = ui.add_enabled(
                                        !is_connecting,
                                        egui::TextEdit::singleline(&mut self.password)
                                            .password(!self.show_password)
                                            .desired_width((card_width - 96.0).max(120.0))
                                            .hint_text("Masukkan password dari terminal Ubuntu"),
                                    );
                                    self.frame_text_edit_focused |= resp.has_focus();
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        && !is_connecting
                                    {
                                        self.connect(ctx);
                                    }
                                    if ui
                                        .button(if self.show_password { "Sembunyi" } else { "Lihat" })
                                        .clicked()
                                    {
                                        self.show_password = !self.show_password;
                                    }
                                });

                                ui.add_space(12.0);
                                ui.label(egui::RichText::new("Codec Video").strong());
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_enabled_ui(!is_connecting, |ui| {
                                        ui.selectable_value(
                                            &mut self.profile.codec,
                                            VideoCodec::H264,
                                            "H.264 Video (Paling Lancar)",
                                        );
                                        ui.selectable_value(
                                            &mut self.profile.codec,
                                            VideoCodec::DeltaTiles,
                                            "Delta Tiles (Teks Tajam)",
                                        );
                                        ui.selectable_value(
                                            &mut self.profile.codec,
                                            VideoCodec::Mjpeg,
                                            "MJPEG",
                                        );
                                    });
                                });
                                let codec_hint = match self.profile.codec {
                                    VideoCodec::H264 => "Opsi 1: Streaming video H.264 hemat bandwidth (~1-4 Mbps), ideal lewat Cloudflare Tunnel.",
                                    VideoCodec::DeltaTiles => "Opsi 2: Hanya mengirim kotak layar yang berubah (sangat tajam untuk teks/kantor).",
                                    VideoCodec::Mjpeg => "Mode klasik full-frame JPEG.",
                                };
                                ui.label(
                                    egui::RichText::new(codec_hint)
                                        .small()
                                        .color(egui::Color32::GRAY),
                                );

                                ui.add_space(10.0);
                                ui.collapsing("Pengaturan Streaming (Kualitas / FPS / Skala)", |ui| {
                                    ui.add(
                                        egui::Slider::new(&mut self.profile.quality, 25..=95)
                                            .text("Kualitas / Bitrate"),
                                    );
                                    ui.add(
                                        egui::Slider::new(&mut self.profile.max_fps, 5..=60)
                                            .text("Target FPS"),
                                    );
                                    ui.horizontal(|ui| {
                                        ui.label("Skala Resolusi:");
                                        for pct in [50u8, 75, 100] {
                                            ui.selectable_value(
                                                &mut self.profile.scale_percent,
                                                pct,
                                                format!("{pct}%"),
                                            );
                                        }
                                    });
                                });

                                if self.profile.connection_mode == ConnectionMode::Cloudflare {
                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut self.show_cf_access,
                                        "Gunakan Cloudflare Access Service Token (opsional)",
                                    );
                                    if self.show_cf_access {
                                        ui.add_space(4.0);
                                        ui.label("CF-Access-Client-Id");
                                        let id_resp = ui.add(
                                            egui::TextEdit::singleline(
                                                &mut self.profile.cf_access_client_id,
                                            )
                                            .desired_width(f32::INFINITY),
                                        );
                                        self.frame_text_edit_focused |= id_resp.has_focus();
                                        ui.label("CF-Access-Client-Secret");
                                        let sec_resp = ui.add(
                                            egui::TextEdit::singleline(
                                                &mut self.cf_access_client_secret,
                                            )
                                            .password(true)
                                            .desired_width(f32::INFINITY),
                                        );
                                        self.frame_text_edit_focused |= sec_resp.has_focus();
                                    }
                                }

                                ui.add_space(6.0);
                                if ui
                                    .checkbox(
                                        &mut self.profile.auto_reconnect,
                                        "Auto-Reconnect otomatis saat koneksi terputus",
                                    )
                                    .changed()
                                {
                                    self.profile.save();
                                }
                                #[cfg(not(target_os = "android"))]
                                if ui
                                    .checkbox(
                                        &mut self.profile.auto_clipboard_sync,
                                        "Sinkronisasi Clipboard 2-arah otomatis",
                                    )
                                    .changed()
                                {
                                    self.profile.save();
                                }

                                ui.add_space(12.0);
                                if let Some(target_time) = self.next_reconnect_at {
                                    let now = Instant::now();
                                    if now >= target_time && !is_connecting {
                                        self.next_reconnect_at = None;
                                        self.connect(ctx);
                                    } else {
                                        let rem = target_time
                                            .saturating_duration_since(now)
                                            .as_secs_f32()
                                            .ceil() as u64;
                                        ctx.request_repaint_after(Duration::from_millis(250));
                                        egui::Frame::group(ui.style())
                                            .fill(egui::Color32::from_rgb(38, 44, 58))
                                            .inner_margin(egui::Margin::same(10.0))
                                            .show(ui, |ui| {
                                                ui.horizontal_wrapped(|ui| {
                                                    ui.spinner();
                                                    ui.label(format!(
                                                        "Menyambung ulang otomatis dalam {rem} dtk (percobaan #{})...",
                                                        self.reconnect_attempt
                                                    ));
                                                    if ui.button("Sambung Sekarang").clicked() {
                                                        self.next_reconnect_at = None;
                                                        self.connect(ctx);
                                                    }
                                                    if ui.button("Batal").clicked() {
                                                        self.next_reconnect_at = None;
                                                        self.was_authenticated_once = false;
                                                        self.reconnect_attempt = 0;
                                                    }
                                                });
                                            });
                                        ui.add_space(8.0);
                                    }
                                }

                                ui.horizontal(|ui| {
                                    if is_connecting {
                                        ui.spinner();
                                        ui.label(match self.profile.connection_mode {
                                            ConnectionMode::Cloudflare => {
                                                "Menghubungkan melalui Cloudflare Tunnel..."
                                            }
                                            ConnectionMode::Tailscale => {
                                                "Menghubungkan melalui Tailscale WireGuard..."
                                            }
                                        });
                                        if ui.button("Batal").clicked() {
                                            self.disconnect();
                                        }
                                    } else {
                                        let btn = egui::Button::new(
                                            egui::RichText::new("  Hubungkan  ").strong().size(15.0),
                                        )
                                        .min_size(egui::vec2(140.0, 36.0));
                                        if ui.add(btn).clicked() {
                                            self.next_reconnect_at = None;
                                            self.reconnect_attempt = 0;
                                            self.connect(ctx);
                                        }
                                    }
                                });

                                if let Some(msg) = &self.status_message {
                                    ui.add_space(10.0);
                                    let color = if self.is_error {
                                        egui::Color32::from_rgb(235, 87, 87)
                                    } else {
                                        egui::Color32::from_rgb(100, 210, 140)
                                    };
                                    ui.colored_label(color, msg);
                                }
                            });
                        });
                });
                ui.add_space(if cfg!(target_os = "android") { 260.0 } else { 24.0 });
            });
        });
    }

    fn render_remote_session(
        &mut self,
        ctx: &egui::Context,
        hostname: String,
        display_backend: String,
    ) {
        // Release stuck keys automatically when client window loses focus;
        // sync local OS clipboard immediately on focus gain (Windows & Ubuntu).
        let focused = ctx.input(|i| i.focused);
        if self.was_focused && !focused {
            if let Some(tx) = &self.cmd_tx {
                let _ = tx.send(NetworkCommand::Input(InputEvent::ReleaseAllKeys));
            }
            self.input_translator.reset();
        } else if !self.was_focused && focused && self.profile.auto_clipboard_sync {
            self.push_local_clipboard_to_ubuntu(false);
        }
        self.was_focused = focused;

        // Periodic desktop OS clipboard auto-sync (every 900ms while connected & unlocked)
        #[cfg(not(target_os = "android"))]
        if !self.remote_locked
            && self.profile.auto_clipboard_sync
            && self.last_clipboard_poll.elapsed() >= Duration::from_millis(900)
        {
            self.last_clipboard_poll = Instant::now();
            self.push_local_clipboard_to_ubuntu(false);
        }

        // Desktop Drag & Drop file upload directly onto the CFRD window
        let dropped: Vec<PathBuf> = ctx.input(|i| {
            i.raw
                .dropped_files
                .iter()
                .filter_map(|f| f.path.clone())
                .collect()
        });
        if !dropped.is_empty() {
            for path in dropped {
                self.start_upload_file(path);
            }
            self.show_file_panel = true;
            if self.remote_entries.is_empty() {
                self.request_remote_dir("");
            }
        }

        let canvas_id = egui::Id::new("cfrd_remote_canvas");
        let is_mobile_ui = cfg!(target_os = "android") || ctx.screen_rect().width() < 760.0;

        // Lock Tab, Arrow keys, and Escape onto the remote desktop canvas on DESKTOP only.
        // On Android, NEVER auto-focus `canvas_id` because egui treats any focused widget
        // as active keyboard input, which interferes with the Android soft keyboard.
        #[cfg(not(target_os = "android"))]
        if !self.remote_locked {
            ctx.memory_mut(|m| {
                if m.focused().is_none() {
                    m.request_focus(canvas_id);
                }
                m.set_focus_lock_filter(
                    canvas_id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: true,
                    },
                );
            });
        } else {
            ctx.memory_mut(|m| {
                if m.focused() == Some(canvas_id) {
                    m.surrender_focus(canvas_id);
                }
            });
        }

        // Top HUD toolbar
        let mut settings_dirty = false;
        let mut trigger_disconnect = false;

        if is_mobile_ui {
            // Fixed-height, non-wrapping top bar so live RTT/FPS/KB/s changes NEVER jitter the display!
            egui::TopBottomPanel::top("cfrd_toolbar")
                .exact_height(36.0)
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("cfrd_mobile_top_scroll")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.label(
                                        egui::RichText::new("●")
                                            .color(egui::Color32::from_rgb(76, 217, 100))
                                            .strong(),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("{:2.0}fps", self.current_fps))
                                            .monospace()
                                            .small(),
                                    );
                                    ui.separator();

                                    if ui.button(" - ").clicked() {
                                        self.adjust_zoom_step(1.0 / 1.35);
                                    }
                                    if ui
                                        .button(
                                            egui::RichText::new(format!(
                                                "{:.0}%",
                                                self.view_zoom * 100.0
                                            ))
                                            .monospace(),
                                        )
                                        .clicked()
                                    {
                                        self.view_zoom = 1.0;
                                        self.view_pan = egui::Vec2::ZERO;
                                    }
                                    if ui.button(" + ").clicked() {
                                        self.adjust_zoom_step(1.35);
                                    }

                                    ui.separator();

                                    if ui
                                        .selectable_label(self.show_quick_type, "Ketik")
                                        .clicked()
                                    {
                                        self.show_quick_type = !self.show_quick_type;
                                        if self.show_quick_type {
                                            self.focus_quick_type_next = true;
                                        }
                                    }

                                    if ui
                                        .selectable_label(self.show_touch_bar, "Sentuh")
                                        .clicked()
                                    {
                                        self.show_touch_bar = !self.show_touch_bar;
                                        if !self.show_touch_bar {
                                            self.touch_pointer_mode = TouchPointerMode::LeftClick;
                                        }
                                    }

                                    ui.menu_button("Menu", |ui| {
                                        let rtt_text = self
                                            .rtt_ms
                                            .map(|m| format!("{m} ms"))
                                            .unwrap_or_else(|| "-- ms".into());
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{hostname} [{display_backend}]"
                                            ))
                                            .strong(),
                                        );
                                        ui.label(format!(
                                            "RTT: {rtt_text} | {:.1} FPS | {:.0} KB/s | {}x{}",
                                            self.current_fps,
                                            self.current_kbps,
                                            self.frame_size.0,
                                            self.frame_size.1
                                        ));
                                        ui.separator();

                                        ui.label(egui::RichText::new("Codec Video").strong());
                                        for codec in [
                                            VideoCodec::H264,
                                            VideoCodec::DeltaTiles,
                                            VideoCodec::Mjpeg,
                                        ] {
                                            if ui
                                                .selectable_value(
                                                    &mut self.profile.codec,
                                                    codec,
                                                    codec.label(),
                                                )
                                                .changed()
                                            {
                                                settings_dirty = true;
                                            }
                                        }
                                        ui.separator();

                                        if ui.button("Mode Lancar (H.264 / Q50 / 75%)").clicked() {
                                            self.profile.codec = VideoCodec::H264;
                                            self.profile.quality = 50;
                                            self.profile.max_fps = 60;
                                            self.profile.scale_percent = 75;
                                            settings_dirty = true;
                                            ui.close_menu();
                                        }
                                        if ui.button("Mode Seimbang (H.264 / Q68 / 100%)").clicked()
                                        {
                                            self.profile.codec = VideoCodec::H264;
                                            self.profile.quality = 68;
                                            self.profile.max_fps = 60;
                                            self.profile.scale_percent = 100;
                                            settings_dirty = true;
                                            ui.close_menu();
                                        }
                                        if ui.button("Mode Teks Tajam (Delta / Q80)").clicked() {
                                            self.profile.codec = VideoCodec::DeltaTiles;
                                            self.profile.quality = 80;
                                            self.profile.max_fps = 60;
                                            self.profile.scale_percent = 100;
                                            settings_dirty = true;
                                            ui.close_menu();
                                        }
                                        ui.separator();

                                        if ui.button("Super / Ubuntu Menu").clicked() {
                                            self.send_shortcut(&[KeyCode::SuperLeft]);
                                            ui.close_menu();
                                        }
                                        if ui.button("Alt + Tab").clicked() {
                                            self.send_shortcut(&[KeyCode::AltLeft, KeyCode::Tab]);
                                            ui.close_menu();
                                        }
                                        if ui.button("Ctrl + Alt + T (Terminal)").clicked() {
                                            self.send_shortcut(&[
                                                KeyCode::ControlLeft,
                                                KeyCode::AltLeft,
                                                KeyCode::T,
                                            ]);
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("Clipboard (Copy-Paste 2-Arah)").clicked() {
                                            self.show_clipboard_panel = true;
                                            if let Some(tx) = &self.cmd_tx {
                                                let _ = tx.send(NetworkCommand::ClipboardGet);
                                            }
                                            ui.close_menu();
                                        }
                                        if ui.button("Transfer File (Upload / Unduh)").clicked() {
                                            self.show_file_panel = true;
                                            self.refresh_local_dir();
                                            let dir = self.remote_dir.clone();
                                            self.request_remote_dir(&dir);
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui.button("Kunci Layar Ubuntu (Lock)").clicked() {
                                            if let Some(tx) = &self.cmd_tx {
                                                let _ = tx.send(NetworkCommand::LockSession);
                                            }
                                            ui.close_menu();
                                        }
                                        if ui.button("Buka Kunci Ubuntu (Unlock)...").clicked() {
                                            self.remote_locked = true;
                                            if self.lock_message.is_empty() {
                                                self.lock_message = "Masukkan password login Ubuntu Anda untuk membuka kunci sesi.".into();
                                            }
                                            ui.close_menu();
                                        }
                                    });

                                    if ui
                                        .button(
                                            egui::RichText::new("Putus")
                                                .color(egui::Color32::from_rgb(245, 100, 100)),
                                        )
                                        .clicked()
                                    {
                                        trigger_disconnect = true;
                                    }
                                    ui.add_space(6.0);
                                });
                            });
                    });
                });
        } else {
            egui::TopBottomPanel::top("cfrd_toolbar").show(ctx, |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new(format!("● {hostname}"))
                            .color(egui::Color32::from_rgb(76, 217, 100))
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!("[{display_backend}]"))
                            .small()
                            .color(egui::Color32::GRAY),
                    );
                    ui.separator();

                    let rtt_text = self
                        .rtt_ms
                        .map(|m| format!("{m} ms"))
                        .unwrap_or_else(|| "-- ms".into());
                    ui.label(format!(
                        "RTT: {rtt_text} | {:.1} FPS | {:.0} KB/s | {}x{}",
                        self.current_fps, self.current_kbps, self.frame_size.0, self.frame_size.1
                    ));

                    ui.separator();

                    egui::ComboBox::from_id_salt("codec_select")
                        .width(96.0)
                        .selected_text(self.profile.codec.label())
                        .show_ui(ui, |ui| {
                            for codec in
                                [VideoCodec::H264, VideoCodec::DeltaTiles, VideoCodec::Mjpeg]
                            {
                                if ui
                                    .selectable_value(&mut self.profile.codec, codec, codec.label())
                                    .changed()
                                {
                                    settings_dirty = true;
                                }
                            }
                        });

                    ui.menu_button("Mode", |ui| {
                        if ui.button("Lancar (H.264 / Q50 / 60 FPS / 75%)").clicked() {
                            self.profile.codec = VideoCodec::H264;
                            self.profile.quality = 50;
                            self.profile.max_fps = 60;
                            self.profile.scale_percent = 75;
                            settings_dirty = true;
                            ui.close_menu();
                        }
                        if ui.button("Seimbang (H.264 / Q68 / 60 FPS / 100%)").clicked() {
                            self.profile.codec = VideoCodec::H264;
                            self.profile.quality = 68;
                            self.profile.max_fps = 60;
                            self.profile.scale_percent = 100;
                            settings_dirty = true;
                            ui.close_menu();
                        }
                        if ui
                            .button("Teks Tajam (Delta Tiles / Q80 / 60 FPS / 100%)")
                            .clicked()
                        {
                            self.profile.codec = VideoCodec::DeltaTiles;
                            self.profile.quality = 80;
                            self.profile.max_fps = 60;
                            self.profile.scale_percent = 100;
                            settings_dirty = true;
                            ui.close_menu();
                        }
                    });

                    ui.label("Q:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.profile.quality)
                                .range(25..=95)
                                .speed(1.0),
                        )
                        .changed()
                    {
                        settings_dirty = true;
                    }

                    ui.label("FPS:");
                    if ui
                        .add(
                            egui::DragValue::new(&mut self.profile.max_fps)
                                .range(5..=60)
                                .speed(1.0),
                        )
                        .changed()
                    {
                        settings_dirty = true;
                    }

                    egui::ComboBox::from_id_salt("scale_select")
                        .width(62.0)
                        .selected_text(format!("{}%", self.profile.scale_percent))
                        .show_ui(ui, |ui| {
                            for pct in [50u8, 75, 100] {
                                if ui
                                    .selectable_value(
                                        &mut self.profile.scale_percent,
                                        pct,
                                        format!("{pct}%"),
                                    )
                                    .changed()
                                {
                                    settings_dirty = true;
                                }
                            }
                        });

                    ui.separator();

                    ui.menu_button("Shortcut OS", |ui| {
                        if ui.button("Super / Ubuntu Menu").clicked() {
                            self.send_shortcut(&[KeyCode::SuperLeft]);
                            ui.close_menu();
                        }
                        if ui.button("Alt + Tab").clicked() {
                            self.send_shortcut(&[KeyCode::AltLeft, KeyCode::Tab]);
                            ui.close_menu();
                        }
                        if ui.button("Ctrl + Alt + T (Terminal)").clicked() {
                            self.send_shortcut(&[
                                KeyCode::ControlLeft,
                                KeyCode::AltLeft,
                                KeyCode::T,
                            ]);
                            ui.close_menu();
                        }
                        if ui.button("Ctrl + Alt + Del").clicked() {
                            self.send_shortcut(&[
                                KeyCode::ControlLeft,
                                KeyCode::AltLeft,
                                KeyCode::Delete,
                            ]);
                            ui.close_menu();
                        }
                        if ui.button("Print Screen").clicked() {
                            self.send_shortcut(&[KeyCode::PrintScreen]);
                            ui.close_menu();
                        }
                        ui.separator();
                        if ui.button("Kunci Layar Ubuntu (Lock)").clicked() {
                            if let Some(tx) = &self.cmd_tx {
                                let _ = tx.send(NetworkCommand::LockSession);
                            }
                            ui.close_menu();
                        }
                        if ui.button("Buka Kunci Ubuntu (Unlock)...").clicked() {
                            self.remote_locked = true;
                            if self.lock_message.is_empty() {
                                self.lock_message =
                                    "Masukkan password login Ubuntu Anda untuk membuka kunci sesi."
                                        .into();
                            }
                            ui.close_menu();
                        }
                    });

                    if ui.small_button("-").clicked() {
                        self.adjust_zoom_step(1.0 / 1.25);
                    }
                    if ui
                        .small_button(format!("{:.0}%", self.view_zoom * 100.0))
                        .on_hover_text("Reset zoom ke 100%")
                        .clicked()
                    {
                        self.view_zoom = 1.0;
                        self.view_pan = egui::Vec2::ZERO;
                    }
                    if ui.small_button("+").clicked() {
                        self.adjust_zoom_step(1.25);
                    }

                    if ui
                        .selectable_label(self.show_clipboard_panel, "Clipboard")
                        .on_hover_text("Sinkronisasi Copy-Paste 2-arah antara client & Ubuntu")
                        .clicked()
                    {
                        self.show_clipboard_panel = !self.show_clipboard_panel;
                        if self.show_clipboard_panel {
                            if let Some(tx) = &self.cmd_tx {
                                let _ = tx.send(NetworkCommand::ClipboardGet);
                            }
                        }
                    }

                    if ui
                        .selectable_label(self.show_file_panel, "File")
                        .on_hover_text("Transfer File 2-arah (Upload / Download) lewat tunnel")
                        .clicked()
                    {
                        self.show_file_panel = !self.show_file_panel;
                        if self.show_file_panel {
                            self.refresh_local_dir();
                            let dir = self.remote_dir.clone();
                            self.request_remote_dir(&dir);
                        }
                    }

                    if ui
                        .selectable_label(self.show_touch_bar, "Sentuh")
                        .on_hover_text("Tampilkan panel kontrol sentuh & tombol cepat")
                        .clicked()
                    {
                        self.show_touch_bar = !self.show_touch_bar;
                        if !self.show_touch_bar {
                            self.touch_pointer_mode = TouchPointerMode::LeftClick;
                        }
                    }

                    if ui
                        .selectable_label(self.profile.fit_to_window, "Fit")
                        .on_hover_text("Sesuaikan gambar dengan ukuran jendela")
                        .clicked()
                    {
                        self.profile.fit_to_window = !self.profile.fit_to_window;
                        self.view_zoom = 1.0;
                        self.view_pan = egui::Vec2::ZERO;
                        self.profile.save();
                    }

                    #[cfg(not(target_os = "android"))]
                    if ui
                        .selectable_label(self.fullscreen, "Fullscreen")
                        .clicked()
                    {
                        self.fullscreen = !self.fullscreen;
                        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(self.fullscreen));
                    }

                    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                        if ui
                            .button(
                                egui::RichText::new("Putuskan")
                                    .color(egui::Color32::from_rgb(245, 100, 100)),
                            )
                            .clicked()
                        {
                            trigger_disconnect = true;
                        }
                    });
                });
            });
        }

        if settings_dirty {
            self.profile.save();
            self.send_settings();
        }
        if trigger_disconnect {
            self.disconnect();
            return;
        }

        // Top-anchored Quick-Type bar (placed near TOP so Android soft keyboard NEVER covers it!)
        if self.show_quick_type && !self.remote_locked {
            egui::TopBottomPanel::top("cfrd_quick_type_bar")
                .exact_height(36.0)
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.horizontal(|ui| {
                            let input_w = (ui.available_width() - 185.0).max(110.0);
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.quick_type_text)
                                    .desired_width(input_w)
                                    .hint_text("Ketik teks lalu tekan Kirim / Enter..."),
                            );
                            if self.focus_quick_type_next {
                                self.focus_quick_type_next = false;
                                resp.request_focus();
                            }
                            self.frame_text_edit_focused |= resp.has_focus();

                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                self.send_quick_text(true);
                            }
                            if ui.button("Kirim").clicked() {
                                self.send_quick_text(false);
                            }
                            if ui.button("Enter").clicked() {
                                if !self.quick_type_text.is_empty() {
                                    self.send_quick_text(true);
                                } else {
                                    self.send_key_with_sticky(KeyCode::Enter);
                                }
                            }
                            if ui.button("Bksp").clicked() {
                                self.send_key_with_sticky(KeyCode::Backspace);
                            }
                            if ui.button("X").clicked() {
                                self.show_quick_type = false;
                            }
                        });
                    });
                });
        }

        // Fixed-height single-row bottom Touch & Shortcut bar (NEVER wraps, ZERO jitter!)
        if self.show_touch_bar && !self.remote_locked {
            egui::TopBottomPanel::bottom("cfrd_touch_bar")
                .exact_height(36.0)
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("cfrd_touch_keys_scroll")
                            .scroll_bar_visibility(
                                egui::scroll_area::ScrollBarVisibility::AlwaysHidden,
                            )
                            .show(ui, |ui| {
                                ui.horizontal(|ui| {
                                    ui.add_space(6.0);
                                    ui.selectable_value(
                                        &mut self.touch_pointer_mode,
                                        TouchPointerMode::LeftClick,
                                        "Sentuh",
                                    )
                                    .on_hover_text(
                                        "Tap=Klik Kiri, Tahan=Klik Kanan, 2 Jari=Zoom & Geser",
                                    );
                                    ui.selectable_value(
                                        &mut self.touch_pointer_mode,
                                        TouchPointerMode::Pan,
                                        "Geser",
                                    )
                                    .on_hover_text("1 jari geser layar zoom, tap tetap klik kiri");
                                    ui.selectable_value(
                                        &mut self.touch_pointer_mode,
                                        TouchPointerMode::Scroll,
                                        "Scroll",
                                    );
                                    ui.selectable_value(
                                        &mut self.touch_pointer_mode,
                                        TouchPointerMode::RightClick,
                                        "K.Kanan",
                                    );
                                    if ui
                                        .button("2xKlik")
                                        .on_hover_text("Kirim double-click di posisi kursor saat ini")
                                        .clicked()
                                    {
                                        if let Some(tx) = &self.cmd_tx {
                                            let _ = tx.send(NetworkCommand::DoubleClick);
                                        }
                                    }

                                    ui.separator();
                                    ui.toggle_value(&mut self.sticky_ctrl, "Ctrl");
                                    ui.toggle_value(&mut self.sticky_shift, "Shift");
                                    ui.toggle_value(&mut self.sticky_alt, "Alt");
                                    ui.separator();
                                    if ui.button("Esc").clicked() {
                                        self.send_key_with_sticky(KeyCode::Escape);
                                    }
                                    if ui.button("Tab").clicked() {
                                        self.send_key_with_sticky(KeyCode::Tab);
                                    }
                                    if ui.button("Enter").clicked() {
                                        self.send_key_with_sticky(KeyCode::Enter);
                                    }
                                    if ui.button("Bksp").clicked() {
                                        self.send_key_with_sticky(KeyCode::Backspace);
                                    }
                                    if ui.button("Ctrl+C").clicked() {
                                        self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::C]);
                                    }
                                    if ui.button("Ctrl+V").clicked() {
                                        self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::V]);
                                    }
                                    if ui.button("Ctrl+X").clicked() {
                                        self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::X]);
                                    }
                                    if ui.button("Ctrl+Z").clicked() {
                                        self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::Z]);
                                    }
                                    if ui.button("Ctrl+A").clicked() {
                                        self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::A]);
                                    }
                                    if ui.button("Alt+Tab").clicked() {
                                        self.send_shortcut(&[KeyCode::AltLeft, KeyCode::Tab]);
                                    }
                                    if ui.button("Super").clicked() {
                                        self.send_shortcut(&[KeyCode::SuperLeft]);
                                    }
                                    ui.separator();
                                    if ui.button("←").clicked() {
                                        self.send_key_with_sticky(KeyCode::ArrowLeft);
                                    }
                                    if ui.button("↑").clicked() {
                                        self.send_key_with_sticky(KeyCode::ArrowUp);
                                    }
                                    if ui.button("↓").clicked() {
                                        self.send_key_with_sticky(KeyCode::ArrowDown);
                                    }
                                    if ui.button("→").clicked() {
                                        self.send_key_with_sticky(KeyCode::ArrowRight);
                                    }
                                    ui.add_space(6.0);
                                });
                            });
                    });
                });
        }

        // Main remote desktop viewport (or interactive Ubuntu Lock Screen panel)
        let mut viewport_rect_opt: Option<egui::Rect> = None;
        let mut rendered_rect: Option<egui::Rect> = None;
        let mut tex_size_opt: Option<egui::Vec2> = None;

        egui::CentralPanel::default()
            .frame(egui::Frame::none().fill(egui::Color32::from_rgb(16, 18, 22)))
            .show(ctx, |ui| {
                if self.remote_locked {
                    egui::ScrollArea::vertical().show(ui, |ui| {
                        ui.vertical_centered(|ui| {
                            ui.add_space(if cfg!(target_os = "android") {
                                20.0
                            } else {
                                (ui.available_height() * 0.22).max(32.0)
                            });
                            egui::Frame::group(ui.style())
                                .fill(egui::Color32::from_rgb(28, 32, 40))
                                .inner_margin(egui::Margin::same(20.0))
                                .rounding(egui::Rounding::same(10.0))
                                .show(ui, |ui| {
                                    ui.set_width(
                                        430.0_f32.min((ui.available_width() - 24.0).max(240.0)),
                                    );
                                    ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                        ui.heading(
                                            egui::RichText::new("Layar Ubuntu Sedang Terkunci")
                                                .size(20.0)
                                                .strong(),
                                        );
                                        ui.add_space(6.0);
                                        let desc = if self.lock_message.is_empty() {
                                            "Ubuntu Wayland menghentikan streaming saat terkunci. Masukkan password login Ubuntu Anda untuk membuka kunci dan melanjutkan."
                                        } else {
                                            &self.lock_message
                                        };
                                        ui.label(
                                            egui::RichText::new(desc)
                                                .color(egui::Color32::from_rgb(190, 196, 208)),
                                        );
                                        ui.add_space(14.0);

                                        ui.label(
                                            egui::RichText::new("Password Login Ubuntu").strong(),
                                        );
                                        let resp = ui.add_enabled(
                                            !self.unlock_in_progress,
                                            egui::TextEdit::singleline(&mut self.ubuntu_password)
                                                .password(true)
                                                .desired_width(f32::INFINITY)
                                                .hint_text("Masukkan password akun login Ubuntu"),
                                        );
                                        self.frame_text_edit_focused |= resp.has_focus();

                                        let submit_enter = resp.lost_focus()
                                            && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                            && !self.unlock_in_progress
                                            && !self.ubuntu_password.is_empty();

                                        ui.add_space(12.0);
                                        let mut trigger_unlock = submit_enter;
                                        ui.horizontal(|ui| {
                                            if self.unlock_in_progress {
                                                ui.spinner();
                                                ui.label(
                                                    "Memverifikasi password & membuka kunci...",
                                                );
                                            } else if ui
                                                .add_enabled(
                                                    !self.ubuntu_password.is_empty(),
                                                    egui::Button::new(
                                                        egui::RichText::new(
                                                            "  Buka Kunci (Unlock)  ",
                                                        )
                                                        .strong(),
                                                    )
                                                    .min_size(egui::vec2(170.0, 32.0)),
                                                )
                                                .clicked()
                                            {
                                                trigger_unlock = true;
                                            }
                                        });

                                        if trigger_unlock {
                                            if let Some(tx) = &self.cmd_tx {
                                                self.unlock_in_progress = true;
                                                self.unlock_feedback = None;
                                                let pwd = std::mem::take(&mut self.ubuntu_password);
                                                let _ = tx.send(NetworkCommand::UnlockSession(pwd));
                                            }
                                        }

                                        ui.add_space(6.0);
                                        if !self.unlock_in_progress
                                            && ui
                                                .small_button("Kembali ke tampilan desktop")
                                                .clicked()
                                        {
                                            self.remote_locked = false;
                                        }

                                        if let Some((ok, msg)) = &self.unlock_feedback {
                                            ui.add_space(10.0);
                                            let color = if *ok {
                                                egui::Color32::from_rgb(100, 215, 140)
                                            } else {
                                                egui::Color32::from_rgb(240, 95, 95)
                                            };
                                            ui.colored_label(color, msg);
                                        }
                                    });
                                });
                            ui.add_space(if cfg!(target_os = "android") { 260.0 } else { 24.0 });
                        });
                    });
                    return;
                }

                let viewport_rect = ui.max_rect();
                let avail = viewport_rect.size();
                viewport_rect_opt = Some(viewport_rect);

                let tex_info = self.texture.as_ref().map(|t| (t.id(), t.size_vec2()));
                if let Some((tex_id, tex_size)) = tex_info {
                    tex_size_opt = Some(tex_size);
                    let base_size = self.base_fit_size(avail, tex_size);
                    let draw_size = base_size * self.view_zoom;
                    self.clamp_pan(avail, draw_size);

                    let raw_origin = viewport_rect.center() - draw_size * 0.5 + self.view_pan;
                    let origin = egui::pos2(raw_origin.x.round(), raw_origin.y.round());
                    let rect = egui::Rect::from_min_size(origin, draw_size);
                    rendered_rect = Some(rect);

                    // Register the remote canvas as a mounted widget on desktop for Tab/Arrow locking
                    #[cfg(not(target_os = "android"))]
                    {
                        let canvas_resp =
                            ui.interact(viewport_rect, canvas_id, egui::Sense::click());
                        if canvas_resp.clicked() {
                            canvas_resp.request_focus();
                        }
                    }

                    // Paint clipped strictly to viewport_rect so zoomed desktop never overlaps toolbars
                    let painter = ui.painter_at(viewport_rect);
                    painter.image(
                        tex_id,
                        rect,
                        egui::Rect::from_min_max(egui::pos2(0.0, 0.0), egui::pos2(1.0, 1.0)),
                        egui::Color32::WHITE,
                    );

                    // Visual feedback for touchscreen gestures (tap / double-tap / right-click / long-press charge)
                    if let Some((pos, prog)) = self.long_press_charge {
                        let radius = 22.0_f32;
                        let segs = 24usize;
                        let max_seg = ((segs as f32) * prog).ceil() as usize;
                        if max_seg >= 2 {
                            let pts: Vec<egui::Pos2> = (0..=max_seg.min(segs))
                                .map(|i| {
                                    let angle = -std::f32::consts::FRAC_PI_2
                                        + (i as f32 / segs as f32) * std::f32::consts::TAU;
                                    egui::pos2(
                                        pos.x + radius * angle.cos(),
                                        pos.y + radius * angle.sin(),
                                    )
                                })
                                .collect();
                            painter.add(egui::Shape::line(
                                pts,
                                egui::Stroke::new(3.0_f32, egui::Color32::from_rgb(244, 155, 50)),
                            ));
                        }
                    }

                    if let Some((fx_pos, kind, fx_time)) = self.touch_fx {
                        let age = fx_time.elapsed().as_secs_f32();
                        let duration = match kind {
                            TouchVisualKind::Tap => 0.22_f32,
                            TouchVisualKind::DoubleTap => 0.30_f32,
                            TouchVisualKind::RightClick => 0.35_f32,
                        };
                        if age < duration {
                            let t = age / duration;
                            let alpha = ((1.0 - t) * 220.0) as u8;
                            match kind {
                                TouchVisualKind::Tap => {
                                    painter.circle_stroke(
                                        fx_pos,
                                        8.0_f32 + t * 14.0_f32,
                                        egui::Stroke::new(
                                            2.0_f32,
                                            egui::Color32::from_rgba_unmultiplied(
                                                90, 190, 255, alpha,
                                            ),
                                        ),
                                    );
                                }
                                TouchVisualKind::DoubleTap => {
                                    painter.circle_stroke(
                                        fx_pos,
                                        8.0_f32 + t * 16.0_f32,
                                        egui::Stroke::new(
                                            2.5_f32,
                                            egui::Color32::from_rgba_unmultiplied(
                                                80, 220, 180, alpha,
                                            ),
                                        ),
                                    );
                                    painter.circle_stroke(
                                        fx_pos,
                                        15.0_f32 + t * 18.0_f32,
                                        egui::Stroke::new(
                                            1.8_f32,
                                            egui::Color32::from_rgba_unmultiplied(
                                                80, 220, 180, alpha / 2,
                                            ),
                                        ),
                                    );
                                }
                                TouchVisualKind::RightClick => {
                                    painter.circle_stroke(
                                        fx_pos,
                                        10.0_f32 + t * 20.0_f32,
                                        egui::Stroke::new(
                                            2.8_f32,
                                            egui::Color32::from_rgba_unmultiplied(
                                                244, 155, 50, alpha,
                                            ),
                                        ),
                                    );
                                }
                            }
                            ctx.request_repaint();
                        } else {
                            self.touch_fx = None;
                        }
                    }
                } else {
                    ui.centered_and_justified(|ui| {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label("Menunggu frame pertama dari Ubuntu server...");
                        });
                    });
                }
            });

        // Render floating Clipboard & File Transfer panels (Feature #1 & #2)
        if self.show_clipboard_panel && !self.remote_locked {
            self.render_clipboard_panel(ctx, is_mobile_ui);
        }
        if self.show_file_panel && !self.remote_locked {
            self.render_file_panel(ctx, is_mobile_ui);
        }

        // Forward mouse, touchscreen, pinch-zoom, pan & keyboard input (paused while overlay panel is open)
        let modal_open = self.show_clipboard_panel || self.show_file_panel;
        if !self.remote_locked && !modal_open {
            if let (Some(vp_rect), Some(img_rect)) = (viewport_rect_opt, rendered_rect) {
                let allow_keyboard = focused
                    && !self.frame_text_edit_focused
                    && ctx.memory(|m| {
                        let f = m.focused();
                        f == Some(canvas_id) || f.is_none()
                    });
                let pointer_mode = if self.show_touch_bar {
                    self.touch_pointer_mode
                } else {
                    TouchPointerMode::LeftClick
                };
                let is_zoomed = self.view_zoom > 1.02;
                let sticky_mods = egui::Modifiers {
                    alt: self.sticky_alt,
                    ctrl: self.sticky_ctrl,
                    shift: self.sticky_shift,
                    mac_cmd: false,
                    command: self.sticky_ctrl,
                };
                let (events, gesture) = self.input_translator.collect_events_with_gestures(
                    ctx,
                    canvas_id,
                    vp_rect,
                    img_rect,
                    allow_keyboard,
                    pointer_mode,
                    is_zoomed,
                    sticky_mods,
                );
                if gesture.consumed_sticky_modifiers {
                    self.sticky_ctrl = false;
                    self.sticky_shift = false;
                    self.sticky_alt = false;
                }

                if let Some(tex_size) = tex_size_opt {
                    if (gesture.zoom_delta - 1.0).abs() > 0.0005
                        || gesture.pan_delta != egui::Vec2::ZERO
                    {
                        self.apply_zoom_pan(
                            vp_rect,
                            tex_size,
                            gesture.zoom_delta,
                            gesture.zoom_pivot,
                            gesture.pan_delta,
                        );
                        ctx.request_repaint();
                    }
                }

                self.long_press_charge = gesture.long_press_charge;
                if let Some((pos, kind)) = gesture.visual_feedback {
                    self.touch_fx = Some((pos, kind, Instant::now()));
                    ctx.request_repaint();
                } else if gesture.pending_long_press || gesture.long_press_charge.is_some() {
                    ctx.request_repaint_after(Duration::from_millis(30));
                }

                if gesture.toggle_keyboard {
                    self.show_quick_type = !self.show_quick_type;
                    if self.show_quick_type {
                        self.focus_quick_type_next = true;
                    }
                    ctx.request_repaint();
                }

                if !events.is_empty() {
                    if let Some(tx) = &self.cmd_tx {
                        for ev in events {
                            let _ = tx.send(NetworkCommand::Input(ev));
                        }
                    }
                }
            }
        }
    }

    fn render_clipboard_panel(&mut self, ctx: &egui::Context, is_mobile_ui: bool) {
        let mut open = self.show_clipboard_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 16.0).max(260.0)
        } else {
            460.0
        };
        egui::Window::new("Clipboard 2-Arah (Client <-> Ubuntu)")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(max_w)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 44.0))
            .show(ctx, |ui| {
                ui.set_max_width(max_w);
                #[cfg(not(target_os = "android"))]
                if ui
                    .checkbox(
                        &mut self.profile.auto_clipboard_sync,
                        "Auto-Sync otomatis dengan clipboard OS",
                    )
                    .changed()
                {
                    self.profile.save();
                }

                ui.label(
                    egui::RichText::new(
                        "Tempel teks di kotak ini untuk dikirim ke Ubuntu, atau salin teks yang datang dari Ubuntu:",
                    )
                    .small()
                    .color(egui::Color32::GRAY),
                );
                let resp = ui.add(
                    egui::TextEdit::multiline(&mut self.clipboard_editor_text)
                        .desired_rows(5)
                        .desired_width(f32::INFINITY)
                        .hint_text("Teks clipboard..."),
                );
                self.frame_text_edit_focused |= resp.has_focus();

                ui.add_space(6.0);
                ui.horizontal_wrapped(|ui| {
                    if ui.button("Kirim ke Ubuntu").clicked() {
                        let text = self.clipboard_editor_text.clone();
                        self.last_synced_clipboard = text.clone();
                        if let Some(tx) = &self.cmd_tx {
                            let _ = tx.send(NetworkCommand::ClipboardSet(text));
                            self.clipboard_notice = Some("Teks dikirim ke clipboard Ubuntu.".into());
                        }
                    }
                    if ui.button("Kirim & Paste (Ctrl+V)").clicked() {
                        let text = self.clipboard_editor_text.clone();
                        self.last_synced_clipboard = text.clone();
                        if let Some(tx) = &self.cmd_tx {
                            let _ = tx.send(NetworkCommand::ClipboardSet(text));
                        }
                        self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::V]);
                        self.clipboard_notice = Some("Teks dikirim & Ctrl+V dijalankan.".into());
                    }
                    if ui.button("Ambil dari Ubuntu").clicked() {
                        if let Some(tx) = &self.cmd_tx {
                            let _ = tx.send(NetworkCommand::ClipboardGet);
                        }
                    }
                    if ui.button("Salin Lokal").clicked() {
                        let _ = clipboard::set_local_text(&self.clipboard_editor_text);
                        ctx.copy_text(self.clipboard_editor_text.clone());
                        self.clipboard_notice = Some("Disalin ke clipboard lokal.".into());
                    }
                });

                if let Some(notice) = &self.clipboard_notice {
                    ui.add_space(4.0);
                    ui.colored_label(egui::Color32::from_rgb(100, 215, 140), notice);
                }
            });
        self.show_clipboard_panel = open;
    }

    fn render_file_panel(&mut self, ctx: &egui::Context, is_mobile_ui: bool) {
        let mut open = self.show_file_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 16.0).max(280.0)
        } else {
            620.0
        };
        let list_h = if is_mobile_ui { 200.0 } else { 260.0 };

        egui::Window::new("Transfer File 2-Arah (Upload / Download)")
            .open(&mut open)
            .resizable(true)
            .collapsible(false)
            .default_width(max_w)
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 44.0))
            .show(ctx, |ui| {
                ui.set_max_width(max_w);

                ui.horizontal(|ui| {
                    if ui
                        .selectable_label(
                            self.file_tab == FilePanelTab::RemoteUbuntu,
                            "File Ubuntu (Unduh)",
                        )
                        .clicked()
                    {
                        self.file_tab = FilePanelTab::RemoteUbuntu;
                        if self.remote_entries.is_empty() {
                            let dir = self.remote_dir.clone();
                            self.request_remote_dir(&dir);
                        }
                    }
                    if ui
                        .selectable_label(
                            self.file_tab == FilePanelTab::LocalUpload,
                            "Unggah dari Perangkat Ini",
                        )
                        .clicked()
                    {
                        self.file_tab = FilePanelTab::LocalUpload;
                        self.refresh_local_dir();
                    }
                });
                ui.separator();

                match self.file_tab {
                    FilePanelTab::RemoteUbuntu => {
                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Home").clicked() {
                                self.request_remote_dir("~");
                            }
                            if ui.button("Downloads").clicked() {
                                self.request_remote_dir("~/Downloads");
                            }
                            if ui.button("Desktop").clicked() {
                                self.request_remote_dir("~/Desktop");
                            }
                            if let Some(parent) = self.remote_parent.clone() {
                                if ui.button("↑ Naik").clicked() {
                                    self.request_remote_dir(&parent);
                                }
                            }
                            if ui.button("Refresh").clicked() {
                                let dir = self.remote_dir.clone();
                                self.request_remote_dir(&dir);
                            }
                        });

                        ui.label(
                            egui::RichText::new(format!(
                                "Folder Ubuntu: {}",
                                if self.remote_dir.is_empty() {
                                    "~"
                                } else {
                                    &self.remote_dir
                                }
                            ))
                            .small()
                            .monospace(),
                        );

                        if self.remote_list_loading {
                            ui.horizontal(|ui| {
                                ui.spinner();
                                ui.label("Memuat isi folder Ubuntu...");
                            });
                        }
                        if let Some(err) = &self.remote_list_error {
                            ui.colored_label(egui::Color32::from_rgb(240, 95, 95), err);
                        }

                        let mut nav_target: Option<String> = None;
                        let mut dl_target: Option<(String, String, u64)> = None;

                        egui::ScrollArea::vertical()
                            .id_salt("cfrd_remote_files_scroll")
                            .max_height(list_h)
                            .show(ui, |ui| {
                                for entry in &self.remote_entries {
                                    ui.horizontal(|ui| {
                                        if entry.is_dir {
                                            if ui.button(format!("[DIR] {}", entry.name)).clicked()
                                            {
                                                let next = if self.remote_dir.ends_with('/') {
                                                    format!("{}{}", self.remote_dir, entry.name)
                                                } else {
                                                    format!("{}/{}", self.remote_dir, entry.name)
                                                };
                                                nav_target = Some(next);
                                            }
                                        } else {
                                            ui.label(&entry.name);
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("Unduh").clicked() {
                                                        let full = if self.remote_dir.ends_with('/')
                                                        {
                                                            format!(
                                                                "{}{}",
                                                                self.remote_dir, entry.name
                                                            )
                                                        } else {
                                                            format!(
                                                                "{}/{}",
                                                                self.remote_dir, entry.name
                                                            )
                                                        };
                                                        dl_target = Some((
                                                            full,
                                                            entry.name.clone(),
                                                            entry.size,
                                                        ));
                                                    }
                                                    ui.label(
                                                        egui::RichText::new(format_bytes(
                                                            entry.size,
                                                        ))
                                                        .small()
                                                        .color(egui::Color32::GRAY),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                }
                            });

                        if let Some(next) = nav_target {
                            self.request_remote_dir(&next);
                        }
                        if let Some((path, name, size)) = dl_target {
                            self.start_download_file(path, name, size);
                        }
                    }

                    FilePanelTab::LocalUpload => {
                        let dest_label = if self.remote_dir.is_empty() {
                            "~/Downloads".to_string()
                        } else {
                            self.remote_dir.clone()
                        };
                        ui.label(
                            egui::RichText::new(format!(
                                "Tujuan upload di Ubuntu: {dest_label} (atau drag-and-drop file ke jendela ini)"
                            ))
                            .small()
                            .color(egui::Color32::GRAY),
                        );

                        ui.horizontal_wrapped(|ui| {
                            if ui.button("Home").clicked() {
                                self.local_dir =
                                    resolve_default_local_dir(self.hooks.config_dir.as_deref());
                                self.refresh_local_dir();
                            }
                            if ui.button("Downloads").clicked() {
                                self.local_dir =
                                    resolve_default_download_dir(self.hooks.config_dir.as_deref());
                                self.refresh_local_dir();
                            }
                            if let Some(parent) = self.local_dir.parent().map(|p| p.to_path_buf()) {
                                if ui.button("↑ Naik").clicked() {
                                    self.local_dir = parent;
                                    self.refresh_local_dir();
                                }
                            }
                            if ui.button("Refresh").clicked() {
                                self.refresh_local_dir();
                            }
                        });

                        ui.horizontal(|ui| {
                            let path_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.local_path_input)
                                    .desired_width((max_w - 90.0).max(120.0))
                                    .hint_text("Path folder/file lokal..."),
                            );
                            self.frame_text_edit_focused |= path_resp.has_focus();
                            if ui.button("Buka").clicked()
                                || (path_resp.lost_focus()
                                    && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                            {
                                let p = PathBuf::from(self.local_path_input.trim());
                                if p.is_file() {
                                    self.start_upload_file(p);
                                } else {
                                    self.local_dir = p;
                                    self.refresh_local_dir();
                                }
                            }
                        });

                        if let Some(err) = &self.local_list_error {
                            ui.colored_label(egui::Color32::from_rgb(240, 95, 95), err);
                        }

                        let mut nav_local: Option<PathBuf> = None;
                        let mut upload_local: Option<PathBuf> = None;

                        egui::ScrollArea::vertical()
                            .id_salt("cfrd_local_files_scroll")
                            .max_height(list_h)
                            .show(ui, |ui| {
                                for entry in &self.local_entries {
                                    ui.horizontal(|ui| {
                                        let full = self.local_dir.join(&entry.name);
                                        if entry.is_dir {
                                            if ui.button(format!("[DIR] {}", entry.name)).clicked()
                                            {
                                                nav_local = Some(full);
                                            }
                                        } else {
                                            ui.label(&entry.name);
                                            ui.with_layout(
                                                egui::Layout::right_to_left(egui::Align::Center),
                                                |ui| {
                                                    if ui.small_button("Unggah").clicked() {
                                                        upload_local = Some(full);
                                                    }
                                                    ui.label(
                                                        egui::RichText::new(format_bytes(
                                                            entry.size,
                                                        ))
                                                        .small()
                                                        .color(egui::Color32::GRAY),
                                                    );
                                                },
                                            );
                                        }
                                    });
                                }
                            });

                        if let Some(dir) = nav_local {
                            self.local_dir = dir;
                            self.refresh_local_dir();
                        }
                        if let Some(file_path) = upload_local {
                            self.start_upload_file(file_path);
                        }
                    }
                }

                // Active & recent transfer progress list
                if !self.transfers.is_empty() {
                    ui.separator();
                    ui.horizontal(|ui| {
                        ui.label(egui::RichText::new("Status Transfer").strong());
                        if ui.small_button("Bersihkan").clicked() {
                            self.transfers.retain(|t| !t.done);
                        }
                    });
                    egui::ScrollArea::vertical()
                        .id_salt("cfrd_transfers_scroll")
                        .max_height(110.0)
                        .show(ui, |ui| {
                            for tr in &self.transfers {
                                let dir_tag = if tr.is_upload { "↑ Upload" } else { "↓ Unduh" };
                                let frac = if tr.total == 0 {
                                    if tr.done { 1.0 } else { 0.0 }
                                } else {
                                    (tr.transferred as f32 / tr.total as f32).clamp(0.0, 1.0)
                                };
                                ui.label(format!(
                                    "{dir_tag}: {} ({} / {})",
                                    tr.file_name,
                                    format_bytes(tr.transferred),
                                    format_bytes(tr.total)
                                ));
                                if !tr.done {
                                    ui.add(
                                        egui::ProgressBar::new(frac)
                                            .show_percentage()
                                            .animate(true),
                                    );
                                } else if let Some(err) = &tr.error {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(240, 95, 95),
                                        format!("Gagal: {err}"),
                                    );
                                } else if let Some(saved) = &tr.saved_path {
                                    ui.colored_label(
                                        egui::Color32::from_rgb(100, 215, 140),
                                        format!("Selesai -> {saved}"),
                                    );
                                }
                            }
                        });
                }
            });

        self.show_file_panel = open;
    }
}

fn resolve_default_local_dir(config_dir: Option<&Path>) -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let sd_dl = PathBuf::from("/storage/emulated/0/Download");
        if sd_dl.is_dir() {
            return sd_dl;
        }
        let sd = PathBuf::from("/storage/emulated/0");
        if sd.is_dir() {
            return sd;
        }
        if let Some(cfg) = config_dir {
            return cfg.to_path_buf();
        }
        PathBuf::from("/")
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = config_dir;
        dirs::home_dir().unwrap_or_else(|| PathBuf::from("."))
    }
}

fn resolve_default_download_dir(config_dir: Option<&Path>) -> PathBuf {
    #[cfg(target_os = "android")]
    {
        let sd_dl = PathBuf::from("/storage/emulated/0/Download");
        if sd_dl.is_dir() {
            // Verify write access before using public Download directory
            let probe = sd_dl.join(".cfrd_probe");
            if std::fs::write(&probe, b"").is_ok() {
                let _ = std::fs::remove_file(&probe);
                return sd_dl;
            }
        }
        if let Some(cfg) = config_dir {
            let p = cfg.join("downloads");
            let _ = std::fs::create_dir_all(&p);
            return p;
        }
        PathBuf::from("/data/local/tmp")
    }
    #[cfg(not(target_os = "android"))]
    {
        let _ = config_dir;
        dirs::download_dir()
            .or_else(|| dirs::home_dir().map(|h| h.join("Downloads")))
            .unwrap_or_else(|| PathBuf::from("."))
    }
}

fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = 1024.0 * 1024.0;
    const GB: f64 = 1024.0 * 1024.0 * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.2} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

impl eframe::App for CfrdApp {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        self.frame_text_edit_focused = false;
        self.poll_network_events(ctx);
        self.apply_safe_area_panels(ctx);

        match self.state.clone() {
            ConnectionState::Disconnected | ConnectionState::Connecting(_) => {
                self.render_login_screen(ctx);
            }
            ConnectionState::Connected {
                hostname,
                display_backend,
            } => {
                self.render_remote_session(ctx, hostname, display_backend);
            }
        }

        self.sync_platform_keyboard();
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.disconnect();
    }
}
