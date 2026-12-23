use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use cfrd_protocol::{FileEntry, InputEvent, KeyCode, VideoCodec};
use eframe::egui;
use tokio::sync::mpsc;

use crate::clipboard;
use crate::config::{ClientProfile, ConnectionMode};
use crate::i18n::{install_cjk_fallback_font, Language};
use crate::input::{InputTranslator, TouchPointerMode, TouchVisualKind};
use crate::network::{
    spawn_network_session, ConnectParams, FrameQueue, FrameUpdate, NetworkCommand, NetworkEvent,
};
use crate::tailscale::{
    build_peer_ws_url, query_local_tailscale_status, TailscaleStatus,
};
use crate::updater::{
    build_github_issue_url, check_github_update, format_bug_report_markdown, open_external_url,
    BugReportDraft, UpdateCheckState, UpdateInfo, DEVELOPER_HANDLE, DEVELOPER_NAME, GITHUB_URL,
    KOFI_URL, PAYPAL_URL, RELEASES_URL,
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

struct SessionTabState {
    id: u64,
    server_url: String,
    password: String,
    connection_mode: ConnectionMode,
    cf_access_client_id: String,
    cf_access_client_secret: String,
    profile_name_draft: String,

    state: ConnectionState,
    status_message: Option<String>,
    is_error: bool,

    cmd_tx: Option<mpsc::UnboundedSender<NetworkCommand>>,
    event_rx: mpsc::UnboundedReceiver<NetworkEvent>,
    event_tx: mpsc::UnboundedSender<NetworkEvent>,
    frame_queue: FrameQueue,
    texture: Option<egui::TextureHandle>,
    frame_size: (usize, usize),

    rtt_ms: Option<u64>,
    fps_counter: u32,
    bytes_counter: usize,
    stats_window_start: Instant,
    current_fps: f32,
    current_kbps: f32,

    view_zoom: f32,
    view_pan: egui::Vec2,

    remote_locked: bool,
    lock_message: String,
    ubuntu_password: String,
    unlock_in_progress: bool,
    unlock_feedback: Option<(bool, String)>,

    was_authenticated_once: bool,
    reconnect_attempt: u32,
    next_reconnect_at: Option<Instant>,

    last_sent_viewport: Option<(u32, u32)>,
    pending_viewport: Option<((u32, u32), Instant)>,

    clipboard_editor_text: String,
    last_synced_clipboard: String,
    clipboard_notice: Option<String>,

    remote_dir: String,
    remote_parent: Option<String>,
    remote_entries: Vec<FileEntry>,
    remote_list_error: Option<String>,
    remote_list_loading: bool,
    transfers: Vec<TransferStatus>,
}

impl SessionTabState {
    fn new_blank(id: u64, default_mode: ConnectionMode) -> Self {
        let (event_tx, event_rx) = mpsc::unbounded_channel();
        Self {
            id,
            server_url: String::new(),
            password: String::new(),
            connection_mode: default_mode,
            cf_access_client_id: String::new(),
            cf_access_client_secret: String::new(),
            profile_name_draft: String::new(),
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
            view_zoom: 1.0,
            view_pan: egui::Vec2::ZERO,
            remote_locked: false,
            lock_message: String::new(),
            ubuntu_password: String::new(),
            unlock_in_progress: false,
            unlock_feedback: None,
            was_authenticated_once: false,
            reconnect_attempt: 0,
            next_reconnect_at: None,
            last_sent_viewport: None,
            pending_viewport: None,
            clipboard_editor_text: String::new(),
            last_synced_clipboard: String::new(),
            clipboard_notice: None,
            remote_dir: String::new(),
            remote_parent: None,
            remote_entries: Vec::new(),
            remote_list_error: None,
            remote_list_loading: false,
            transfers: Vec::new(),
        }
    }

    fn tab_label(&self, lang: Language) -> String {
        match &self.state {
            ConnectionState::Connected { hostname, .. } if !hostname.trim().is_empty() => {
                hostname.clone()
            }
            _ => {
                if !self.profile_name_draft.trim().is_empty() {
                    self.profile_name_draft.trim().to_string()
                } else if !self.server_url.trim().is_empty() {
                    self.server_url
                        .trim()
                        .trim_start_matches("wss://")
                        .trim_start_matches("ws://")
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .split('/')
                        .next()
                        .unwrap_or("Server")
                        .to_string()
                } else {
                    lang.tr("Sesi Baru", "New Session", "新会话").to_string()
                }
            }
        }
    }

    fn disconnect_quietly(&mut self) {
        if let Some(tx) = self.cmd_tx.take() {
            let _ = tx.send(NetworkCommand::Disconnect);
        }
        self.state = ConnectionState::Disconnected;
    }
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
    #[allow(dead_code)]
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

    // Unified hideable HUD, toast notification, draggable D-Pad & dynamic viewport resolution
    hud_hidden: bool,
    hud_toast: Option<(String, Instant)>,
    dpad_pos: Option<egui::Pos2>,
    dpad_dragging: bool,
    last_sent_viewport: Option<(u32, u32)>,
    pending_viewport: Option<((u32, u32), Instant)>,

    // Multi-Tab Session Manager (connect & switch between multiple servers simultaneously)
    active_tab_id: u64,
    next_tab_id: u64,
    bg_sessions: Vec<SessionTabState>,

    // GitHub Auto-Update, About Developer, Usage Guide & Bug Reporter panels
    update_state: Arc<Mutex<UpdateCheckState>>,
    update_banner_dismissed: bool,
    show_about_panel: bool,
    show_guide_panel: bool,
    show_bug_report_panel: bool,
    bug_title: String,
    bug_description: String,
    bug_category: usize,
    bug_include_sysinfo: bool,
    bug_feedback_msg: Option<String>,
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
        install_cjk_fallback_font(&cc.egui_ctx);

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
            hud_hidden: false,
            hud_toast: None,
            dpad_pos: None,
            dpad_dragging: false,
            last_sent_viewport: None,
            pending_viewport: None,
            active_tab_id: 1,
            next_tab_id: 2,
            bg_sessions: Vec::new(),
            update_state: Arc::new(Mutex::new(UpdateCheckState::Idle)),
            update_banner_dismissed: false,
            show_about_panel: false,
            show_guide_panel: false,
            show_bug_report_panel: false,
            bug_title: String::new(),
            bug_description: String::new(),
            bug_category: 0,
            bug_include_sysinfo: true,
            bug_feedback_msg: None,
        };
        app.refresh_local_dir();
        app.trigger_update_check(&cc.egui_ctx);
        app
    }

    fn open_url(&self, ctx: &egui::Context, url: &str) {
        if let Some(hook) = &self.hooks.open_url {
            hook(url);
            return;
        }
        if !open_external_url(url) {
            ctx.open_url(egui::OpenUrl::new_tab(url));
        }
    }

    fn build_bug_report_draft(&self) -> BugReportDraft {
        const CATEGORIES: [&str; 5] = [
            "Connection / Tunnel",
            "Display / FPS / Resolution",
            "Keyboard / Touch / Mouse",
            "Clipboard / File Transfer",
            "Auto-Start / UI / Other",
        ];
        let cat = CATEGORIES
            .get(self.bug_category)
            .copied()
            .unwrap_or("General");
        let conn_state = match &self.state {
            ConnectionState::Disconnected => "Disconnected".to_string(),
            ConnectionState::Connecting(_) => "Connecting".to_string(),
            ConnectionState::Connected {
                display_backend, ..
            } => format!("Connected ({display_backend})"),
        };
        let last_err = if self.is_error {
            self.status_message.clone()
        } else {
            None
        };
        let transport = match self.profile.connection_mode {
            ConnectionMode::Cloudflare => "Cloudflare Tunnel",
            ConnectionMode::Tailscale => "Tailscale Direct P2P",
        };
        let display_info = if self.frame_size.0 > 0 && self.frame_size.1 > 0 {
            format!(
                "{}x{} (scale {}%, fps {}, quality {}, codec {:?})",
                self.frame_size.0,
                self.frame_size.1,
                self.profile.scale_percent,
                self.profile.max_fps,
                self.profile.quality,
                self.profile.codec
            )
        } else {
            format!(
                "scale {}%, fps {}, quality {}, codec {:?}",
                self.profile.scale_percent,
                self.profile.max_fps,
                self.profile.quality,
                self.profile.codec
            )
        };
        BugReportDraft {
            title: self.bug_title.clone(),
            category: cat.to_string(),
            description: self.bug_description.clone(),
            include_system_info: self.bug_include_sysinfo,
            app_version: env!("CARGO_PKG_VERSION").to_string(),
            language: self.profile.language.short_label().to_string(),
            connection_state: conn_state,
            transport_mode: transport.to_string(),
            display_info,
            last_error: last_err,
        }
    }

    fn render_bug_report_panel(&mut self, ctx: &egui::Context, is_mobile_ui: bool) {
        let lang = self.profile.language;
        let mut open = self.show_bug_report_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 28.0).clamp(260.0, 440.0)
        } else {
            490.0
        };
        let mut submit_github = false;
        let mut copy_report = false;

        let categories = [
            lang.tr("Koneksi / Tunnel", "Connection / Tunnel", "连接 / 隧道"),
            lang.tr("Layar / FPS / Resolusi", "Display / FPS / Resolution", "画面 / 帧率 / 分辨率"),
            lang.tr("Keyboard / Touch / Mouse", "Keyboard / Touch / Mouse", "键盘 / 触控 / 鼠标"),
            lang.tr("Clipboard / Transfer File", "Clipboard / File Transfer", "剪贴板 / 文件传输"),
            lang.tr("Auto-Start / UI / Lainnya", "Auto-Start / UI / Other", "开机自启 / 界面 / 其他"),
        ];

        egui::Window::new(lang.tr(
            "Laporkan Bug ke GitHub",
            "Report Bug to GitHub",
            "向 GitHub 报告问题",
        ))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .default_width(max_w)
        .max_width(max_w)
        .show(ctx, |ui| {
            ui.label(
                egui::RichText::new(lang.tr(
                    "Laporan akan langsung membuka halaman GitHub Issues dengan detail otomatis terisi (tanpa password atau token).",
                    "Submits directly to GitHub Issues with pre-filled details (never includes passwords or tokens).",
                    "将直接打开已自动填充详情的 GitHub Issues 页面（绝不包含密码或令牌）。",
                ))
                .small()
                .color(egui::Color32::from_gray(175)),
            );
            ui.add_space(8.0);

            ui.label(
                egui::RichText::new(lang.tr("Kategori Bug", "Bug Category", "问题分类")).strong(),
            );
            ui.horizontal_wrapped(|ui| {
                for (idx, label) in categories.iter().enumerate() {
                    ui.selectable_value(&mut self.bug_category, idx, *label);
                }
            });
            ui.add_space(6.0);

            ui.label(
                egui::RichText::new(lang.tr("Judul Singkat", "Short Title", "简短标题")).strong(),
            );
            ui.add(
                egui::TextEdit::singleline(&mut self.bug_title)
                    .hint_text(lang.tr(
                        "Contoh: Layar freeze saat ganti orientasi",
                        "e.g. Screen freezes after rotating tablet",
                        "例如：旋转屏幕后画面卡住",
                    ))
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);

            ui.label(
                egui::RichText::new(lang.tr(
                    "Deskripsi & Langkah Reproduksi",
                    "Description & Steps to Reproduce",
                    "问题描述与复现步骤",
                ))
                .strong(),
            );
            ui.add(
                egui::TextEdit::multiline(&mut self.bug_description)
                    .hint_text(lang.tr(
                        "Jelaskan apa yang terjadi dan bagaimana cara memicu bug ini...",
                        "Explain what happened and how to reproduce the issue...",
                        "请描述发生了什么问题以及如何复现...",
                    ))
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
            ui.add_space(6.0);

            ui.checkbox(
                &mut self.bug_include_sysinfo,
                lang.tr(
                    "Sertakan info sistem otomatis (versi, OS, resolusi, error terakhir)",
                    "Attach automatic system diagnostics (version, OS, resolution, last error)",
                    "附带自动系统诊断信息（版本、系统、分辨率、最近错误）",
                ),
            );

            if let Some(msg) = &self.bug_feedback_msg {
                ui.add_space(4.0);
                ui.colored_label(egui::Color32::from_rgb(100, 220, 145), msg);
            }

            ui.add_space(10.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(
                        egui::RichText::new(lang.tr(
                            "Kirim ke GitHub Issues",
                            "Send to GitHub Issues",
                            "发送到 GitHub Issues",
                        ))
                        .strong(),
                    )
                    .clicked()
                {
                    submit_github = true;
                }
                if ui
                    .button(lang.tr("Salin Laporan", "Copy Report", "复制报告"))
                    .clicked()
                {
                    copy_report = true;
                }
            });
        });

        self.show_bug_report_panel = open;

        if submit_github {
            let draft = self.build_bug_report_draft();
            let issue_url = build_github_issue_url(&draft);
            self.open_url(ctx, &issue_url);
            self.bug_feedback_msg = Some(
                lang.tr(
                    "Halaman GitHub Issues dibuka! Klik 'Submit new issue' di browser.",
                    "GitHub Issues opened! Click 'Submit new issue' in your browser.",
                    "已打开 GitHub Issues 页面！请在浏览器中点击“Submit new issue”。",
                )
                .to_string(),
            );
        } else if copy_report {
            let draft = self.build_bug_report_draft();
            let md = format_bug_report_markdown(&draft);
            ctx.copy_text(md.clone());
            let _ = clipboard::set_local_text(&md);
            self.bug_feedback_msg = Some(
                lang.tr(
                    "Laporan bug disalin ke clipboard.",
                    "Bug report copied to clipboard.",
                    "问题报告已复制到剪贴板。",
                )
                .to_string(),
            );
        }
    }

    fn active_tab_label(&self) -> String {
        let lang = self.profile.language;
        match &self.state {
            ConnectionState::Connected { hostname, .. } if !hostname.trim().is_empty() => {
                hostname.clone()
            }
            _ => {
                if !self.profile_name_draft.trim().is_empty() {
                    self.profile_name_draft.trim().to_string()
                } else if !self.profile.server_url.trim().is_empty() {
                    self.profile
                        .server_url
                        .trim()
                        .trim_start_matches("wss://")
                        .trim_start_matches("ws://")
                        .trim_start_matches("https://")
                        .trim_start_matches("http://")
                        .split('/')
                        .next()
                        .unwrap_or("Server")
                        .to_string()
                } else {
                    lang.tr("Sesi Baru", "New Session", "新会话").to_string()
                }
            }
        }
    }

    fn swap_active_with_bg(&mut self, bg_idx: usize) {
        if bg_idx >= self.bg_sessions.len() {
            return;
        }
        // Release any held keys on current session before leaving it
        if let Some(tx) = &self.cmd_tx {
            let _ = tx.send(NetworkCommand::Input(InputEvent::ReleaseAllKeys));
        }
        self.input_translator.reset();
        self.sticky_ctrl = false;
        self.sticky_shift = false;
        self.sticky_alt = false;
        self.show_quick_type = false;

        let bg = &mut self.bg_sessions[bg_idx];
        std::mem::swap(&mut self.active_tab_id, &mut bg.id);
        std::mem::swap(&mut self.profile.server_url, &mut bg.server_url);
        std::mem::swap(&mut self.password, &mut bg.password);
        std::mem::swap(&mut self.profile.connection_mode, &mut bg.connection_mode);
        std::mem::swap(&mut self.profile.cf_access_client_id, &mut bg.cf_access_client_id);
        std::mem::swap(&mut self.cf_access_client_secret, &mut bg.cf_access_client_secret);
        std::mem::swap(&mut self.profile_name_draft, &mut bg.profile_name_draft);

        std::mem::swap(&mut self.state, &mut bg.state);
        std::mem::swap(&mut self.status_message, &mut bg.status_message);
        std::mem::swap(&mut self.is_error, &mut bg.is_error);

        std::mem::swap(&mut self.cmd_tx, &mut bg.cmd_tx);
        std::mem::swap(&mut self.event_rx, &mut bg.event_rx);
        std::mem::swap(&mut self.event_tx, &mut bg.event_tx);
        std::mem::swap(&mut self.frame_queue, &mut bg.frame_queue);
        std::mem::swap(&mut self.texture, &mut bg.texture);
        std::mem::swap(&mut self.frame_size, &mut bg.frame_size);

        std::mem::swap(&mut self.rtt_ms, &mut bg.rtt_ms);
        std::mem::swap(&mut self.fps_counter, &mut bg.fps_counter);
        std::mem::swap(&mut self.bytes_counter, &mut bg.bytes_counter);
        std::mem::swap(&mut self.stats_window_start, &mut bg.stats_window_start);
        std::mem::swap(&mut self.current_fps, &mut bg.current_fps);
        std::mem::swap(&mut self.current_kbps, &mut bg.current_kbps);

        std::mem::swap(&mut self.view_zoom, &mut bg.view_zoom);
        std::mem::swap(&mut self.view_pan, &mut bg.view_pan);

        std::mem::swap(&mut self.remote_locked, &mut bg.remote_locked);
        std::mem::swap(&mut self.lock_message, &mut bg.lock_message);
        std::mem::swap(&mut self.ubuntu_password, &mut bg.ubuntu_password);
        std::mem::swap(&mut self.unlock_in_progress, &mut bg.unlock_in_progress);
        std::mem::swap(&mut self.unlock_feedback, &mut bg.unlock_feedback);

        std::mem::swap(&mut self.was_authenticated_once, &mut bg.was_authenticated_once);
        std::mem::swap(&mut self.reconnect_attempt, &mut bg.reconnect_attempt);
        std::mem::swap(&mut self.next_reconnect_at, &mut bg.next_reconnect_at);

        std::mem::swap(&mut self.last_sent_viewport, &mut bg.last_sent_viewport);
        std::mem::swap(&mut self.pending_viewport, &mut bg.pending_viewport);

        std::mem::swap(&mut self.clipboard_editor_text, &mut bg.clipboard_editor_text);
        std::mem::swap(&mut self.last_synced_clipboard, &mut bg.last_synced_clipboard);
        std::mem::swap(&mut self.clipboard_notice, &mut bg.clipboard_notice);

        std::mem::swap(&mut self.remote_dir, &mut bg.remote_dir);
        std::mem::swap(&mut self.remote_parent, &mut bg.remote_parent);
        std::mem::swap(&mut self.remote_entries, &mut bg.remote_entries);
        std::mem::swap(&mut self.remote_list_error, &mut bg.remote_list_error);
        std::mem::swap(&mut self.remote_list_loading, &mut bg.remote_list_loading);
        std::mem::swap(&mut self.transfers, &mut bg.transfers);

        self.show_cf_access = !self.profile.cf_access_client_id.trim().is_empty();
        // Force fresh viewport sync when returning to a connected tab
        self.last_sent_viewport = None;
    }

    fn open_new_session_tab(&mut self) {
        let new_id = self.next_tab_id;
        self.next_tab_id += 1;
        let blank = SessionTabState::new_blank(new_id, self.profile.connection_mode);
        self.bg_sessions.push(blank);
        let idx = self.bg_sessions.len() - 1;
        self.swap_active_with_bg(idx);
        self.hud_hidden = false;
    }

    fn close_session_tab(&mut self, tab_id: u64, ctx: &egui::Context) {
        if tab_id == self.active_tab_id {
            if self.fullscreen && self.bg_sessions.is_empty() {
                self.set_fullscreen(ctx, false);
            }
            self.disconnect();
            if !self.bg_sessions.is_empty() {
                let last_idx = self.bg_sessions.len() - 1;
                self.swap_active_with_bg(last_idx);
                let mut closed = self.bg_sessions.remove(last_idx);
                closed.disconnect_quietly();
            }
        } else if let Some(pos) = self.bg_sessions.iter().position(|t| t.id == tab_id) {
            let mut closed = self.bg_sessions.remove(pos);
            closed.disconnect_quietly();
        }
    }

    fn poll_background_sessions(&mut self) {
        for bg in &mut self.bg_sessions {
            // Keep background frame queue bounded so inactive tabs use negligible memory
            if let Ok(mut q) = bg.frame_queue.lock() {
                if q.len() > 2 {
                    let latest = q.pop();
                    q.clear();
                    if let Some(item) = latest {
                        q.push(item);
                    }
                }
            }
            while let Ok(ev) = bg.event_rx.try_recv() {
                match ev {
                    NetworkEvent::Connecting(url) => {
                        bg.state = ConnectionState::Connecting(url);
                    }
                    NetworkEvent::Connected {
                        hostname,
                        display_backend,
                        width,
                        height,
                    } => {
                        bg.state = ConnectionState::Connected {
                            hostname,
                            display_backend,
                        };
                        bg.frame_size = (width as usize, height as usize);
                        bg.status_message = None;
                        bg.is_error = false;
                        bg.was_authenticated_once = true;
                        bg.reconnect_attempt = 0;
                        bg.next_reconnect_at = None;
                    }
                    NetworkEvent::FrameReady { compressed_bytes } => {
                        bg.fps_counter += 1;
                        bg.bytes_counter += compressed_bytes;
                        let elapsed = bg.stats_window_start.elapsed().as_secs_f32();
                        if elapsed >= 1.0 {
                            bg.current_fps = bg.fps_counter as f32 / elapsed;
                            bg.current_kbps = (bg.bytes_counter as f32 / 1024.0) / elapsed;
                            bg.fps_counter = 0;
                            bg.bytes_counter = 0;
                            bg.stats_window_start = Instant::now();
                        }
                    }
                    NetworkEvent::RttMs(ms) => {
                        bg.rtt_ms = Some(ms);
                    }
                    NetworkEvent::SessionState { locked, message } => {
                        bg.remote_locked = locked;
                        bg.lock_message = message;
                    }
                    NetworkEvent::UnlockResult { ok, message } => {
                        bg.unlock_in_progress = false;
                        bg.unlock_feedback = Some((ok, message));
                        if ok {
                            bg.remote_locked = false;
                        }
                    }
                    NetworkEvent::ClipboardReceived(text) => {
                        bg.last_synced_clipboard = text.clone();
                        bg.clipboard_editor_text = text;
                    }
                    NetworkEvent::FileList {
                        path,
                        parent_path,
                        entries,
                        error,
                    } => {
                        bg.remote_dir = path;
                        bg.remote_parent = parent_path;
                        bg.remote_entries = entries;
                        bg.remote_list_error = error;
                        bg.remote_list_loading = false;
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
                        if let Some(tr) = bg
                            .transfers
                            .iter_mut()
                            .find(|t| t.transfer_id == transfer_id)
                        {
                            tr.transferred = transferred;
                            tr.total = total;
                            tr.done = done;
                            tr.saved_path = saved_path;
                            tr.error = error;
                        } else {
                            bg.transfers.push(TransferStatus {
                                transfer_id,
                                is_upload,
                                file_name,
                                transferred,
                                total,
                                done,
                                saved_path,
                                error,
                            });
                        }
                    }
                    NetworkEvent::Notice(msg) => {
                        bg.status_message = Some(msg);
                    }
                    NetworkEvent::Disconnected {
                        reason,
                        auth_rejected,
                        user_requested,
                    } => {
                        bg.state = ConnectionState::Disconnected;
                        bg.cmd_tx = None;
                        bg.remote_locked = false;
                        bg.status_message = Some(reason);
                        bg.is_error = !user_requested;
                        if auth_rejected || user_requested {
                            bg.was_authenticated_once = false;
                            bg.next_reconnect_at = None;
                        }
                    }
                }
            }
        }
    }

    fn render_session_tab_bar(&mut self, ctx: &egui::Context) {
        let is_connected = matches!(self.state, ConnectionState::Connected { .. });
        if self.bg_sessions.is_empty() || (is_connected && self.hud_hidden) {
            return;
        }
        let lang = self.profile.language;
        let mut switch_to_id: Option<u64> = None;
        let mut close_id: Option<u64> = None;
        let mut open_new = false;

        // Collect tab summaries ordered by creation id for stable tab order
        let mut tabs: Vec<(u64, String, egui::Color32, bool)> =
            Vec::with_capacity(self.bg_sessions.len() + 1);
        let state_dot = |st: &ConnectionState| -> egui::Color32 {
            match st {
                ConnectionState::Connected { .. } => egui::Color32::from_rgb(76, 217, 100),
                ConnectionState::Connecting(_) => egui::Color32::from_rgb(245, 185, 65),
                ConnectionState::Disconnected => egui::Color32::from_gray(140),
            }
        };
        tabs.push((
            self.active_tab_id,
            self.active_tab_label(),
            state_dot(&self.state),
            true,
        ));
        for bg in &self.bg_sessions {
            tabs.push((bg.id, bg.tab_label(lang), state_dot(&bg.state), false));
        }
        tabs.sort_by_key(|(id, _, _, _)| *id);

        egui::TopBottomPanel::top("cfrd_session_tabs")
            .exact_height(28.0)
            .frame(
                egui::Frame::none()
                    .fill(egui::Color32::from_rgb(18, 22, 30))
                    .inner_margin(egui::Margin::symmetric(6.0, 2.0)),
            )
            .show(ctx, |ui| {
                egui::ScrollArea::horizontal()
                    .id_salt("cfrd_session_tabs_scroll")
                    .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                            for (id, label, dot_color, is_active) in tabs {
                                let bg_col = if is_active {
                                    egui::Color32::from_rgb(35, 58, 92)
                                } else {
                                    egui::Color32::from_rgb(26, 32, 44)
                                };
                                egui::Frame::none()
                                    .fill(bg_col)
                                    .rounding(egui::Rounding::same(6.0))
                                    .inner_margin(egui::Margin::symmetric(7.0, 2.0))
                                    .show(ui, |ui| {
                                        ui.horizontal(|ui| {
                                            ui.spacing_mut().item_spacing = egui::vec2(4.0, 0.0);
                                            ui.label(egui::RichText::new("●").color(dot_color).small());
                                            let short: String = label.chars().take(20).collect();
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new(short)
                                                            .small()
                                                            .strong()
                                                            .color(if is_active {
                                                                egui::Color32::WHITE
                                                            } else {
                                                                egui::Color32::from_gray(195)
                                                            }),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                                && !is_active
                                            {
                                                switch_to_id = Some(id);
                                            }
                                            if ui
                                                .add(
                                                    egui::Button::new(
                                                        egui::RichText::new("×")
                                                            .small()
                                                            .color(egui::Color32::from_gray(170)),
                                                    )
                                                    .frame(false),
                                                )
                                                .clicked()
                                            {
                                                close_id = Some(id);
                                            }
                                        });
                                    });
                            }
                            if ui
                                .small_button(lang.tr("+ Sesi", "+ Tab", "+ 新会话"))
                                .on_hover_text(lang.tr(
                                    "Buka tab sesi baru untuk terhubung ke server lain secara bersamaan",
                                    "Open a new session tab to connect to another server simultaneously",
                                    "打开新会话标签页以同时连接另一台服务器",
                                ))
                                .clicked()
                            {
                                open_new = true;
                            }
                        });
                    });
            });

        if let Some(cid) = close_id {
            self.close_session_tab(cid, ctx);
        } else if let Some(tid) = switch_to_id {
            if let Some(pos) = self.bg_sessions.iter().position(|t| t.id == tid) {
                self.swap_active_with_bg(pos);
            }
        } else if open_new {
            self.open_new_session_tab();
        }
    }

    fn render_guide_panel(&mut self, ctx: &egui::Context, is_mobile_ui: bool) {
        let lang = self.profile.language;
        let mut open = self.show_guide_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 24.0).clamp(260.0, 480.0)
        } else {
            540.0
        };
        let max_h = (ctx.screen_rect().height() - 96.0).clamp(260.0, 560.0);

        egui::Window::new(lang.tr(
            "Panduan Penggunaan & Gestur",
            "Usage & Gesture Guide",
            "使用说明与手势指南",
        ))
        .open(&mut open)
        .collapsible(false)
        .resizable(true)
        .default_width(max_w)
        .max_width(max_w)
        .anchor(egui::Align2::CENTER_CENTER, [0.0, 0.0])
        .show(ctx, |ui| {
            egui::ScrollArea::vertical()
                .max_height(max_h)
                .show(ui, |ui| {
                    ui.label(
                        egui::RichText::new(lang.tr(
                            "1. Gestur Touchscreen (Android / Layar Sentuh)",
                            "1. Touchscreen Gestures (Android / Touch)",
                            "1. 触控手势（Android / 触屏设备）",
                        ))
                        .size(14.5)
                        .strong()
                        .color(egui::Color32::from_rgb(56, 189, 248)),
                    );
                    ui.add_space(4.0);

                    let touch_rows: [(&str, &str); 10] = [
                        (
                            lang.tr("Ketuk 1 jari", "1-Finger Tap", "单指轻触"),
                            lang.tr("Klik Kiri (Left Click)", "Left Click", "鼠标左键点击"),
                        ),
                        (
                            lang.tr("Ketuk 2x (1 jari)", "1-Finger Double-Tap", "单指双击"),
                            lang.tr(
                                "Double-Click (otomatis tepat di piksel yang sama)",
                                "Double-Click (auto-snapped to exact pixel)",
                                "鼠标双击（自动对齐同一像素）",
                            ),
                        ),
                        (
                            lang.tr("Tahan 1 jari (0,45 dtk)", "1-Finger Long-Press (0.45s)", "单指长按 (0.45秒)"),
                            lang.tr(
                                "Klik Kanan (dengan animasi lingkaran indikator)",
                                "Right Click (with visual ring indicator)",
                                "鼠标右键（带指示圆环动画）",
                            ),
                        ),
                        (
                            lang.tr("Ketuk 2 jari", "2-Finger Tap", "双指轻触"),
                            lang.tr("Klik Kanan instan", "Instant Right Click", "快速右键点击"),
                        ),
                        (
                            lang.tr("Geser 1 jari (Zoom 100%)", "1-Finger Drag (100% Zoom)", "单指拖动（100% 缩放）"),
                            lang.tr(
                                "Klik & Tarik (pilih teks, geser jendela, drag-drop)",
                                "Left-Button Drag (select text, move windows)",
                                "左键拖拽（选择文本、移动窗口）",
                            ),
                        ),
                        (
                            lang.tr("Geser 1 jari (Saat Di-Zoom)", "1-Finger Drag (Zoomed In)", "单指拖动（放大状态）"),
                            lang.tr(
                                "Geser layar (Pan) dengan halus; ketuk 2x lalu tahan & geser untuk Drag",
                                "Smoothly pan zoomed view; Double-Tap & Drag for Left-Button Drag",
                                "平滑移动放大画面；双击后按住拖动可执行左键拖拽",
                            ),
                        ),
                        (
                            lang.tr("Cubit 2 jari (Pinch)", "2-Finger Pinch", "双指捏合 / 张开"),
                            lang.tr("Perbesar / perkecil layar (100%–500%)", "Zoom in / out (100%–500%)", "缩放画面（100%–500%）"),
                        ),
                        (
                            lang.tr("Geser 2 jari", "2-Finger Drag", "双指滑动"),
                            lang.tr(
                                "Scroll halaman (Zoom 100%) atau Geser layar (saat di-zoom)",
                                "Smooth page scroll (100% zoom) or Pan (when zoomed)",
                                "页面滚动（100% 缩放）或平移画面（放大状态）",
                            ),
                        ),
                        (
                            lang.tr("Ketuk 3 jari", "3-Finger Tap", "三指轻触"),
                            lang.tr(
                                "Buka / tutup kotak Ketik Cepat (Keyboard)",
                                "Toggle Quick-Type Keyboard bar",
                                "打开 / 关闭快速输入键盘栏",
                            ),
                        ),
                        (
                            lang.tr("Geser dari tepi atas / Ketuk 4 jari", "Top-Edge Swipe Down / 4-Finger Tap", "顶部下滑 / 四指轻触"),
                            lang.tr(
                                "Sembunyikan / munculkan toolbar kontrol",
                                "Hide / reveal the control toolbar",
                                "隐藏 / 显示顶部控制工具栏",
                            ),
                        ),
                    ];

                    egui::Grid::new("cfrd_guide_touch_grid")
                        .num_columns(2)
                        .spacing([12.0, 5.0])
                        .striped(true)
                        .show(ui, |ui| {
                            for (k, v) in touch_rows {
                                ui.label(egui::RichText::new(k).strong());
                                ui.label(v);
                                ui.end_row();
                            }
                        });

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(lang.tr(
                            "2. D-Pad Melayang, Toolbar & Layar Penuh",
                            "2. Floating D-Pad, Toolbar & Fullscreen",
                            "2. 悬浮方向键、工具栏与全屏",
                        ))
                        .size(14.5)
                        .strong()
                        .color(egui::Color32::from_rgb(56, 189, 248)),
                    );
                    ui.add_space(4.0);
                    ui.label(lang.tr(
                        "• D-Pad Kanan Bawah: tombol panah Atas/Bawah/Kiri/Kanan + OK (Enter). Tarik garis atas D-Pad untuk memindahkannya ke mana saja; ketuk 2x garis atas untuk reset posisi.",
                        "• Floating D-Pad: Up/Down/Left/Right arrows + Enter. Drag the top handle (or any corner) to move it anywhere; double-tap the top handle to reset position.",
                        "• 悬浮方向键：上下左右与回车键。拖动顶部横条可任意移动位置；双击顶部横条可复位到右下角。",
                    ));
                    ui.label(lang.tr(
                        "• Tombol Penuh (Fullscreen): menyembunyikan status bar & navigation bar Android agar layar remote tampil penuh dari ujung ke ujung.",
                        "• Fullscreen button: hides Android status & navigation bars for true edge-to-edge viewing.",
                        "• 全屏按钮：隐藏 Android 状态栏和底部导航栏，实现沉浸式全屏。",
                    ));
                    ui.label(lang.tr(
                        "• Sembunyikan Toolbar: klik ▲ (atau Ctrl+Shift+H di Desktop). Munculkan lagi dengan ketuk panah kecil di tengah atas / geser dari tepi atas.",
                        "• Hide Toolbar: click ▲ (or Ctrl+Shift+H on Desktop). Tap the top pull bar or swipe down from the top edge to show it again.",
                        "• 隐藏工具栏：点击 ▲（桌面按 Ctrl+Shift+H）。点击顶部居中拉手或从顶部下滑即可恢复显示。",
                    ));

                    ui.add_space(10.0);
                    ui.separator();
                    ui.add_space(6.0);
                    ui.label(
                        egui::RichText::new(lang.tr(
                            "3. Tips Koneksi, Clipboard & Transfer File",
                            "3. Connection, Clipboard & File Transfer Tips",
                            "3. 连接、剪贴板与文件传输提示",
                        ))
                        .size(14.5)
                        .strong()
                        .color(egui::Color32::from_rgb(56, 189, 248)),
                    );
                    ui.add_space(4.0);
                    ui.label(lang.tr(
                        "• Jalur Koneksi: pilih Cloudflare Tunnel untuk akses instan dari internet mana saja, atau Tailscale (Direct P2P) untuk kecepatan & latensi paling rendah.",
                        "• Transport: use Cloudflare Tunnel for zero-setup access anywhere, or Tailscale Direct P2P for lowest latency.",
                        "• 连接方式：使用 Cloudflare 隧道可随时随地免配置访问，使用 Tailscale 直连可获得最低延迟。",
                    ));
                    ui.label(lang.tr(
                        "• Codec Video: H.264 paling lancar & hemat kuota; Delta Tiles paling tajam untuk membaca teks/coding.",
                        "• Video Codec: H.264 is smoothest & lowest bandwidth; Delta Tiles delivers razor-sharp text for coding/office work.",
                        "• 视频编码：H.264 最流畅省流量；Delta Tiles 文字锐利，适合编程和办公。",
                    ));
                    ui.label(lang.tr(
                        "• Multisesi (Tab): klik '+ Sesi' di toolbar untuk membuka tab koneksi ke server lain secara bersamaan tanpa memutus sesi aktif.",
                        "• Multi-Session Tabs: click '+ Tab' on the toolbar to connect to additional servers simultaneously without disconnecting.",
                        "• 多会话标签页：点击工具栏上的“+ 新会话”可同时连接其他服务器，无需断开当前会话。",
                    ));
                    ui.label(lang.tr(
                        "• Clipboard & File: klik Clip untuk copy-paste 2 arah; klik File (atau Drag & Drop file ke jendela di Desktop) untuk unggah/unduh file.",
                        "• Clipboard & Files: click Clip for two-way copy/paste; click Files (or Drag & Drop onto Desktop window) to upload/download.",
                        "• 剪贴板与文件：点击“剪贴板”可双向复制粘贴；点击“文件”（或在桌面端直接拖拽文件进窗口）即可上传/下载。",
                    ));
                });
        });

        self.show_guide_panel = open;
    }

    fn trigger_update_check(&self, ctx: &egui::Context) {
        if let Ok(mut st) = self.update_state.lock() {
            if matches!(*st, UpdateCheckState::Checking) {
                return;
            }
            *st = UpdateCheckState::Checking;
        }
        let slot = self.update_state.clone();
        let repaint_ctx = ctx.clone();
        self.rt.spawn(async move {
            let next = match check_github_update().await {
                Ok(info) => UpdateCheckState::Ready(info),
                Err(err) => UpdateCheckState::Error(format!("{err:#}")),
            };
            if let Ok(mut st) = slot.lock() {
                *st = next;
            }
            repaint_ctx.request_repaint();
        });
    }

    fn available_update(&self) -> Option<UpdateInfo> {
        let guard = self.update_state.lock().ok()?;
        match &*guard {
            UpdateCheckState::Ready(info) if info.has_update => Some(info.clone()),
            _ => None,
        }
    }

    fn render_about_panel(&mut self, ctx: &egui::Context, is_mobile_ui: bool) {
        let lang = self.profile.language;
        let mut open = self.show_about_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 24.0).clamp(260.0, 460.0)
        } else {
            460.0
        };
        let title = lang.tr(
            "Tentang Developer & Auto-Update",
            "About Developer & Auto-Update",
            "关于开发者与自动更新",
        );

        let mut trigger_recheck = false;
        egui::Window::new(title)
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .default_width(max_w)
            .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
            .show(ctx, |ui| {
                ui.set_max_width(max_w);
                ui.heading(
                    egui::RichText::new(format!(
                        "CFRD v{}",
                        env!("CARGO_PKG_VERSION")
                    ))
                    .strong(),
                );
                ui.label(
                    egui::RichText::new(lang.tr(
                        "Cloudflare Tunnel & Tailscale Remote Desktop (Rust)",
                        "Cloudflare Tunnel & Tailscale Remote Desktop (Rust)",
                        "Cloudflare 隧道与 Tailscale 远程桌面 (Rust)",
                    ))
                    .color(egui::Color32::GRAY),
                );
                ui.add_space(8.0);
                ui.separator();
                ui.add_space(6.0);

                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(lang.tr("Developer:", "Developer:", "开发者:"))
                            .strong(),
                    );
                    ui.label(format!("{DEVELOPER_NAME} ({DEVELOPER_HANDLE})"));
                });
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(lang.tr("Lisensi:", "License:", "许可证:"))
                            .strong(),
                    );
                    ui.label("MIT License (Open Source)");
                });
                ui.add_space(8.0);

                let mut url_to_open: Option<String> = None;
                let mut open_bug_reporter = false;
                ui.horizontal_wrapped(|ui| {
                    if ui.button("GitHub").clicked() {
                        url_to_open = Some(GITHUB_URL.to_string());
                    }
                    if ui.button("Releases").clicked() {
                        url_to_open = Some(RELEASES_URL.to_string());
                    }
                    if ui.button("Ko-fi").clicked() {
                        url_to_open = Some(KOFI_URL.to_string());
                    }
                    if ui.button("PayPal").clicked() {
                        url_to_open = Some(PAYPAL_URL.to_string());
                    }
                    if ui
                        .button(lang.tr("Laporkan Bug", "Report Bug", "报告问题"))
                        .clicked()
                    {
                        open_bug_reporter = true;
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);
                ui.label(
                    egui::RichText::new(lang.tr(
                        "Status Auto-Update (GitHub Releases)",
                        "Auto-Update Status (GitHub Releases)",
                        "自动更新状态（GitHub Releases）",
                    ))
                    .strong(),
                );

                let snap = self
                    .update_state
                    .lock()
                    .map(|g| g.clone())
                    .unwrap_or(UpdateCheckState::Idle);
                match snap {
                    UpdateCheckState::Idle => {
                        ui.label(lang.tr("Belum diperiksa.", "Not checked yet.", "尚未检查。"));
                    }
                    UpdateCheckState::Checking => {
                        ui.horizontal(|ui| {
                            ui.spinner();
                            ui.label(lang.tr(
                                "Memeriksa versi terbaru di GitHub...",
                                "Checking latest version on GitHub...",
                                "正在检查 GitHub 最新版本...",
                            ));
                        });
                    }
                    UpdateCheckState::Ready(info) => {
                        if info.has_update {
                            ui.colored_label(
                                egui::Color32::from_rgb(80, 220, 140),
                                format!(
                                    "{} {} ({} v{})",
                                    lang.tr(
                                        "Update tersedia:",
                                        "Update available:",
                                        "发现新版本:",
                                    ),
                                    info.latest_tag,
                                    lang.tr("saat ini", "current", "当前"),
                                    info.current_version
                                ),
                            );
                            ui.add_space(4.0);
                            ui.horizontal_wrapped(|ui| {
                                if ui
                                    .button(
                                        egui::RichText::new(lang.tr(
                                            "Unduh Update",
                                            "Download Update",
                                            "下载更新",
                                        ))
                                        .strong(),
                                    )
                                    .clicked()
                                {
                                    url_to_open = Some(info.download_url.clone());
                                }
                                if ui
                                    .button(lang.tr(
                                        "Catatan Rilis",
                                        "Release Notes",
                                        "发布说明",
                                    ))
                                    .clicked()
                                {
                                    url_to_open = Some(info.release_url.clone());
                                }
                            });
                        } else {
                            ui.colored_label(
                                egui::Color32::from_rgb(100, 210, 140),
                                format!(
                                    "{} (v{})",
                                    lang.tr(
                                        "Aplikasi sudah versi terbaru!",
                                        "You are on the latest version!",
                                        "已是最新版本！",
                                    ),
                                    info.current_version
                                ),
                            );
                        }
                    }
                    UpdateCheckState::Error(err) => {
                        ui.colored_label(
                            egui::Color32::from_rgb(240, 175, 70),
                            format!(
                                "{}: {err}",
                                lang.tr(
                                    "Gagal memeriksa update",
                                    "Update check failed",
                                    "检查更新失败",
                                )
                            ),
                        );
                    }
                }

                ui.add_space(8.0);
                if ui
                    .button(lang.tr(
                        "Cek Update Sekarang",
                        "Check for Updates",
                        "立即检查更新",
                    ))
                    .clicked()
                {
                    trigger_recheck = true;
                }
                if let Some(u) = url_to_open {
                    self.open_url(ctx, &u);
                }
                if open_bug_reporter {
                    self.show_bug_report_panel = true;
                    self.bug_feedback_msg = None;
                }
            });

        self.show_about_panel = open;
        if trigger_recheck {
            self.update_banner_dismissed = false;
            self.trigger_update_check(ctx);
        }
    }

    #[inline]
    fn tr(&self, id: &'static str, en: &'static str, zh: &'static str) -> &'static str {
        self.profile.language.tr(id, en, zh)
    }

    fn set_fullscreen(&mut self, ctx: &egui::Context, enable: bool) {
        self.fullscreen = enable;
        self.last_sent_viewport = None;
        #[cfg(not(target_os = "android"))]
        ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(enable));
        if let Some(cb) = &self.hooks.set_fullscreen {
            cb(enable);
        }
        ctx.request_repaint();
    }

    fn toggle_hud_hidden(&mut self, ctx: &egui::Context) {
        self.hud_hidden = !self.hud_hidden;
        if self.hud_hidden {
            self.show_quick_type = false;
            let msg = self.tr(
                "Toolbar disembunyikan. Tekan Ctrl+Shift+H (Desktop) atau geser ke bawah dari tepi atas / ketuk panah atas (Android) untuk memunculkan lagi.",
                "Toolbar hidden. Press Ctrl+Shift+H (Desktop) or swipe down from the top edge / tap top handle (Android) to show it again.",
                "工具栏已隐藏。按 Ctrl+Shift+H（桌面）或从屏幕顶部下滑 / 点击顶部拉手（Android）即可重新显示。",
            );
            self.hud_toast = Some((msg.to_string(), Instant::now()));
        } else {
            self.hud_toast = None;
        }
        ctx.request_repaint();
    }

    fn maybe_sync_viewport_resolution(&mut self, vp_rect: egui::Rect, ppp: f32) {
        let Some(tx) = &self.cmd_tx else {
            return;
        };
        if !self.profile.auto_resolution {
            if self.last_sent_viewport.is_some() {
                self.last_sent_viewport = None;
                self.pending_viewport = None;
                let _ = tx.send(NetworkCommand::SetViewport {
                    width: 0,
                    height: 0,
                });
            }
            return;
        }

        let w_px = (((vp_rect.width() * ppp).round() as u32).clamp(320, 7680)) & !1;
        let h_px = (((vp_rect.height() * ppp).round() as u32).clamp(320, 4320)) & !1;
        let current = (w_px, h_px);

        let significantly_changed = match self.last_sent_viewport {
            None => true,
            Some((lw, lh)) => lw.abs_diff(w_px) >= 16 || lh.abs_diff(h_px) >= 16,
        };
        if !significantly_changed {
            self.pending_viewport = None;
            return;
        }

        let now = Instant::now();
        match self.pending_viewport {
            Some((pend, since)) if pend == current => {
                if since.elapsed() >= Duration::from_millis(280) {
                    self.last_sent_viewport = Some(current);
                    self.pending_viewport = None;
                    let _ = tx.send(NetworkCommand::SetViewport {
                        width: w_px,
                        height: h_px,
                    });
                }
            }
            _ => {
                self.pending_viewport = Some((current, now));
            }
        }
    }

    fn render_bottom_right_dpad(&mut self, ctx: &egui::Context) -> Option<egui::Rect> {
        let lang = self.profile.language;
        let screen = ctx.screen_rect();
        let (top_inset, bottom_inset) = if cfg!(target_os = "android") && !self.fullscreen {
            let ppp = ctx.pixels_per_point().max(0.5);
            self.hooks
                .get_safe_insets
                .as_ref()
                .map(|f| {
                    let ins = f();
                    (
                        (ins[1] / ppp).clamp(0.0, 96.0),
                        (ins[3] / ppp).clamp(0.0, 96.0),
                    )
                })
                .unwrap_or((0.0, 0.0))
        } else {
            (0.0, 0.0)
        };

        // Compact D-Pad footprint (~91x102 dp including subtle top drag pill)
        const DPAD_W: f32 = 92.0;
        const DPAD_H: f32 = 104.0;
        let min_x = screen.min.x + 6.0;
        let min_y = screen.min.y + top_inset + 42.0;
        let max_x = (screen.max.x - DPAD_W - 6.0).max(min_x);
        let max_y = (screen.max.y - DPAD_H - bottom_inset - 8.0).max(min_y);

        let default_pos = egui::pos2(max_x - 4.0, max_y - 2.0);
        let cur_pos = self.dpad_pos.unwrap_or(default_pos);
        let clamped_pos = egui::pos2(cur_pos.x.clamp(min_x, max_x), cur_pos.y.clamp(min_y, max_y));
        if self.dpad_pos.is_some() {
            self.dpad_pos = Some(clamped_pos);
        }

        let mut drag_delta = egui::Vec2::ZERO;
        let mut is_dragging = false;
        let mut reset_pos = false;

        let area_resp = egui::Area::new(egui::Id::new("cfrd_dpad_overlay"))
            .fixed_pos(clamped_pos)
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                egui::Frame::none()
                    .fill(egui::Color32::from_rgba_unmultiplied(15, 20, 32, 82))
                    .stroke(egui::Stroke::new(
                        1.0_f32,
                        egui::Color32::from_rgba_unmultiplied(100, 160, 230, 58),
                    ))
                    .rounding(egui::Rounding::same(11.0))
                    .inner_margin(egui::Margin::same(4.0))
                    .show(ui, |ui| {
                        let btn_size = egui::vec2(26.0, 26.0);
                        ui.spacing_mut().item_spacing = egui::vec2(2.5, 2.5);

                        // Top subtle drag handle pill (drag to move D-Pad; double-tap to reset to corner)
                        let handle_w = btn_size.x * 3.0 + 5.0;
                        let (h_rect, h_resp) = ui.allocate_exact_size(
                            egui::vec2(handle_w, 10.0),
                            egui::Sense::click_and_drag(),
                        );
                        if h_resp.dragged() {
                            drag_delta += h_resp.drag_delta();
                            is_dragging = true;
                        }
                        if h_resp.double_clicked() {
                            reset_pos = true;
                        }
                        let pill_w = 24.0_f32;
                        let pill_rect = egui::Rect::from_center_size(
                            h_rect.center(),
                            egui::vec2(pill_w, 3.0),
                        );
                        let pill_color = if h_resp.dragged() || h_resp.hovered() {
                            egui::Color32::from_rgba_unmultiplied(56, 189, 248, 190)
                        } else {
                            egui::Color32::from_rgba_unmultiplied(203, 213, 225, 115)
                        };
                        ui.painter()
                            .rect_filled(pill_rect, egui::Rounding::same(2.0), pill_color);
                        h_resp.on_hover_text(lang.tr(
                            "Geser untuk memindahkan D-Pad (ketuk 2x untuk reset posisi)",
                            "Drag to move D-Pad (double-tap to reset position)",
                            "拖动可移动方向键（双击重置位置）",
                        ));

                        let draw_corner_drag = |ui: &mut egui::Ui,
                                                drag_delta: &mut egui::Vec2,
                                                is_dragging: &mut bool| {
                            let (_, r) = ui.allocate_exact_size(btn_size, egui::Sense::drag());
                            if r.dragged() {
                                *drag_delta += r.drag_delta();
                                *is_dragging = true;
                            }
                        };

                        let draw_dir_btn = |ui: &mut egui::Ui,
                                            dir: i8,
                                            tooltip: &str,
                                            drag_delta: &mut egui::Vec2,
                                            is_dragging: &mut bool|
                         -> bool {
                            let (rect, resp) =
                                ui.allocate_exact_size(btn_size, egui::Sense::click_and_drag());
                            if resp.dragged() {
                                *drag_delta += resp.drag_delta();
                                *is_dragging = true;
                            }
                            let fill = if resp.is_pointer_button_down_on() && !resp.dragged() {
                                egui::Color32::from_rgba_unmultiplied(56, 189, 248, 175)
                            } else if resp.hovered() {
                                egui::Color32::from_rgba_unmultiplied(45, 62, 92, 135)
                            } else {
                                egui::Color32::from_rgba_unmultiplied(25, 36, 54, 88)
                            };
                            let painter = ui.painter();
                            painter.rect_filled(rect, egui::Rounding::same(6.5), fill);
                            painter.rect_stroke(
                                rect,
                                egui::Rounding::same(6.5),
                                egui::Stroke::new(
                                    1.0_f32,
                                    egui::Color32::from_rgba_unmultiplied(148, 163, 184, 42),
                                ),
                            );

                            let c = rect.center();
                            let r = 5.2_f32;
                            let fg =
                                egui::Color32::from_rgba_unmultiplied(241, 245, 249, 165);
                            match dir {
                                0 => {
                                    painter.add(egui::Shape::convex_polygon(
                                        vec![
                                            egui::pos2(c.x, c.y - r),
                                            egui::pos2(c.x + r, c.y + r * 0.75),
                                            egui::pos2(c.x - r, c.y + r * 0.75),
                                        ],
                                        fg,
                                        egui::Stroke::NONE,
                                    ));
                                }
                                1 => {
                                    painter.add(egui::Shape::convex_polygon(
                                        vec![
                                            egui::pos2(c.x, c.y + r),
                                            egui::pos2(c.x - r, c.y - r * 0.75),
                                            egui::pos2(c.x + r, c.y - r * 0.75),
                                        ],
                                        fg,
                                        egui::Stroke::NONE,
                                    ));
                                }
                                2 => {
                                    painter.add(egui::Shape::convex_polygon(
                                        vec![
                                            egui::pos2(c.x - r, c.y),
                                            egui::pos2(c.x + r * 0.75, c.y - r),
                                            egui::pos2(c.x + r * 0.75, c.y + r),
                                        ],
                                        fg,
                                        egui::Stroke::NONE,
                                    ));
                                }
                                3 => {
                                    painter.add(egui::Shape::convex_polygon(
                                        vec![
                                            egui::pos2(c.x + r, c.y),
                                            egui::pos2(c.x - r * 0.75, c.y + r),
                                            egui::pos2(c.x - r * 0.75, c.y - r),
                                        ],
                                        fg,
                                        egui::Stroke::NONE,
                                    ));
                                }
                                _ => {
                                    painter.circle_filled(
                                        c,
                                        3.8,
                                        egui::Color32::from_rgba_unmultiplied(
                                            56, 189, 248, 175,
                                        ),
                                    );
                                }
                            }
                            let clicked = resp.on_hover_text(tooltip).clicked();
                            clicked && !*is_dragging
                        };

                        let mut send_key: Option<KeyCode> = None;

                        // Row 1: [drag] [▲] [drag]
                        ui.horizontal(|ui| {
                            draw_corner_drag(ui, &mut drag_delta, &mut is_dragging);
                            if draw_dir_btn(
                                ui,
                                0,
                                lang.tr("Atas (Arrow Up)", "Up (Arrow Up)", "上 (方向上)"),
                                &mut drag_delta,
                                &mut is_dragging,
                            ) {
                                send_key = Some(KeyCode::ArrowUp);
                            }
                            draw_corner_drag(ui, &mut drag_delta, &mut is_dragging);
                        });
                        // Row 2: [◀] [●] [▶]
                        ui.horizontal(|ui| {
                            if draw_dir_btn(
                                ui,
                                2,
                                lang.tr("Kiri (Arrow Left)", "Left (Arrow Left)", "左 (方向左)"),
                                &mut drag_delta,
                                &mut is_dragging,
                            ) {
                                send_key = Some(KeyCode::ArrowLeft);
                            }
                            if draw_dir_btn(
                                ui,
                                4,
                                lang.tr("OK / Enter", "OK / Enter", "确认 / 回车"),
                                &mut drag_delta,
                                &mut is_dragging,
                            ) {
                                send_key = Some(KeyCode::Enter);
                            }
                            if draw_dir_btn(
                                ui,
                                3,
                                lang.tr(
                                    "Kanan (Arrow Right)",
                                    "Right (Arrow Right)",
                                    "右 (方向右)",
                                ),
                                &mut drag_delta,
                                &mut is_dragging,
                            ) {
                                send_key = Some(KeyCode::ArrowRight);
                            }
                        });
                        // Row 3: [drag] [▼] [drag]
                        ui.horizontal(|ui| {
                            draw_corner_drag(ui, &mut drag_delta, &mut is_dragging);
                            if draw_dir_btn(
                                ui,
                                1,
                                lang.tr("Bawah (Arrow Down)", "Down (Arrow Down)", "下 (方向下)"),
                                &mut drag_delta,
                                &mut is_dragging,
                            ) {
                                send_key = Some(KeyCode::ArrowDown);
                            }
                            draw_corner_drag(ui, &mut drag_delta, &mut is_dragging);
                        });

                        if let Some(k) = send_key {
                            self.send_key_with_sticky(k);
                        }
                    });
            });

        if reset_pos {
            self.dpad_pos = None;
            self.dpad_dragging = false;
        } else if is_dragging {
            let next = clamped_pos + drag_delta;
            self.dpad_pos = Some(egui::pos2(
                next.x.clamp(min_x, max_x),
                next.y.clamp(min_y, max_y),
            ));
            self.dpad_dragging = true;
            ctx.request_repaint();
        } else {
            self.dpad_dragging = false;
        }

        Some(area_resp.response.rect)
    }

    fn render_hidden_hud_controls(&mut self, ctx: &egui::Context) -> Option<egui::Rect> {
        // Subtle top-center pull handle so the user can also 1-tap to unhide HUD
        let resp = egui::Area::new(egui::Id::new("cfrd_hud_pull_handle"))
            .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 2.0))
            .order(egui::Order::Foreground)
            .show(ctx, |ui| {
                let (rect, btn) =
                    ui.allocate_exact_size(egui::vec2(58.0, 16.0), egui::Sense::click());
                let fill = if btn.hovered() {
                    egui::Color32::from_rgba_unmultiplied(56, 189, 248, 190)
                } else {
                    egui::Color32::from_rgba_unmultiplied(30, 41, 59, 130)
                };
                ui.painter()
                    .rect_filled(rect, egui::Rounding::same(8.0), fill);
                let c = rect.center();
                ui.painter().add(egui::Shape::convex_polygon(
                    vec![
                        egui::pos2(c.x, c.y + 3.5),
                        egui::pos2(c.x - 5.5, c.y - 2.5),
                        egui::pos2(c.x + 5.5, c.y - 2.5),
                    ],
                    egui::Color32::from_rgba_unmultiplied(241, 245, 249, 210),
                    egui::Stroke::NONE,
                ));
                if btn
                    .on_hover_text(self.tr(
                        "Tampilkan Toolbar (Ctrl+Shift+H)",
                        "Show Toolbar (Ctrl+Shift+H)",
                        "显示工具栏 (Ctrl+Shift+H)",
                    ))
                    .clicked()
                {
                    self.hud_hidden = false;
                    self.hud_toast = None;
                }
            });
        let handle_rect = Some(resp.response.rect);

        // Auto-fading notification toast for 5.5 seconds after hiding HUD
        if let Some((msg, shown_at)) = self.hud_toast.clone() {
            let elapsed = shown_at.elapsed().as_secs_f32();
            if elapsed < 5.5 {
                let alpha_f = if elapsed > 4.5 {
                    (5.5 - elapsed).clamp(0.0, 1.0)
                } else {
                    1.0
                };
                let bg_a = (225.0 * alpha_f) as u8;
                let fg_a = (245.0 * alpha_f) as u8;
                egui::Area::new(egui::Id::new("cfrd_hud_toast"))
                    .anchor(egui::Align2::CENTER_TOP, egui::vec2(0.0, 26.0))
                    .order(egui::Order::Tooltip)
                    .interactable(false)
                    .show(ctx, |ui| {
                        let max_w = (ctx.screen_rect().width() - 32.0).clamp(240.0, 560.0);
                        egui::Frame::none()
                            .fill(egui::Color32::from_rgba_unmultiplied(15, 23, 42, bg_a))
                            .stroke(egui::Stroke::new(
                                1.2_f32,
                                egui::Color32::from_rgba_unmultiplied(56, 189, 248, bg_a),
                            ))
                            .rounding(egui::Rounding::same(10.0))
                            .inner_margin(egui::Margin::symmetric(14.0, 9.0))
                            .show(ui, |ui| {
                                ui.set_max_width(max_w);
                                ui.label(
                                    egui::RichText::new(msg)
                                        .color(egui::Color32::from_rgba_unmultiplied(
                                            241, 245, 249, fg_a,
                                        ))
                                        .size(13.0),
                                );
                            });
                    });
                ctx.request_repaint_after(Duration::from_millis(80));
            } else {
                self.hud_toast = None;
            }
        }
        handle_rect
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
        let lang = self.profile.language;
        if self.profile.server_url.trim().is_empty() {
            self.status_message = Some(match self.profile.connection_mode {
                ConnectionMode::Cloudflare => lang
                    .tr(
                        "Masukkan URL Cloudflare Tunnel terlebih dahulu.",
                        "Please enter the Cloudflare Tunnel URL first.",
                        "请先输入 Cloudflare 隧道地址。",
                    )
                    .into(),
                ConnectionMode::Tailscale => lang
                    .tr(
                        "Masukkan IP Tailscale (100.x.y.z) atau pilih peer terlebih dahulu.",
                        "Please enter a Tailscale IP (100.x.y.z) or pick a peer first.",
                        "请先输入 Tailscale IP（100.x.y.z）或选择一个设备。",
                    )
                    .into(),
            });
            self.is_error = true;
            return;
        }
        if self.password.is_empty() {
            self.status_message = Some(
                lang.tr(
                    "Masukkan Password server terlebih dahulu.",
                    "Please enter the server password first.",
                    "请先输入服务器密码。",
                )
                .into(),
            );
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
        self.hud_hidden = false;
        self.hud_toast = None;
        self.last_sent_viewport = None;
        self.pending_viewport = None;
        self.next_reconnect_at = None;
        self.input_translator.reset();

        let params = ConnectParams {
            server_url: self.profile.server_url.clone(),
            password: self.password.clone(),
            cf_access_client_id: self.profile.cf_access_client_id.clone(),
            cf_access_client_secret: self.cf_access_client_secret.clone(),
            initial_settings: self.profile.stream_settings(),
            language: self.profile.language,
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
        self.hud_hidden = false;
        self.hud_toast = None;
        self.last_sent_viewport = None;
        self.pending_viewport = None;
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
                self.local_list_error = Some(format!(
                    "{}: {err}",
                    self.tr(
                        "Gagal membaca folder lokal",
                        "Failed to read local folder",
                        "读取本地文件夹失败",
                    )
                ));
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
        // When Android Fullscreen is active during a remote session, fill 100% edge-to-edge.
        if cfg!(target_os = "android")
            && self.fullscreen
            && matches!(self.state, ConnectionState::Connected { .. })
        {
            return;
        }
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
                    self.clipboard_notice = Some(
                        self.tr(
                            "Clipboard diperbarui dari server.",
                            "Clipboard updated from remote host.",
                            "剪贴板已从远程主机更新。",
                        )
                        .into(),
                    );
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
        let lang = self.profile.language;
        let client_platform = if cfg!(target_os = "android") {
            lang.tr("Client Android", "Android Client", "Android 客户端")
        } else if cfg!(target_os = "linux") {
            lang.tr("Client Ubuntu / Linux", "Ubuntu / Linux Client", "Ubuntu / Linux 客户端")
        } else if cfg!(target_os = "macos") {
            lang.tr("Client macOS", "macOS Client", "macOS 客户端")
        } else {
            lang.tr("Client Windows", "Windows Client", "Windows 客户端")
        };

        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                let top_pad = if cfg!(target_os = "android") { 14.0 } else { 32.0 };
                ui.vertical_centered(|ui| {
                    ui.add_space(top_pad);
                    ui.heading(
                        egui::RichText::new(lang.tr(
                            "CFRD — Remote Desktop Cloudflare & Tailscale",
                            "CFRD — Cloudflare & Tailscale Remote Desktop",
                            "CFRD — Cloudflare 与 Tailscale 远程桌面",
                        ))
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
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        let est_w = if cfg!(target_os = "android") { 330.0 } else { 390.0 };
                        ui.add_space(((ui.available_width() - est_w) * 0.5).max(0.0));
                        ui.label(
                            egui::RichText::new(self.tr("Bahasa:", "Language:", "语言:"))
                                .small()
                                .color(egui::Color32::GRAY),
                        );
                        for lang in Language::ALL {
                            if ui
                                .selectable_value(
                                    &mut self.profile.language,
                                    lang,
                                    lang.short_label(),
                                )
                                .changed()
                            {
                                self.profile.save();
                            }
                        }
                        ui.separator();
                        if ui
                            .button(self.tr("Panduan", "Guide", "指南"))
                            .clicked()
                        {
                            self.show_guide_panel = true;
                        }
                        if ui
                            .button(self.tr("Tentang", "About", "关于"))
                            .clicked()
                        {
                            self.show_about_panel = true;
                        }
                        if ui
                            .button(self.tr("Laporkan Bug", "Report Bug", "报告问题"))
                            .clicked()
                        {
                            self.show_bug_report_panel = true;
                            self.bug_feedback_msg = None;
                        }
                    });
                    ui.add_space(10.0);
                });

                let card_width = 520.0_f32.min((ui.available_width() - 24.0).max(260.0));

                // Auto-Update notification banner on Login Screen when a newer GitHub Release exists
                if !self.update_banner_dismissed {
                    if let Some(upd) = self.available_update() {
                        ui.vertical_centered(|ui| {
                            egui::Frame::none()
                                .fill(egui::Color32::from_rgb(20, 44, 64))
                                .stroke(egui::Stroke::new(
                                    1.2_f32,
                                    egui::Color32::from_rgb(56, 189, 248),
                                ))
                                .rounding(egui::Rounding::same(8.0))
                                .inner_margin(egui::Margin::symmetric(14.0, 10.0))
                                .show(ui, |ui| {
                                    ui.set_width(card_width);
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(
                                            egui::RichText::new(format!(
                                                "{} {} ({} v{})",
                                                self.tr(
                                                    "Update Tersedia:",
                                                    "Update Available:",
                                                    "发现新版本:",
                                                ),
                                                upd.latest_tag,
                                                self.tr("saat ini", "current", "当前"),
                                                upd.current_version
                                            ))
                                            .color(egui::Color32::from_rgb(125, 211, 252))
                                            .strong(),
                                        );
                                        if ui
                                            .button(self.tr(
                                                "Unduh Update",
                                                "Download",
                                                "下载更新",
                                            ))
                                            .clicked()
                                        {
                                            self.open_url(ctx, &upd.download_url);
                                        }
                                        if ui
                                            .button(self.tr("Detail", "Details", "详情"))
                                            .clicked()
                                        {
                                            self.show_about_panel = true;
                                        }
                                        if ui.small_button("X").clicked() {
                                            self.update_banner_dismissed = true;
                                        }
                                    });
                                });
                            ui.add_space(10.0);
                        });
                    }
                }
                ui.vertical_centered(|ui| {
                    egui::Frame::group(ui.style())
                        .inner_margin(egui::Margin::same(18.0))
                        .rounding(egui::Rounding::same(8.0))
                        .show(ui, |ui| {
                            ui.set_width(card_width);
                            ui.with_layout(egui::Layout::top_down(egui::Align::LEFT), |ui| {
                                let is_connecting =
                                    matches!(self.state, ConnectionState::Connecting(_));

                                let lang = self.profile.language;
                                // Multi-profile selector (Feature #3)
                                ui.label(
                                    egui::RichText::new(lang.tr(
                                        "Profil Server Tersimpan",
                                        "Saved Server Profiles",
                                        "已保存的服务器配置",
                                    ))
                                    .strong(),
                                );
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
                                        .add_enabled(
                                            !is_connecting,
                                            egui::Button::new(lang.tr("+ Baru", "+ New", "+ 新建")),
                                        )
                                        .clicked()
                                    {
                                        self.profile.create_blank_profile();
                                        self.profile_name_draft = lang
                                            .tr("Server Baru", "New Server", "新服务器")
                                            .to_string();
                                        self.show_cf_access = false;
                                    }

                                    if ui
                                        .add_enabled(
                                            !is_connecting
                                                && self.profile.saved_profiles.len() > 1
                                                && self.profile.active_profile_id.is_some(),
                                            egui::Button::new(lang.tr("Hapus", "Delete", "删除")),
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
                                            .hint_text(lang.tr(
                                                "Nama profil (misal: PC Kantor)",
                                                "Profile name (e.g. Office PC)",
                                                "配置名称（例如：办公室电脑）",
                                            )),
                                    );
                                    self.frame_text_edit_focused |= name_resp.has_focus();
                                    if ui
                                        .add_enabled(
                                            !is_connecting
                                                && !self.profile.server_url.trim().is_empty(),
                                            egui::Button::new(lang.tr(
                                                "Simpan Profil",
                                                "Save Profile",
                                                "保存配置",
                                            )),
                                        )
                                        .clicked()
                                    {
                                        let draft = self.profile_name_draft.clone();
                                        self.profile.save_current_as_profile(&draft);
                                        self.profile_name_draft = self.profile.active_profile_name();
                                        self.status_message = Some(format!(
                                            "{} '{}'",
                                            lang.tr(
                                                "Profil tersimpan:",
                                                "Profile saved:",
                                                "已保存配置:",
                                            ),
                                            self.profile_name_draft
                                        ));
                                        self.is_error = false;
                                    }
                                });

                                ui.add_space(10.0);
                                ui.label(
                                    egui::RichText::new(lang.tr(
                                        "Jalur Koneksi (Transport)",
                                        "Connection Transport",
                                        "连接通道（传输方式）",
                                    ))
                                    .strong(),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_enabled_ui(!is_connecting, |ui| {
                                        if ui
                                            .selectable_value(
                                                &mut self.profile.connection_mode,
                                                ConnectionMode::Cloudflare,
                                                lang.tr(
                                                    "Cloudflare Tunnel (WSS)",
                                                    "Cloudflare Tunnel (WSS)",
                                                    "Cloudflare 隧道 (WSS)",
                                                ),
                                            )
                                            .changed()
                                        {
                                            self.profile.save();
                                        }
                                        if ui
                                            .selectable_value(
                                                &mut self.profile.connection_mode,
                                                ConnectionMode::Tailscale,
                                                lang.tr(
                                                    "Tailscale (Direct P2P)",
                                                    "Tailscale (Direct P2P)",
                                                    "Tailscale (点对点直连)",
                                                ),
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
                                                                "● {} ({ip})",
                                                                lang.tr(
                                                                    "Tailscale Aktif",
                                                                    "Tailscale Active",
                                                                    "Tailscale 已连接",
                                                                )
                                                            ))
                                                            .color(egui::Color32::from_rgb(
                                                                76, 217, 100,
                                                            ))
                                                            .strong(),
                                                        );
                                                    } else {
                                                        ui.label(
                                                            egui::RichText::new(lang.tr(
                                                                "○ Tailscale Lokal Tidak Aktif",
                                                                "○ Local Tailscale Inactive",
                                                                "○ 本地 Tailscale 未连接",
                                                            ))
                                                            .color(egui::Color32::from_rgb(
                                                                240, 175, 70,
                                                            ))
                                                            .strong(),
                                                        );
                                                    }
                                                } else {
                                                    ui.label(lang.tr(
                                                        "Memeriksa status Tailscale...",
                                                        "Checking Tailscale status...",
                                                        "正在检查 Tailscale 状态...",
                                                    ));
                                                }

                                                if is_loading {
                                                    ui.spinner();
                                                } else if ui
                                                    .add_enabled(
                                                        !is_connecting,
                                                        egui::Button::new(lang.tr(
                                                            "Refresh Peer",
                                                            "Refresh Peers",
                                                            "刷新设备列表",
                                                        )),
                                                    )
                                                    .clicked()
                                                {
                                                    self.refresh_tailscale_peers(ctx);
                                                }
                                            });

                                            ui.horizontal_wrapped(|ui| {
                                                ui.label(lang.tr("Port:", "Port:", "端口:"));
                                                ui.add_enabled(
                                                    !is_connecting && !self.tailscale_use_serve_https,
                                                    egui::DragValue::new(&mut self.tailscale_port)
                                                        .range(1..=65535)
                                                        .speed(1.0),
                                                );
                                                ui.checkbox(
                                                    &mut self.tailscale_use_serve_https,
                                                    lang.tr(
                                                        "Tailscale Serve (HTTPS/WSS)",
                                                        "Tailscale Serve (HTTPS/WSS)",
                                                        "Tailscale Serve (HTTPS/WSS 加密)",
                                                    ),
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
                                                        egui::RichText::new(lang.tr(
                                                            "Klik perangkat Tailscale untuk mengisi URL:",
                                                            "Click a Tailscale device to fill the URL:",
                                                            "点击 Tailscale 设备自动填入地址:",
                                                        ))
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
                                        lang.tr(
                                            "Server URL (Cloudflare Tunnel)",
                                            "Server URL (Cloudflare Tunnel)",
                                            "服务器地址（Cloudflare 隧道）",
                                        ),
                                        "https://remote.example.com",
                                    ),
                                    ConnectionMode::Tailscale => (
                                        lang.tr(
                                            "Alamat Server Tailscale (IP 100.x.y.z / MagicDNS)",
                                            "Tailscale Server Address (100.x.y.z / MagicDNS)",
                                            "Tailscale 服务器地址（IP 100.x.y.z / MagicDNS）",
                                        ),
                                        lang.tr(
                                            "100.x.y.z atau nama-pc.tailxxxx.ts.net",
                                            "100.x.y.z or my-pc.tailxxxx.ts.net",
                                            "100.x.y.z 或 my-pc.tailxxxx.ts.net",
                                        ),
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
                                ui.label(
                                    egui::RichText::new(lang.tr(
                                        "Password Server",
                                        "Server Password",
                                        "服务器密码",
                                    ))
                                    .strong(),
                                );
                                ui.horizontal(|ui| {
                                    let resp = ui.add_enabled(
                                        !is_connecting,
                                        egui::TextEdit::singleline(&mut self.password)
                                            .password(!self.show_password)
                                            .desired_width((card_width - 96.0).max(120.0))
                                            .hint_text(lang.tr(
                                                "Masukkan password dari server",
                                                "Enter password shown on server",
                                                "输入服务器显示的密码",
                                            )),
                                    );
                                    self.frame_text_edit_focused |= resp.has_focus();
                                    if resp.lost_focus()
                                        && ui.input(|i| i.key_pressed(egui::Key::Enter))
                                        && !is_connecting
                                    {
                                        self.connect(ctx);
                                    }
                                    if ui
                                        .button(if self.show_password {
                                            lang.tr("Sembunyi", "Hide", "隐藏")
                                        } else {
                                            lang.tr("Lihat", "Show", "显示")
                                        })
                                        .clicked()
                                    {
                                        self.show_password = !self.show_password;
                                    }
                                });

                                ui.add_space(12.0);
                                ui.label(
                                    egui::RichText::new(lang.tr(
                                        "Codec Video",
                                        "Video Codec",
                                        "视频编码",
                                    ))
                                    .strong(),
                                );
                                ui.horizontal_wrapped(|ui| {
                                    ui.add_enabled_ui(!is_connecting, |ui| {
                                        ui.selectable_value(
                                            &mut self.profile.codec,
                                            VideoCodec::H264,
                                            lang.tr(
                                                "H.264 Video (Paling Lancar)",
                                                "H.264 Video (Smoothest)",
                                                "H.264 视频（最流畅）",
                                            ),
                                        );
                                        ui.selectable_value(
                                            &mut self.profile.codec,
                                            VideoCodec::DeltaTiles,
                                            lang.tr(
                                                "Delta Tiles (Teks Tajam)",
                                                "Delta Tiles (Sharp Text)",
                                                "Delta Tiles（文字清晰）",
                                            ),
                                        );
                                        ui.selectable_value(
                                            &mut self.profile.codec,
                                            VideoCodec::Mjpeg,
                                            "MJPEG",
                                        );
                                    });
                                });
                                let codec_hint = match self.profile.codec {
                                    VideoCodec::H264 => lang.tr(
                                        "Opsi 1: Streaming video H.264 hemat bandwidth (~1-4 Mbps), ideal lewat Cloudflare Tunnel.",
                                        "Option 1: Low-bandwidth H.264 video stream (~1-4 Mbps), ideal over Cloudflare Tunnel.",
                                        "选项 1：低带宽 H.264 视频流（约 1-4 Mbps），非常适合 Cloudflare 隧道。",
                                    ),
                                    VideoCodec::DeltaTiles => lang.tr(
                                        "Opsi 2: Hanya mengirim kotak layar yang berubah (sangat tajam untuk teks/kantor).",
                                        "Option 2: Sends only changed screen tiles (razor-sharp for coding & office text).",
                                        "选项 2：仅发送变化的屏幕区域（代码与办公文字极其清晰）。",
                                    ),
                                    VideoCodec::Mjpeg => lang.tr(
                                        "Mode klasik full-frame JPEG.",
                                        "Classic full-frame JPEG fallback mode.",
                                        "经典全帧 JPEG 兼容模式。",
                                    ),
                                };
                                ui.label(
                                    egui::RichText::new(codec_hint)
                                        .small()
                                        .color(egui::Color32::GRAY),
                                );

                                ui.add_space(10.0);
                                ui.collapsing(
                                    lang.tr(
                                        "Pengaturan Streaming (Kualitas / FPS / Skala)",
                                        "Stream Settings (Quality / FPS / Scale)",
                                        "串流设置（画质 / 帧率 / 缩放）",
                                    ),
                                    |ui| {
                                        ui.add(
                                            egui::Slider::new(&mut self.profile.quality, 25..=95)
                                                .text(lang.tr(
                                                    "Kualitas / Bitrate",
                                                    "Quality / Bitrate",
                                                    "画质 / 码率",
                                                )),
                                        );
                                        ui.add(
                                            egui::Slider::new(&mut self.profile.max_fps, 5..=60)
                                                .text(lang.tr("Target FPS", "Target FPS", "目标帧率")),
                                        );
                                        ui.horizontal(|ui| {
                                            ui.label(lang.tr(
                                                "Skala Resolusi:",
                                                "Resolution Scale:",
                                                "分辨率缩放:",
                                            ));
                                            for pct in [50u8, 75, 100] {
                                                ui.selectable_value(
                                                    &mut self.profile.scale_percent,
                                                    pct,
                                                    format!("{pct}%"),
                                                );
                                            }
                                        });
                                    },
                                );

                                if self.profile.connection_mode == ConnectionMode::Cloudflare {
                                    ui.add_space(6.0);
                                    ui.checkbox(
                                        &mut self.show_cf_access,
                                        lang.tr(
                                            "Gunakan Cloudflare Access Service Token (opsional)",
                                            "Use Cloudflare Access Service Token (optional)",
                                            "使用 Cloudflare Access 服务令牌（可选）",
                                        ),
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
                                let lang = self.profile.language;
                                if ui
                                    .checkbox(
                                        &mut self.profile.auto_resolution,
                                        lang.tr(
                                            "Sesuaikan resolusi otomatis mengikuti layar client",
                                            "Auto-adapt stream resolution to match client screen",
                                            "根据客户端屏幕尺寸自动调整分辨率",
                                        ),
                                    )
                                    .changed()
                                {
                                    self.profile.save();
                                }
                                if ui
                                    .checkbox(
                                        &mut self.profile.auto_reconnect,
                                        lang.tr(
                                            "Auto-Reconnect otomatis saat koneksi terputus",
                                            "Auto-Reconnect when connection drops",
                                            "断开连接时自动重连",
                                        ),
                                    )
                                    .changed()
                                {
                                    self.profile.save();
                                }
                                #[cfg(not(target_os = "android"))]
                                if ui
                                    .checkbox(
                                        &mut self.profile.auto_clipboard_sync,
                                        lang.tr(
                                            "Sinkronisasi Clipboard 2-arah otomatis",
                                            "Automatic 2-way Clipboard Sync",
                                            "自动双向剪贴板同步",
                                        ),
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
                                                    ui.label(match lang {
                                                        Language::Id => format!(
                                                            "Menyambung ulang otomatis dalam {rem} dtk (percobaan #{})...",
                                                            self.reconnect_attempt
                                                        ),
                                                        Language::En => format!(
                                                            "Reconnecting automatically in {rem}s (attempt #{})...",
                                                            self.reconnect_attempt
                                                        ),
                                                        Language::Zh => format!(
                                                            "将在 {rem} 秒后自动重连（第 #{} 次尝试）...",
                                                            self.reconnect_attempt
                                                        ),
                                                    });
                                                    if ui
                                                        .button(lang.tr(
                                                            "Sambung Sekarang",
                                                            "Reconnect Now",
                                                            "立即重连",
                                                        ))
                                                        .clicked()
                                                    {
                                                        self.next_reconnect_at = None;
                                                        self.connect(ctx);
                                                    }
                                                    if ui
                                                        .button(lang.tr("Batal", "Cancel", "取消"))
                                                        .clicked()
                                                    {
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
                                            ConnectionMode::Cloudflare => lang.tr(
                                                "Menghubungkan melalui Cloudflare Tunnel...",
                                                "Connecting via Cloudflare Tunnel...",
                                                "正在通过 Cloudflare 隧道连接...",
                                            ),
                                            ConnectionMode::Tailscale => lang.tr(
                                                "Menghubungkan melalui Tailscale WireGuard...",
                                                "Connecting via Tailscale WireGuard...",
                                                "正在通过 Tailscale WireGuard 连接...",
                                            ),
                                        });
                                        if ui
                                            .button(lang.tr("Batal", "Cancel", "取消"))
                                            .clicked()
                                        {
                                            self.disconnect();
                                        }
                                    } else {
                                        let connect_lbl = self.tr(
                                            "  Hubungkan  ",
                                            "  Connect  ",
                                            "  连接  ",
                                        );
                                        let btn = egui::Button::new(
                                            egui::RichText::new(connect_lbl).strong().size(15.0),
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

                                ui.add_space(12.0);
                                ui.separator();
                                ui.add_space(4.0);
                                let guide_lang = self.profile.language;
                                egui::CollapsingHeader::new(
                                    egui::RichText::new(guide_lang.tr(
                                        "Panduan Cepat Gestur & Kontrol",
                                        "Quick Gesture & Controls Reference",
                                        "快速手势与操作说明",
                                    ))
                                    .strong(),
                                )
                                .default_open(cfg!(target_os = "android"))
                                .show(ui, |ui| {
                                    ui.label(
                                        egui::RichText::new(guide_lang.tr(
                                            "• Ketuk 1 jari = Klik Kiri   |   Ketuk 2x = Double-Click\n\
                                             • Tahan 1 jari (0,45 dtk) / Ketuk 2 jari = Klik Kanan\n\
                                             • Geser 1 jari = Drag/Pilih teks (100%) atau Geser layar (saat di-zoom)\n\
                                             • Cubit 2 jari = Zoom   |   Geser 2 jari = Scroll / Pan\n\
                                             • Ketuk 3 jari = Keyboard   |   Geser tepi atas / 4 jari = Toolbar\n\
                                             • D-Pad kanan bawah dapat digeser ke posisi mana saja",
                                            "• 1-Finger Tap = Left Click   |   Double-Tap = Double-Click\n\
                                             • Long-Press (0.45s) or 2-Finger Tap = Right Click\n\
                                             • 1-Finger Drag = Drag/Select (100%) or Pan (when zoomed)\n\
                                             • 2-Finger Pinch = Zoom   |   2-Finger Drag = Scroll / Pan\n\
                                             • 3-Finger Tap = Keyboard   |   Top-edge swipe / 4-finger = Toolbar\n\
                                             • Floating D-Pad can be dragged anywhere on screen",
                                            "• 单指轻触 = 左键点击   |   单指双击 = 双击\n\
                                             • 单指长按 (0.45秒) 或双指轻触 = 右键点击\n\
                                             • 单指拖动 = 拖拽选择（100%）或移动画面（放大时）\n\
                                             • 双指捏合 = 缩放画面   |   双指滑动 = 滚动 / 平移\n\
                                             • 三指轻触 = 键盘   |   顶部下滑 / 四指轻触 = 工具栏\n\
                                             • 右下角悬浮方向键可自由拖动至任意位置",
                                        ))
                                        .small()
                                        .color(egui::Color32::from_gray(195)),
                                    );
                                    if ui
                                        .small_button(guide_lang.tr(
                                            "Buka Panduan Lengkap...",
                                            "Open Full Usage Guide...",
                                            "打开完整使用指南...",
                                        ))
                                        .clicked()
                                    {
                                        self.show_guide_panel = true;
                                    }
                                });
                            });
                        });
                });
                ui.add_space(if cfg!(target_os = "android") { 260.0 } else { 24.0 });
            });
        });

        if self.show_about_panel {
            let is_mobile = cfg!(target_os = "android") || ctx.screen_rect().width() < 760.0;
            self.render_about_panel(ctx, is_mobile);
        }
        if self.show_guide_panel {
            let is_mobile = cfg!(target_os = "android") || ctx.screen_rect().width() < 760.0;
            self.render_guide_panel(ctx, is_mobile);
        }
        if self.show_bug_report_panel {
            let is_mobile = cfg!(target_os = "android") || ctx.screen_rect().width() < 760.0;
            self.render_bug_report_panel(ctx, is_mobile);
        }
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

        // Desktop keyboard shortcut: Ctrl+Shift+H toggles hiding/showing the unified toolbar
        if !self.remote_locked
            && ctx.input_mut(|i| {
                i.consume_key(egui::Modifiers::CTRL | egui::Modifiers::SHIFT, egui::Key::H)
            })
        {
            self.toggle_hud_hidden(ctx);
        }

        // Unified single-row horizontally scrollable HUD toolbar (combines top & bottom controls,
        // can scroll/slide left-right, and can be hidden cleanly via button / Ctrl+Shift+H / swipe!)
        let mut settings_dirty = false;
        let mut trigger_disconnect = false;
        let mut trigger_hide_hud = false;
        let mut trigger_new_tab = false;
        let mut toggle_fullscreen_to: Option<bool> = None;

        if !self.hud_hidden {
            egui::TopBottomPanel::top("cfrd_toolbar")
                .exact_height(38.0)
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        egui::ScrollArea::horizontal()
                            .id_salt("cfrd_unified_toolbar_scroll")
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
                                    if ui
                                        .button("▲")
                                        .on_hover_text(self.tr(
                                            "Sembunyikan Toolbar (Ctrl+Shift+H / geser dari atas)",
                                            "Hide Toolbar (Ctrl+Shift+H / swipe from top)",
                                            "隐藏工具栏 (Ctrl+Shift+H / 顶部下滑)",
                                        ))
                                        .clicked()
                                    {
                                        trigger_hide_hud = true;
                                    }

                                    ui.separator();

                                    // Zoom & Fullscreen (Desktop + Android!)
                                    if ui.button(" - ").clicked() {
                                        self.adjust_zoom_step(1.0 / 1.3);
                                    }
                                    if ui
                                        .button(
                                            egui::RichText::new(format!(
                                                "{:.0}%",
                                                self.view_zoom * 100.0
                                            ))
                                            .monospace(),
                                        )
                                        .on_hover_text(self.tr("Reset zoom 100%", "Reset zoom 100%", "重置缩放 100%"))
                                        .clicked()
                                    {
                                        self.view_zoom = 1.0;
                                        self.view_pan = egui::Vec2::ZERO;
                                    }
                                    if ui.button(" + ").clicked() {
                                        self.adjust_zoom_step(1.3);
                                    }

                                    let fs_lbl = self.tr("Penuh", "Full", "全屏");
                                    if ui
                                        .selectable_label(self.fullscreen, fs_lbl)
                                        .on_hover_text(self.tr(
                                            "Mode Layar Penuh (Fullscreen)",
                                            "Toggle Fullscreen",
                                            "切换全屏模式",
                                        ))
                                        .clicked()
                                    {
                                        toggle_fullscreen_to = Some(!self.fullscreen);
                                    }

                                    ui.separator();

                                    // Pure multi-touch gesture engine active (no Touch/Pan/Scroll/R-Click mode clutter!)
                                    // Keyboard, D-Pad & Sticky Modifiers
                                    if ui
                                        .selectable_label(
                                            self.show_quick_type,
                                            self.tr("Ketik", "Type", "输入"),
                                        )
                                        .clicked()
                                    {
                                        self.show_quick_type = !self.show_quick_type;
                                        if self.show_quick_type {
                                            self.focus_quick_type_next = true;
                                        }
                                    }
                                    if ui
                                        .selectable_label(
                                            self.profile.show_dpad,
                                            self.tr("Panah", "D-Pad", "方向键"),
                                        )
                                        .on_hover_text(self.tr(
                                            "Tampilkan / sembunyikan kontrol panah di kanan bawah",
                                            "Show / hide bottom-right directional pad",
                                            "显示/隐藏右下角方向键面板",
                                        ))
                                        .clicked()
                                    {
                                        self.profile.show_dpad = !self.profile.show_dpad;
                                        self.profile.save();
                                    }

                                    ui.toggle_value(&mut self.sticky_ctrl, "Ctrl");
                                    ui.toggle_value(&mut self.sticky_shift, "Shift");
                                    ui.toggle_value(&mut self.sticky_alt, "Alt");

                                    ui.separator();

                                    // Quick keys & OS combos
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

                                    // Clipboard & File Transfer
                                    if ui
                                        .selectable_label(
                                            self.show_clipboard_panel,
                                            self.tr("Clipboard", "Clipboard", "剪贴板"),
                                        )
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
                                        .selectable_label(
                                            self.show_file_panel,
                                            self.tr("File", "Files", "文件"),
                                        )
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
                                        .button(self.tr("+ Sesi", "+ Tab", "+ 新会话"))
                                        .on_hover_text(self.tr(
                                            "Buka tab sesi baru (Multisesi) tanpa memutus server ini",
                                            "Open a new session tab (Multi-Session) without disconnecting",
                                            "打开新会话标签页（多会话），不断开当前连接",
                                        ))
                                        .clicked()
                                    {
                                        trigger_new_tab = true;
                                    }

                                    if ui
                                        .selectable_label(
                                            self.show_guide_panel,
                                            self.tr("?", "?", "?"),
                                        )
                                        .on_hover_text(self.tr(
                                            "Panduan Penggunaan & Gestur",
                                            "Usage & Gesture Guide",
                                            "使用说明与手势指南",
                                        ))
                                        .clicked()
                                    {
                                        self.show_guide_panel = !self.show_guide_panel;
                                    }

                                    // Settings / Codec / Language / OS Menu
                                    ui.menu_button(self.tr("Menu", "Menu", "菜单"), |ui| {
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

                                        ui.horizontal(|ui| {
                                            ui.label(self.tr("Bahasa:", "Language:", "语言:"));
                                            for lang in Language::ALL {
                                                if ui
                                                    .selectable_value(
                                                        &mut self.profile.language,
                                                        lang,
                                                        lang.short_label(),
                                                    )
                                                    .changed()
                                                {
                                                    self.profile.save();
                                                }
                                            }
                                        });
                                        ui.separator();

                                        let menu_lang = self.profile.language;
                                        if ui
                                            .checkbox(
                                                &mut self.profile.auto_resolution,
                                                menu_lang.tr(
                                                    "Resolusi Otomatis (Ikuti Layar)",
                                                    "Auto Resolution (Match Screen)",
                                                    "自动分辨率（匹配屏幕）",
                                                ),
                                            )
                                            .changed()
                                        {
                                            self.profile.save();
                                        }
                                        if ui
                                            .checkbox(
                                                &mut self.profile.fit_to_window,
                                                menu_lang.tr(
                                                    "Sesuaikan Layar (Fit)",
                                                    "Fit to Window",
                                                    "适应窗口",
                                                ),
                                            )
                                            .changed()
                                        {
                                            self.view_zoom = 1.0;
                                            self.view_pan = egui::Vec2::ZERO;
                                            self.profile.save();
                                        }
                                        ui.separator();

                                        ui.label(
                                            egui::RichText::new(self.tr(
                                                "Codec Video",
                                                "Video Codec",
                                                "视频编解码器",
                                            ))
                                            .strong(),
                                        );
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
                                        ui.horizontal(|ui| {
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
                                        });
                                        ui.separator();

                                        if ui
                                            .button(self.tr(
                                                "Mode Lancar (H.264 / Q50 / 75%)",
                                                "Smooth Mode (H.264 / Q50 / 75%)",
                                                "流畅模式 (H.264 / Q50 / 75%)",
                                            ))
                                            .clicked()
                                        {
                                            self.profile.codec = VideoCodec::H264;
                                            self.profile.quality = 50;
                                            self.profile.max_fps = 60;
                                            self.profile.scale_percent = 75;
                                            settings_dirty = true;
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(self.tr(
                                                "Mode Seimbang (H.264 / Q68 / 100%)",
                                                "Balanced Mode (H.264 / Q68 / 100%)",
                                                "均衡模式 (H.264 / Q68 / 100%)",
                                            ))
                                            .clicked()
                                        {
                                            self.profile.codec = VideoCodec::H264;
                                            self.profile.quality = 68;
                                            self.profile.max_fps = 60;
                                            self.profile.scale_percent = 100;
                                            settings_dirty = true;
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(self.tr(
                                                "Mode Teks Tajam (Delta / Q80)",
                                                "Sharp Text Mode (Delta / Q80)",
                                                "清晰文本模式 (Delta / Q80)",
                                            ))
                                            .clicked()
                                        {
                                            self.profile.codec = VideoCodec::DeltaTiles;
                                            self.profile.quality = 80;
                                            self.profile.max_fps = 60;
                                            self.profile.scale_percent = 100;
                                            settings_dirty = true;
                                            ui.close_menu();
                                        }
                                        ui.separator();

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
                                        if ui
                                            .button(self.tr(
                                                "Kunci Layar (Lock)",
                                                "Lock Remote Screen",
                                                "锁定远程屏幕",
                                            ))
                                            .clicked()
                                        {
                                            if let Some(tx) = &self.cmd_tx {
                                                let _ = tx.send(NetworkCommand::LockSession);
                                            }
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(self.tr(
                                                "Buka Kunci Ubuntu (Unlock)...",
                                                "Unlock Ubuntu Session...",
                                                "解锁 Ubuntu 会话...",
                                            ))
                                            .clicked()
                                        {
                                            self.remote_locked = true;
                                            if self.lock_message.is_empty() {
                                                self.lock_message = self
                                                    .tr(
                                                        "Masukkan password login Ubuntu Anda untuk membuka kunci sesi.",
                                                        "Enter your Ubuntu login password to unlock the session.",
                                                        "请输入您的 Ubuntu 登录密码以解锁会话。",
                                                    )
                                                    .into();
                                            }
                                            ui.close_menu();
                                        }
                                        ui.separator();
                                        if ui
                                            .button(self.tr(
                                                "Panduan Penggunaan & Gestur...",
                                                "Usage & Gesture Guide...",
                                                "使用说明与手势指南...",
                                            ))
                                            .clicked()
                                        {
                                            self.show_guide_panel = true;
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(self.tr(
                                                "Tentang Developer & Update...",
                                                "About Developer & Updates...",
                                                "关于开发者与更新...",
                                            ))
                                            .clicked()
                                        {
                                            self.show_about_panel = true;
                                            ui.close_menu();
                                        }
                                        if ui
                                            .button(self.tr(
                                                "Laporkan Bug ke GitHub...",
                                                "Report Bug to GitHub...",
                                                "向 GitHub 报告问题...",
                                            ))
                                            .clicked()
                                        {
                                            self.show_bug_report_panel = true;
                                            self.bug_feedback_msg = None;
                                            ui.close_menu();
                                        }
                                    });

                                    if let Some(upd) = self.available_update() {
                                        if ui
                                            .button(
                                                egui::RichText::new(format!(
                                                    "↑ {}",
                                                    upd.latest_tag
                                                ))
                                                .color(egui::Color32::from_rgb(80, 225, 145))
                                                .strong(),
                                            )
                                            .on_hover_text(self.tr(
                                                "Versi baru tersedia di GitHub! Klik untuk mengunduh.",
                                                "New version available on GitHub! Click to download.",
                                                "GitHub 有新版本可用！点击下载。",
                                            ))
                                            .clicked()
                                        {
                                            self.show_about_panel = true;
                                        }
                                    }

                                    if ui
                                        .button(
                                            egui::RichText::new(self.tr(
                                                "Putus",
                                                "Disconnect",
                                                "断开",
                                            ))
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
        }

        if let Some(enable_fs) = toggle_fullscreen_to {
            self.set_fullscreen(ctx, enable_fs);
        }
        if trigger_hide_hud {
            self.toggle_hud_hidden(ctx);
        }
        if trigger_new_tab {
            self.open_new_session_tab();
            return;
        }
        if settings_dirty {
            self.profile.save();
            self.send_settings();
        }
        if trigger_disconnect {
            if self.fullscreen {
                self.set_fullscreen(ctx, false);
            }
            self.disconnect();
            return;
        }

        // Top-anchored Quick-Type bar (placed near TOP so Android soft keyboard NEVER covers it!)
        if self.show_quick_type && !self.hud_hidden && !self.remote_locked {
            egui::TopBottomPanel::top("cfrd_quick_type_bar")
                .exact_height(36.0)
                .show(ctx, |ui| {
                    ui.centered_and_justified(|ui| {
                        ui.horizontal(|ui| {
                            let input_w = (ui.available_width() - 185.0).max(110.0);
                            let qt_hint = self.tr(
                                "Ketik teks lalu tekan Kirim / Enter...",
                                "Type text then press Send / Enter...",
                                "输入文字后按发送或回车...",
                            );
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.quick_type_text)
                                    .desired_width(input_w)
                                    .hint_text(qt_hint),
                            );
                            if self.focus_quick_type_next {
                                self.focus_quick_type_next = false;
                                resp.request_focus();
                            }
                            self.frame_text_edit_focused |= resp.has_focus();

                            if resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                                self.send_quick_text(true);
                            }
                            if ui.button(self.tr("Kirim", "Send", "发送")).clicked() {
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
                                        let lang = self.profile.language;
                                        ui.heading(
                                            egui::RichText::new(lang.tr(
                                                "Layar Ubuntu Sedang Terkunci",
                                                "Remote Ubuntu Screen Is Locked",
                                                "远程 Ubuntu 屏幕已锁定",
                                            ))
                                            .size(20.0)
                                            .strong(),
                                        );
                                        ui.add_space(6.0);
                                        let desc = if self.lock_message.is_empty() {
                                            lang.tr(
                                                "Ubuntu Wayland menghentikan streaming saat terkunci. Masukkan password login Ubuntu Anda untuk membuka kunci dan melanjutkan.",
                                                "Ubuntu Wayland pauses screen streaming while locked. Enter your Ubuntu login password to unlock and resume.",
                                                "Ubuntu Wayland 锁屏时会暂停画面串流。请输入您的 Ubuntu 登录密码以解锁并继续。",
                                            )
                                        } else {
                                            &self.lock_message
                                        };
                                        ui.label(
                                            egui::RichText::new(desc)
                                                .color(egui::Color32::from_rgb(190, 196, 208)),
                                        );
                                        ui.add_space(14.0);

                                        ui.label(
                                            egui::RichText::new(lang.tr(
                                                "Password Login Ubuntu",
                                                "Ubuntu Login Password",
                                                "Ubuntu 登录密码",
                                            ))
                                            .strong(),
                                        );
                                        let resp = ui.add_enabled(
                                            !self.unlock_in_progress,
                                            egui::TextEdit::singleline(&mut self.ubuntu_password)
                                                .password(true)
                                                .desired_width(f32::INFINITY)
                                                .hint_text(lang.tr(
                                                    "Masukkan password akun login Ubuntu",
                                                    "Enter your Ubuntu account password",
                                                    "输入您的 Ubuntu 账户密码",
                                                )),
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
                                                ui.label(lang.tr(
                                                    "Memverifikasi password & membuka kunci...",
                                                    "Verifying password & unlocking...",
                                                    "正在验证密码并解锁...",
                                                ));
                                            } else if ui
                                                .add_enabled(
                                                    !self.ubuntu_password.is_empty(),
                                                    egui::Button::new(
                                                        egui::RichText::new(lang.tr(
                                                            "  Buka Kunci (Unlock)  ",
                                                            "  Unlock Session  ",
                                                            "  解锁会话  ",
                                                        ))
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
                                                .small_button(lang.tr(
                                                    "Kembali ke tampilan desktop",
                                                    "Return to desktop view",
                                                    "返回桌面视图",
                                                ))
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
                            ui.label(self.tr(
                                "Menunggu frame pertama dari server...",
                                "Waiting for first frame from server...",
                                "正在等待服务器的首帧画面...",
                            ));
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
        if self.show_about_panel {
            self.render_about_panel(ctx, is_mobile_ui);
        }
        if self.show_guide_panel {
            self.render_guide_panel(ctx, is_mobile_ui);
        }
        if self.show_bug_report_panel {
            self.render_bug_report_panel(ctx, is_mobile_ui);
        }

        // Render bottom-right floating D-Pad (Up/Down/Left/Right + Enter) & hidden-HUD pull handle + toast
        let mut blocked_overlay_rect: Option<egui::Rect> = None;
        if !self.remote_locked
            && !self.show_clipboard_panel
            && !self.show_file_panel
            && !self.show_about_panel
            && !self.show_guide_panel
            && !self.show_bug_report_panel
        {
            if self.hud_hidden {
                self.dpad_dragging = false;
                blocked_overlay_rect = self.render_hidden_hud_controls(ctx);
            } else if self.profile.show_dpad {
                blocked_overlay_rect = self.render_bottom_right_dpad(ctx);
            } else {
                self.dpad_dragging = false;
            }
        }

        // Dynamic client viewport resolution adaptation (syncs whenever window/orientation changes)
        if !self.remote_locked {
            if let Some(vp_rect) = viewport_rect_opt {
                self.maybe_sync_viewport_resolution(vp_rect, ctx.pixels_per_point());
                if self.pending_viewport.is_some() {
                    ctx.request_repaint_after(Duration::from_millis(100));
                }
            }
        }

        // Forward mouse, touchscreen, pinch-zoom, pan & keyboard input (paused while overlay panel or D-Pad drag is active)
        let modal_open = self.show_clipboard_panel
            || self.show_file_panel
            || self.show_about_panel
            || self.show_guide_panel
            || self.show_bug_report_panel
            || self.dpad_dragging;
        if !self.remote_locked && !modal_open {
            if let (Some(vp_rect), Some(img_rect)) = (viewport_rect_opt, rendered_rect) {
                let allow_keyboard = focused
                    && !self.frame_text_edit_focused
                    && ctx.memory(|m| {
                        let f = m.focused();
                        f == Some(canvas_id) || f.is_none()
                    });
                let pointer_mode = self.touch_pointer_mode;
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
                    blocked_overlay_rect,
                );
                if gesture.consumed_sticky_modifiers {
                    self.sticky_ctrl = false;
                    self.sticky_shift = false;
                    self.sticky_alt = false;
                }

                if gesture.toggle_hud {
                    self.toggle_hud_hidden(ctx);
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
        let lang = self.profile.language;
        let mut open = self.show_clipboard_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 16.0).max(260.0)
        } else {
            460.0
        };
        egui::Window::new(lang.tr(
            "Clipboard 2-Arah (Client <-> Server)",
            "Two-Way Clipboard (Client <-> Server)",
            "双向剪贴板（客户端 <-> 服务器）",
        ))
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
                    lang.tr(
                        "Auto-Sync otomatis dengan clipboard OS",
                        "Auto-sync with local OS clipboard",
                        "自动与本机系统剪贴板同步",
                    ),
                )
                .changed()
            {
                self.profile.save();
            }

            ui.label(
                egui::RichText::new(lang.tr(
                    "Tempel teks di kotak ini untuk dikirim ke server, atau salin teks yang datang dari server:",
                    "Paste text here to send to the remote host, or copy text received from the remote host:",
                    "在此粘贴文本以发送到远程主机，或复制来自远程主机的文本:",
                ))
                .small()
                .color(egui::Color32::GRAY),
            );
            let resp = ui.add(
                egui::TextEdit::multiline(&mut self.clipboard_editor_text)
                    .desired_rows(5)
                    .desired_width(f32::INFINITY)
                    .hint_text(lang.tr(
                        "Teks clipboard...",
                        "Clipboard text...",
                        "剪贴板文本...",
                    )),
            );
            self.frame_text_edit_focused |= resp.has_focus();

            ui.add_space(6.0);
            ui.horizontal_wrapped(|ui| {
                if ui
                    .button(lang.tr("Kirim ke Server", "Send to Server", "发送到服务器"))
                    .clicked()
                {
                    let text = self.clipboard_editor_text.clone();
                    self.last_synced_clipboard = text.clone();
                    if let Some(tx) = &self.cmd_tx {
                        let _ = tx.send(NetworkCommand::ClipboardSet(text));
                        self.clipboard_notice = Some(
                            lang.tr(
                                "Teks dikirim ke clipboard server.",
                                "Text sent to remote clipboard.",
                                "文本已发送到远程剪贴板。",
                            )
                            .into(),
                        );
                    }
                }
                if ui
                    .button(lang.tr(
                        "Kirim & Paste (Ctrl+V)",
                        "Send & Paste (Ctrl+V)",
                        "发送并粘贴 (Ctrl+V)",
                    ))
                    .clicked()
                {
                    let text = self.clipboard_editor_text.clone();
                    self.last_synced_clipboard = text.clone();
                    if let Some(tx) = &self.cmd_tx {
                        let _ = tx.send(NetworkCommand::ClipboardSet(text));
                    }
                    self.send_shortcut(&[KeyCode::ControlLeft, KeyCode::V]);
                    self.clipboard_notice = Some(
                        lang.tr(
                            "Teks dikirim & Ctrl+V dijalankan.",
                            "Text sent & Ctrl+V triggered.",
                            "已发送文本并执行 Ctrl+V。",
                        )
                        .into(),
                    );
                }
                if ui
                    .button(lang.tr(
                        "Ambil dari Server",
                        "Fetch from Server",
                        "从服务器获取",
                    ))
                    .clicked()
                {
                    if let Some(tx) = &self.cmd_tx {
                        let _ = tx.send(NetworkCommand::ClipboardGet);
                    }
                }
                if ui
                    .button(lang.tr("Salin Lokal", "Copy Local", "复制到本地"))
                    .clicked()
                {
                    let _ = clipboard::set_local_text(&self.clipboard_editor_text);
                    ctx.copy_text(self.clipboard_editor_text.clone());
                    self.clipboard_notice = Some(
                        lang.tr(
                            "Disalin ke clipboard lokal.",
                            "Copied to local clipboard.",
                            "已复制到本地剪贴板。",
                        )
                        .into(),
                    );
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
        let lang = self.profile.language;
        let mut open = self.show_file_panel;
        let max_w = if is_mobile_ui {
            (ctx.screen_rect().width() - 16.0).max(280.0)
        } else {
            620.0
        };
        let list_h = if is_mobile_ui { 200.0 } else { 260.0 };

        egui::Window::new(lang.tr(
            "Transfer File 2-Arah (Upload / Download)",
            "Two-Way File Transfer (Upload / Download)",
            "双向文件传输（上传 / 下载）",
        ))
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
                        lang.tr(
                            "File Server (Unduh)",
                            "Remote Files (Download)",
                            "远程文件（下载）",
                        ),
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
                        lang.tr(
                            "Unggah dari Perangkat Ini",
                            "Upload from This Device",
                            "从本机上传",
                        ),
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
                        if ui.button(lang.tr("Home", "Home", "主目录")).clicked() {
                            self.request_remote_dir("~");
                        }
                        if ui
                            .button(lang.tr("Unduhan", "Downloads", "下载"))
                            .clicked()
                        {
                            self.request_remote_dir("~/Downloads");
                        }
                        if ui
                            .button(lang.tr("Desktop", "Desktop", "桌面"))
                            .clicked()
                        {
                            self.request_remote_dir("~/Desktop");
                        }
                        if let Some(parent) = self.remote_parent.clone() {
                            if ui
                                .button(lang.tr("↑ Naik", "↑ Up", "↑ 上一级"))
                                .clicked()
                            {
                                self.request_remote_dir(&parent);
                            }
                        }
                        if ui
                            .button(lang.tr("Muat Ulang", "Refresh", "刷新"))
                            .clicked()
                        {
                            let dir = self.remote_dir.clone();
                            self.request_remote_dir(&dir);
                        }
                    });

                    ui.label(
                        egui::RichText::new(format!(
                            "{} {}",
                            lang.tr("Folder Server:", "Remote Folder:", "远程目录:"),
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
                            ui.label(lang.tr(
                                "Memuat isi folder server...",
                                "Loading remote folder...",
                                "正在加载远程目录...",
                            ));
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
                                        if ui.button(format!("[DIR] {}", entry.name)).clicked() {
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
                                                if ui
                                                    .small_button(lang.tr(
                                                        "Unduh",
                                                        "Download",
                                                        "下载",
                                                    ))
                                                    .clicked()
                                                {
                                                    let full = if self.remote_dir.ends_with('/') {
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
                                                    egui::RichText::new(format_bytes(entry.size))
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
                        egui::RichText::new(match lang {
                            Language::Id => format!(
                                "Tujuan upload di server: {dest_label} (atau drag-and-drop file ke jendela ini)"
                            ),
                            Language::En => format!(
                                "Upload destination on server: {dest_label} (or drag-and-drop files onto this window)"
                            ),
                            Language::Zh => format!(
                                "服务器上传目标: {dest_label}（或直接拖拽文件到此窗口）"
                            ),
                        })
                        .small()
                        .color(egui::Color32::GRAY),
                    );

                    ui.horizontal_wrapped(|ui| {
                        if ui.button(lang.tr("Home", "Home", "主目录")).clicked() {
                            self.local_dir =
                                resolve_default_local_dir(self.hooks.config_dir.as_deref());
                            self.refresh_local_dir();
                        }
                        if ui
                            .button(lang.tr("Unduhan", "Downloads", "下载"))
                            .clicked()
                        {
                            self.local_dir =
                                resolve_default_download_dir(self.hooks.config_dir.as_deref());
                            self.refresh_local_dir();
                        }
                        if let Some(parent) = self.local_dir.parent().map(|p| p.to_path_buf()) {
                            if ui
                                .button(lang.tr("↑ Naik", "↑ Up", "↑ 上一级"))
                                .clicked()
                            {
                                self.local_dir = parent;
                                self.refresh_local_dir();
                            }
                        }
                        if ui
                            .button(lang.tr("Muat Ulang", "Refresh", "刷新"))
                            .clicked()
                        {
                            self.refresh_local_dir();
                        }
                    });

                    ui.horizontal(|ui| {
                        let path_resp = ui.add(
                            egui::TextEdit::singleline(&mut self.local_path_input)
                                .desired_width((max_w - 90.0).max(120.0))
                                .hint_text(lang.tr(
                                    "Path folder/file lokal...",
                                    "Local folder/file path...",
                                    "本地文件夹/文件路径...",
                                )),
                        );
                        self.frame_text_edit_focused |= path_resp.has_focus();
                        if ui.button(lang.tr("Buka", "Open", "打开")).clicked()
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
                                        if ui.button(format!("[DIR] {}", entry.name)).clicked() {
                                            nav_local = Some(full);
                                        }
                                    } else {
                                        ui.label(&entry.name);
                                        ui.with_layout(
                                            egui::Layout::right_to_left(egui::Align::Center),
                                            |ui| {
                                                if ui
                                                    .small_button(lang.tr(
                                                        "Unggah",
                                                        "Upload",
                                                        "上传",
                                                    ))
                                                    .clicked()
                                                {
                                                    upload_local = Some(full);
                                                }
                                                ui.label(
                                                    egui::RichText::new(format_bytes(entry.size))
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
                    ui.label(
                        egui::RichText::new(lang.tr(
                            "Status Transfer",
                            "Transfer Status",
                            "传输状态",
                        ))
                        .strong(),
                    );
                    if ui
                        .small_button(lang.tr("Bersihkan", "Clear", "清除"))
                        .clicked()
                    {
                        self.transfers.retain(|t| !t.done);
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt("cfrd_transfers_scroll")
                    .max_height(110.0)
                    .show(ui, |ui| {
                        for tr in &self.transfers {
                            let dir_tag = if tr.is_upload {
                                lang.tr("↑ Unggah", "↑ Upload", "↑ 上传")
                            } else {
                                lang.tr("↓ Unduh", "↓ Download", "↓ 下载")
                            };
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
                                    format!(
                                        "{}: {err}",
                                        lang.tr("Gagal", "Failed", "失败")
                                    ),
                                );
                            } else if let Some(saved) = &tr.saved_path {
                                ui.colored_label(
                                    egui::Color32::from_rgb(100, 215, 140),
                                    format!(
                                        "{} -> {saved}",
                                        lang.tr("Selesai", "Completed", "完成")
                                    ),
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
        self.poll_background_sessions();
        self.apply_safe_area_panels(ctx);
        self.render_session_tab_bar(ctx);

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
        for bg in &mut self.bg_sessions {
            bg.disconnect_quietly();
        }
    }
}
