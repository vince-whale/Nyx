//! Nyx native application: state, session lifecycle, RPC reducer, shell, and chat surface.
use crate::backend::{
    self, format_clock, format_compact, format_cost, format_duration, omp_binary_info, Attachment, BootstrapDefaults, Catalog, FileDoc, FileEntry, SessionInfo, UsageReport,
};
use crate::config::{self, git_branch, load_nyx_config, save_nyx_config, NyxConfig};
use crate::i18n::{approval_label, tr, thinking_label, Lang};
use crate::markdown;
use crate::omp::{self, OmpSession, SpawnOptions};
use crate::protocol::{
    self, build_history, goal_objective, now_ms, parse_model, ChatState, Message, ModelRef,
    Role, ToolBlock, ToolStatus,
};
use crate::settings::SettingsState;
use crate::theme::{self, alpha, Palette};
use crate::widgets::{
    self, badge, button, chip, icon_button, paint_icon, ButtonKind,
    Icon, UiPalette,
};
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Id, Key, Layout, Margin, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, TextEdit, Ui, Vec2,
};
use serde_json::{json, Value};
use std::collections::{HashMap, HashSet, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub(crate) const MAX_W: f32 = 940.0;

pub(crate) fn worker_name(cwd: &Path) -> String {
    cwd.file_name()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| cwd.to_string_lossy().to_string())
}

/// Compare workspace directories tolerant of canonicalization, trailing separators and Windows case.
pub(crate) fn same_workspace(a: &Path, b: &Path) -> bool {
    let ca = std::fs::canonicalize(a).unwrap_or_else(|_| a.to_path_buf());
    let cb = std::fs::canonicalize(b).unwrap_or_else(|_| b.to_path_buf());
    if cfg!(windows) {
        ca.to_string_lossy().eq_ignore_ascii_case(&cb.to_string_lossy())
    } else {
        ca == cb
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum View {
    Chat,
    Sessions,
    Models,
    Usage,
    Agents,
    Workers,
    Integrations,
    Settings,
}

impl View {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "chat" => Some(Self::Chat),
            "sessions" => Some(Self::Sessions),
            "models" => Some(Self::Models),
            "usage" => Some(Self::Usage),
            "agents" => Some(Self::Agents),
            "workers" => Some(Self::Workers),
            "integrations" => Some(Self::Integrations),
            "settings" => Some(Self::Settings),
            _ => None,
        }
    }
}

/// Startup-only options used by the screenshot / QA flags and normal launches.
#[derive(Clone, Debug, Default)]
pub struct StartupOptions {
    pub screenshot: Option<PathBuf>,
    pub screenshot_delay_ms: u64,
    pub view: Option<View>,
    pub play: Option<PathBuf>,
    pub settings_tab: Option<crate::settings::SettingsTab>,
    pub lang: Option<Lang>,
}

#[derive(Clone, Debug)]
pub enum RpcKind {
    Generic,
    State,
    SessionStats,
    Commands,
    MessagesPage,
    Prompt { optimistic_id: Option<String> },
    ModelPicker { token: u64 },
    SetModel { provider: String, id: String, name: String },
    SetThinking { level: String },
    SetFast { enabled: bool },
    Goal,
    SetSessionName { name: String },
    LoginProviders,
    LogoutAccounts { provider: String, name: String },
    Login { provider_name: String },
    Logout,
    // Session tree, branching and handoff.
    Tree,
    BranchMessages,
    Fork,
    Branch,
    NavigateTree,
    ExportHtml,
    Handoff,
    // Subagents.
    Subagents,
    SubagentMessages { id: String },
    SubagentCancel { id: String },
    SubagentSteer,
    // Live voice and dictation.
    LiveStart,
    LiveStop,
    LiveMute,
    DictationStart,
    DictationStop,
    // Session toggles.
    SetSlow,
    SetAutoCompaction,
    SetAutoRetry,
    SetCacheWarming,
    SetSteeringMode,
    SetFollowUpMode,
    SetInterruptMode,
    // Worker-local session lifecycle (new/switch inside one omp process).
    NewSession,
    SwitchSession,
    // Direct omp RPC features exposed in Nyx's session menu / composer.
    Bash { command: String },
    ClearContext,
    CopyLastReply,
    AbortAndDeliver,
    AbortAndRestore,
    ExtendedContext { want: bool },
    Prediction { token: u64 },
    BtwHistory,
}

pub struct PendingRpc {
    pub kind: RpcKind,
    pub deadline: Option<Instant>,
}

pub enum BgEvent {
    SessionReady {
        worker_id: u64,
        result: Result<Arc<OmpSession>, String>,
        resume: Option<String>,
        approval: Option<String>,
    },
    Sessions(Result<Vec<SessionInfo>, String>),
    DeleteSession { path: String, result: Result<(), String>, active: bool },
    Models(Result<Catalog, String>),
    ModelsRefresh(Result<String, String>),
    Usage(UsageReport),
    OmpConfig { all: Result<Value, String>, global: Result<Value, String>, enums: HashMap<String, Vec<String>> },
    OmpSet { key: String, reset: bool, result: Result<(), String> },
    FileRead(Result<FileDoc, String>),
    FileWritten { name: String, result: Result<(), String> },
    OmpPath { omp: String, agent_dir: PathBuf, version: Option<String> },
    /// Result of an omp CLI call that should be parsed as JSON (or kept as text when not JSON).
    CliValue { tag: String, result: Result<Value, String> },
    /// Result of an omp CLI call that is plain text.
    CliText { tag: String, result: Result<String, String> },
    /// Latest GitHub release check result.
    UpdateCheck(Result<Option<crate::update::Release>, String>),
    /// Downloaded update staged for install.
    UpdateDownloaded(Result<std::path::PathBuf, String>),
}

/// Full state owned by one workspace-bound `omp --mode rpc-ui` worker.
///
/// The active worker's state lives in `NyxApp`'s top-level fields (so the large amount of UI
/// code reads `self.chat`, `self.session`, ... unchanged); when switching workers these fields
/// are swapped into/out of the inactive `WorkerEntry` stored in `NyxApp::workers`.
pub struct WorkerRuntime {
    pub session: Option<Arc<OmpSession>>,
    pub session_id: Option<String>,
    pub branch: Option<String>,
    pub approval_mode: String,
    pub active_resume: Option<String>,
    pub starting: bool,
    pub starting_since: Option<Instant>,
    pub session_ready: bool,
    pub bootstrap_started: bool,
    pub last_poll: Instant,
    pub since: u64,
    pub chat: ChatState,
    pub history_raw: Vec<Value>,
    pub pending: HashMap<String, PendingRpc>,
    pub cmd_seq: u64,
    pub last_error: Option<String>,
    pub composer: String,
}

impl Default for WorkerRuntime {
    fn default() -> Self {
        Self {
            session: None,
            session_id: None,
            branch: None,
            approval_mode: "always-ask".into(),
            active_resume: None,
            starting: false,
            starting_since: None,
            session_ready: false,
            bootstrap_started: false,
            last_poll: Instant::now() - Duration::from_secs(1),
            since: 0,
            chat: ChatState::default(),
            history_raw: Vec::new(),
            pending: HashMap::new(),
            cmd_seq: 0,
            last_error: None,
            composer: String::new(),
        }
    }
}

pub struct WorkerEntry {
    pub id: u64,
    pub name: String,
    pub cwd: PathBuf,
    pub runtime: WorkerRuntime,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

pub struct Toast {
    pub id: u64,
    pub text: String,
    pub kind: ToastKind,
    pub until: f64,
    pub created: f64,
}

#[derive(Default)]
pub struct CaretAnim {
    pub from: Pos2,
    pub to: Pos2,
    pub start: f64,
    pub height: f32,
    pub init: bool,
}

impl CaretAnim {
    pub fn pos(&self, now: f64) -> Pos2 {
        let t = ((now - self.start) / 0.085).clamp(0.0, 1.0) as f32;
        let eased = 1.0 - (1.0 - t).powi(3);
        self.from + (self.to - self.from) * eased
    }

    pub fn settle(&mut self, now: f64) -> bool {
        if !self.init {
            return false;
        }
        let t = ((now - self.start) / 0.085).clamp(0.0, 1.0) as f32;
        t < 1.0
    }
}

impl Default for Palette {
    fn default() -> Self {
        Palette::new("violet", "constellation")
    }
}

#[derive(Default)]
pub struct PickerState {
    pub query: String,
    pub rows: Vec<Value>,
    pub recent: usize,
    pub total: usize,
    pub loading: bool,
    pub error: Option<String>,
    pub changed_at: Option<Instant>,
    pub token: u64,
}

/// Composer ghost-text prediction governed by omp's `composer.predictions`.
#[derive(Default)]
pub struct PredictionState {
    pub suffix: String,
    pub for_text: String,
    pub changed_at: Option<Instant>,
    pub token: u64,
    pub in_flight: bool,
}

#[derive(Clone)]
pub struct ExtensionWidget {
    pub key: String,
    pub lines: Vec<String>,
    pub above_editor: bool,
}

#[derive(Clone)]
pub enum ConfirmAction {
    NewSession,
    Resume { cwd: String, path: String },
    Approval { mode: String },
    DeleteSession { path: String, title: String },
}

pub struct ConfirmModal {
    pub title: String,
    pub body: String,
    pub confirm_label: String,
    pub action: ConfirmAction,
    pub danger: bool,
}

#[derive(Clone)]
pub enum PromptAction {
    RenameSession,
    NewGoal,
}

pub struct PromptModal {
    pub title: String,
    pub label: String,
    pub value: String,
    pub placeholder: String,
    pub multiline: bool,
    pub confirm_label: String,
    pub action: PromptAction,
    pub error: Option<String>,
}

pub struct LinkModal {
    pub title: String,
    pub url: String,
    pub body: String,
}

pub struct UiModal {
    pub req: Value,
    pub id: String,
    pub method: String,
    pub title: String,
    pub message: String,
    pub secret: bool,
    pub placeholder: String,
    pub value: String,
    pub options: Vec<String>,
    pub option_descs: Vec<String>,
    pub multi: bool,
    pub markable: usize,
    pub selected: Vec<usize>,
    pub approval: bool,
    pub plan_file: Option<String>,
    pub questions: Vec<AskDraft>,
    pub fields: Vec<FormField>,
    pub error: Option<String>,
}

pub struct AskOption {
    pub label: String,
    pub description: String,
    pub preview: String,
}

pub struct AskDraft {
    pub id: String,
    pub header: String,
    pub question: String,
    pub multi: bool,
    pub options: Vec<AskOption>,
    pub selected: Vec<usize>,
    pub custom: String,
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FormKind {
    Text,
    Number,
    Secret,
    TextArea,
    Select,
    Radio,
    Checkbox,
    Range,
    Color,
    Hidden,
}

pub struct FormField {
    pub name: String,
    pub label: String,
    pub group_title: String,
    pub kind: FormKind,
    pub value: String,
    pub options: Vec<(String, String)>,
    pub checked: bool,
    pub placeholder: String,
    pub min: String,
    pub max: String,
    pub step: String,
    pub required: bool,
    pub disabled: bool,
    pub readonly: bool,
}

impl FormField {
    pub fn new(name: impl Into<String>, label: impl Into<String>, kind: FormKind, value: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            label: label.into(),
            group_title: String::new(),
            kind,
            value: value.into(),
            options: Vec::new(),
            checked: false,
            placeholder: String::new(),
            min: String::new(),
            max: String::new(),
            step: String::new(),
            required: false,
            disabled: false,
            readonly: false,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum PickerMode {
    Workspace,
    NewWorker,
    Attach,
    Mention,
}

pub struct FilePickerModal {
    pub mode: PickerMode,
    pub path: PathBuf,
    pub input: String,
    pub entries: Vec<FileEntry>,
    pub error: Option<String>,
}

#[derive(Clone)]
pub enum PaletteAction {
    NewSession,
    View(View),
    SettingsTab(crate::settings::SettingsTab),
    Send(String),
    ToggleSidebar,
    ToggleMotion,
    Rename,
    Compact,
    StopWorker,
    Language(Lang),
    ReloadSessions,
    SessionTree,
    NewWorker,
    CheckUpdate,
    Quit,
}

pub struct PaletteItem {
    pub label: String,
    pub hint: String,
    pub icon: Icon,
    pub action: PaletteAction,
}

pub struct PaletteModal {
    pub query: String,
    pub index: usize,
}

pub enum Modal {
    Confirm(ConfirmModal),
    Prompt(PromptModal),
    Ui(UiModal),
    Workspace(FilePickerModal),
    Palette(PaletteModal),
    Link(LinkModal),
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum PopoverKind {
    Model,
    Thinking,
    Approval,
    Goal,
    SessionMenu,
    Workspace,
    Language,
}

pub struct PopoverState {
    pub kind: PopoverKind,
    pub anchor: Rect,
    pub opened_frame: u64,
}

pub struct NyxApp {
    pub pal: Palette,
    pub cfg: NyxConfig,
    pub lang: Lang,
    pub home: PathBuf,
    pub omp: String,
    pub agent_dir: PathBuf,
    pub omp_version: Option<String>,
    pub defaults: BootstrapDefaults,
    pub session: Option<Arc<OmpSession>>,
    pub session_id: Option<String>,
    pub session_cwd: PathBuf,
    pub branch: Option<String>,
    pub approval_mode: String,
    pub active_resume: Option<String>,
    pub starting: bool,
    pub starting_since: Option<Instant>,
    pub session_ready: bool,
    pub bootstrap_started: bool,
    pub last_poll: Instant,
    pub since: u64,
    pub chat: ChatState,
    pub history_raw: Vec<Value>,
    pub pending: HashMap<String, PendingRpc>,
    pub cmd_seq: u64,
    pub resume_retries: HashSet<String>,
    pub view: View,
    pub sidebar_collapsed: bool,
    pub recent_ws: Vec<String>,
    pub composer: String,
    pub composer_focused: bool,
    pub composer_cursor: usize,
    pub focus_composer: bool,
    pub caret: CaretAnim,
    pub attachments: Vec<Attachment>,
    pub slash_dismissed: bool,
    pub slash_index: usize,
    pub picker: PickerState,
    pub prediction: PredictionState,
    pub extension_widgets: Vec<ExtensionWidget>,
    pub popover: Option<PopoverState>,
    pub modal: Option<Modal>,
    pub ui_queue: VecDeque<Value>,
    pub ui_active_id: Option<String>,
    pub ui_deadline: Option<Instant>,
    pub toasts: Vec<Toast>,
    pub toast_seq: u64,
    pub bg_tx: Sender<BgEvent>,
    pub bg_rx: Receiver<BgEvent>,
    pub sessions: crate::pages::SessionsState,
    pub models: crate::pages::ModelsState,
    pub usage: crate::pages::UsageState,
    pub settings: SettingsState,
    pub frame_no: u64,
    pub now: f64,
    pub theme_style_key: (String, String, u32, String),
    pub window_title: String,
    pub login_more_open: bool,
    pub last_error: Option<String>,
    pub logo: Option<egui::TextureHandle>,
    // Extended surfaces: session tree, agents/jobs, voice/dictation, host bridge, integrations.
    pub tree: crate::extras::TreeState,
    pub agents: crate::extras::AgentsState,
    pub live: crate::extras::LiveState,
    pub dictation: crate::extras::DictationState,
    pub host: crate::extras::HostState,
    pub integrations: crate::integrations::IntegrationsState,
    pub image_cache: HashMap<String, egui::TextureHandle>,
    // Multi-worker management: each worker is a workspace-bound omp process with its own sessions.
    pub workers: Vec<WorkerEntry>,
    pub active_worker: u64,
    pub next_worker_id: u64,
    // System tray, self-update, lifecycle.
    pub tray: Option<crate::tray::TrayHandle>,
    pub tray_error: Option<String>,
    pub tray_lang: Lang,
    pub update: crate::update::UpdateState,
    pub recording: crate::recording::RecordingController,
    pub quitting: bool,
    pub last_ctx: Option<egui::Context>,
    pub startup_view_pending: bool,
    pub screenshot_path: Option<PathBuf>,
    pub screenshot_delay_ms: u64,
    pub screenshot_started: Instant,
    pub screenshot_requested: bool,
    pub screenshot_requested_at: Option<Instant>,
    pub screenshot_saved: Arc<std::sync::atomic::AtomicBool>,
    pub tray_init_pending: bool,
}

impl NyxApp {
    pub fn new(cc: &eframe::CreationContext<'_>, startup: StartupOptions) -> Self {
        let ctx = &cc.egui_ctx;
        crate::window_chrome::apply_platform_shape(cc);
        theme::setup_fonts(ctx);
        let mut cfg = load_nyx_config();
        if let Some(lang) = startup.lang {
            cfg.lang = lang.code().to_string();
        }
        let lang = Lang::from_code(&cfg.lang);
        let pal = Palette::new(&cfg.accent, &cfg.background);
        ctx.data_mut(|d| d.insert_temp(Id::unique("nyx-palette"), pal));
        theme::apply_style(ctx, &pal, cfg.font_scale, &cfg.density);

        let home = config::home_dir();
        let (omp_bin, agent_dir, version) = omp_binary_info(&cfg.omp_path, &home);
        let defaults = backend::load_bootstrap_defaults(&omp_bin);
        let (tx, rx) = mpsc::channel();
        let logo = load_logo_texture(ctx);
        let cwd = if !cfg.last_cwd.is_empty() && Path::new(&cfg.last_cwd).is_dir() {
            PathBuf::from(&cfg.last_cwd)
        } else {
            std::env::current_dir().ok().filter(|p| p.is_dir()).unwrap_or_else(|| home.clone())
        };
        let approval = defaults.approval_mode.clone().unwrap_or_else(|| "always-ask".into());
        let mut workspaces: Vec<PathBuf> = cfg
            .worker_workspaces
            .iter()
            .map(|s| PathBuf::from(s.trim()))
            .filter(|p| !p.as_os_str().is_empty() && p.is_dir())
            .collect();
        if !workspaces.iter().any(|p| same_workspace(p, &cwd)) {
            workspaces.push(cwd.clone());
        }
        let mut workers: Vec<WorkerEntry> = Vec::new();
        for path in workspaces {
            if workers.iter().any(|w: &WorkerEntry| same_workspace(&w.cwd, &path)) {
                continue;
            }
            let id = workers.len() as u64 + 1;
            let branch = git_branch(&path);
            workers.push(WorkerEntry {
                id,
                name: worker_name(&path),
                cwd: path,
                runtime: WorkerRuntime { approval_mode: approval.clone(), branch, ..Default::default() },
            });
        }
        let active_worker = workers
            .iter()
            .find(|w| same_workspace(&w.cwd, &cwd))
            .map(|w| w.id)
            .unwrap_or(1);
        let next_worker_id = workers.iter().map(|w| w.id).max().unwrap_or(0) + 1;

        let mut app = Self {
            pal,
            cfg,
            lang,
            home,
            omp: omp_bin.clone(),
            agent_dir,
            omp_version: version,
            defaults,
            session: None,
            session_id: None,
            session_cwd: cwd.clone(),
            branch: git_branch(&cwd),
            approval_mode: approval.clone(),
            active_resume: None,
            starting: false,
            starting_since: None,
            session_ready: false,
            bootstrap_started: false,
            last_poll: Instant::now() - Duration::from_secs(1),
            since: 0,
            chat: ChatState::default(),
            history_raw: Vec::new(),
            pending: HashMap::new(),
            cmd_seq: 0,
            resume_retries: HashSet::new(),
            view: View::Chat,
            sidebar_collapsed: false,
            recent_ws: vec![cwd.to_string_lossy().to_string()],
            composer: String::new(),
            composer_focused: false,
            composer_cursor: 0,
            focus_composer: false,
            caret: CaretAnim::default(),
            attachments: Vec::new(),
            slash_dismissed: false,
            slash_index: 0,
            picker: PickerState::default(),
            prediction: PredictionState::default(),
            extension_widgets: Vec::new(),
            popover: None,
            modal: None,
            ui_queue: VecDeque::new(),
            ui_active_id: None,
            ui_deadline: None,
            toasts: Vec::new(),
            toast_seq: 0,
            bg_tx: tx,
            bg_rx: rx,
            sessions: crate::pages::SessionsState::default(),
            models: crate::pages::ModelsState::default(),
            usage: crate::pages::UsageState::default(),
            settings: SettingsState::default(),
            frame_no: 0,
            now: 0.0,
            theme_style_key: (String::new(), String::new(), 0, String::new()),
            window_title: "Nyx".into(),
            login_more_open: false,
            last_error: None,
            logo,
            tree: crate::extras::TreeState::default(),
            agents: crate::extras::AgentsState::default(),
            live: crate::extras::LiveState::default(),
            dictation: crate::extras::DictationState::default(),
            host: crate::extras::HostState::default(),
            integrations: crate::integrations::IntegrationsState::default(),
            image_cache: HashMap::new(),
            workers,
            active_worker,
            next_worker_id,
            tray: None,
            tray_error: None,
            tray_lang: lang,
            update: crate::update::UpdateState::new(),
            recording: {
                let mut rec = crate::recording::RecordingController::default();
                rec.set_omp(omp_bin);
                rec
            },
            quitting: false,
            last_ctx: None,
            startup_view_pending: startup.view.is_some(),
            screenshot_path: startup.screenshot,
            screenshot_delay_ms: startup.screenshot_delay_ms,
            screenshot_started: Instant::now(),
            screenshot_requested: false,
            screenshot_requested_at: None,
            screenshot_saved: Arc::new(std::sync::atomic::AtomicBool::new(false)),
            tray_init_pending: true,
        };
        if let Some(view) = startup.view {
            app.view = view;
        }
        if let Some(path) = startup.play {
            if let Err(e) = app.recording.open_player(ctx, &path) {
                app.toast(format!("Could not open recording: {e}"), ToastKind::Error);
            }
        }
        if let Some(tab) = startup.settings_tab {
            app.settings.tab = tab;
        }
        app.sidebar_collapsed = app.cfg.sidebar_collapsed;
        app.spawn_sessions(ctx);
        app.start_session(ctx, cwd, None, Some(approval), None, None);
        if app.cfg.auto_update {
            app.spawn_update_check(ctx);
        }
        app
    }

    fn tick_screenshot(&mut self, ctx: &egui::Context) {
        let Some(path) = self.screenshot_path.clone() else { return };
        use std::sync::atomic::Ordering;
        if self.screenshot_requested {
            if self.screenshot_saved.load(Ordering::SeqCst) {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                return;
            }
            if self
                .screenshot_requested_at
                .map(|t| t.elapsed() > Duration::from_secs(15))
                .unwrap_or(false)
            {
                eprintln!("nyx: screenshot timed out");
                std::process::exit(1);
            }
            ctx.request_repaint_after(Duration::from_millis(30));
            return;
        }
        if self.screenshot_started.elapsed() < Duration::from_millis(self.screenshot_delay_ms) {
            ctx.request_repaint_after(Duration::from_millis(50));
            return;
        }
        self.screenshot_requested = true;
        self.screenshot_requested_at = Some(Instant::now());
        let saved = self.screenshot_saved.clone();
        let ctx2 = ctx.clone();
        ctx.request_screenshot(move |image| {
            let [w, h] = image.resolution();
            let rgba = image.as_raw();
            let result = image::RgbaImage::from_raw(w as u32, h as u32, rgba.to_vec())
                .ok_or_else(|| "invalid screenshot buffer".to_string())
                .and_then(|buf| buf.save(&path).map_err(|e| e.to_string()));
            match result {
                Ok(()) => eprintln!("nyx: screenshot saved to {}", path.display()),
                Err(e) => eprintln!("nyx: screenshot failed: {e}"),
            }
            saved.store(true, Ordering::SeqCst);
            ctx2.request_repaint();
        });
        ctx.request_repaint();
    }

    pub fn toast(&mut self, text: impl Into<String>, kind: ToastKind) {
        let clean = text.into();
        let clean = clean.trim();
        if clean.is_empty() {
            return;
        }
        self.toast_seq += 1;
        let ttl = match kind {
            ToastKind::Error => 6.5,
            ToastKind::Warning => 5.0,
            ToastKind::Success => 3.4,
            ToastKind::Info => 3.8,
        };
        self.toasts.push(Toast {
            id: self.toast_seq,
            text: clean.chars().take(600).collect(),
            kind,
            until: self.now + ttl,
            created: self.now,
        });
        if self.toasts.len() > 6 {
            let excess = self.toasts.len() - 6;
            self.toasts.drain(0..excess);
        }
    }

    pub fn save_cfg(&mut self) {
        if let Err(e) = save_nyx_config(&self.cfg) {
            self.toast(format!("Could not save preferences: {e}"), ToastKind::Error);
        }
    }

    fn refresh_theme_if_changed(&mut self, ctx: &egui::Context) {
        let key = (
            self.cfg.accent.clone(),
            self.cfg.background.clone(),
            (self.cfg.font_scale * 100.0).round() as u32,
            self.cfg.density.clone(),
        );
        if key != self.theme_style_key {
            self.theme_style_key = key;
            self.pal = Palette::new(&self.cfg.accent, &self.cfg.background);
            ctx.data_mut(|d| d.insert_temp(Id::unique("nyx-palette"), self.pal));
            theme::apply_style(ctx, &self.pal, self.cfg.font_scale, &self.cfg.density);
        }
    }

    pub(crate) fn spawn_sessions(&mut self, ctx: &egui::Context) {
        if self.sessions.loading {
            return;
        }
        self.sessions.loading = true;
        self.sessions.error = None;
        let agent = self.agent_dir.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = Ok(backend::scan_sessions(&agent));
            let _ = tx.send(BgEvent::Sessions(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_models(&mut self, ctx: &egui::Context) {
        if self.models.loading {
            return;
        }
        self.models.loading = true;
        self.models.error = None;
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = backend::load_models(&omp);
            let _ = tx.send(BgEvent::Models(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_models_refresh(&mut self, ctx: &egui::Context) {
        if self.models.refreshing {
            return;
        }
        self.models.refreshing = true;
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        self.toast(tr(self.lang, "Refreshing model catalog…", "正在刷新模型目录…", "正在重新整理模型目錄…"), ToastKind::Info);
        std::thread::spawn(move || {
            let res = backend::refresh_models(&omp);
            let _ = tx.send(BgEvent::ModelsRefresh(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_usage(&mut self, ctx: &egui::Context) {
        if self.usage.loading {
            return;
        }
        self.usage.loading = true;
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let report = backend::load_usage(&omp);
            let _ = tx.send(BgEvent::Usage(report));
            ctx.request_repaint();
        });
    }

    pub fn spawn_omp_config(&mut self, ctx: &egui::Context) {
        if self.settings.omp_loading {
            return;
        }
        self.settings.omp_loading = true;
        self.settings.omp_error = None;
        let repaint_ctx = ctx.clone();
        let tx = self.bg_tx.clone();
        let omp = self.omp.clone();
        std::thread::spawn(move || {
            let all = backend::load_omp_settings(&omp, "all");
            let global = backend::load_omp_settings(&omp, "global");
            let enums = backend::load_omp_enum_values(&omp);
            let _ = tx.send(BgEvent::OmpConfig { all, global, enums });
            repaint_ctx.request_repaint();
        });
    }

    pub fn spawn_set_setting(&mut self, ctx: &egui::Context, key: String, value: Option<String>) {
        let reset = value.is_none();
        if self.settings.omp_saving.contains(&key) {
            return;
        }
        self.settings.omp_saving.insert(key.clone());
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        let key_thread = key.clone();
        std::thread::spawn(move || {
            let result = match value {
                Some(v) => backend::set_omp_setting(&omp, &key_thread, &v),
                None => backend::reset_omp_setting(&omp, &key_thread),
            };
            let _ = tx.send(BgEvent::OmpSet { key: key_thread, reset, result });
            ctx.request_repaint();
        });
    }

    pub fn spawn_file_read(&mut self, ctx: &egui::Context, name: String) {
        let name = if name.is_empty() { "config.yml".to_string() } else { name };
        self.settings.file_loading = true;
        self.settings.file_error = None;
        self.settings.file_name = name.clone();
        let agent = self.agent_dir.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let res = backend::read_omp_file(&agent, &name);
            let _ = tx.send(BgEvent::FileRead(res));
            ctx.request_repaint();
        });
    }

    pub fn spawn_file_write(&mut self, ctx: &egui::Context) {
        if self.settings.file_saving {
            return;
        }
        self.settings.file_saving = true;
        let agent = self.agent_dir.clone();
        let name = self.settings.file_name.clone();
        let content = self.settings.file_content.clone();
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = backend::write_omp_file(&agent, &name, &content);
            let _ = tx.send(BgEvent::FileWritten { name, result });
            ctx.request_repaint();
        });
    }

    pub fn start_session(
        &mut self,
        ctx: &egui::Context,
        cwd: PathBuf,
        resume: Option<String>,
        approval: Option<String>,
        model: Option<String>,
        thinking: Option<String>,
    ) {
        if self.starting {
            return;
        }
        if !cwd.is_dir() {
            self.toast(
                format!("Workspace is not a directory: {}", cwd.display()),
                ToastKind::Error,
            );
            return;
        }
        self.starting = true;
        self.starting_since = Some(Instant::now());
        self.last_error = None;
        let worker_id = self.active_worker;
        let omp = self.omp.clone();
        let opts = SpawnOptions {
            cwd: cwd.clone(),
            resume: resume.clone(),
            model,
            thinking,
            approval_mode: approval.clone().or_else(|| Some(self.approval_mode.clone())),
            prewalk: self.defaults.prewalk,
            advisor: self.defaults.advisor,
            no_session: false,
        };
        let tx = self.bg_tx.clone();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = OmpSession::spawn(&omp, opts)
                .and_then(|s| s.wait_ready(Duration::from_secs(30)).map(|_| s));
            let _ = tx.send(BgEvent::SessionReady { worker_id, result, resume, approval });
            ctx.request_repaint();
        });
    }

    /// Spawn an omp process bound to `cwd` for a new worker and make it active.
    pub fn create_worker(&mut self, ctx: &egui::Context, cwd: PathBuf) -> u64 {
        self.create_worker_with(ctx, cwd, None)
    }

    pub fn create_worker_with(&mut self, ctx: &egui::Context, cwd: PathBuf, resume: Option<String>) -> u64 {
        if let Some(existing) = self
            .workers
            .iter()
            .find(|w| same_workspace(&w.cwd, &cwd))
            .map(|w| w.id)
        {
            if existing != self.active_worker {
                self.switch_worker(ctx, existing);
            }
            return existing;
        }
        let id = self.next_worker_id;
        self.next_worker_id += 1;
        let runtime = WorkerRuntime {
            approval_mode: self.approval_mode.clone(),
            active_resume: resume,
            ..Default::default()
        };
        self.workers.push(WorkerEntry { id, name: worker_name(&cwd), cwd, runtime });
        self.switch_worker(ctx, id);
        id
    }

    pub fn close_worker(&mut self, ctx: &egui::Context, id: u64) {
        let Some(name) = self.workers.iter().find(|w| w.id == id).map(|w| w.name.clone()) else { return };
        let was_active = id == self.active_worker;
        if was_active {
            if let Some(session) = self.session.take() {
                session.kill();
            }
            self.chat.reset();
            self.history_raw.clear();
            self.pending.clear();
            self.active_resume = None;
            self.workers.retain(|w| w.id != id);
            if self.workers.is_empty() {
                let new_id = self.next_worker_id;
                self.next_worker_id += 1;
                let cwd = self.session_cwd.clone();
                self.workers.push(WorkerEntry {
                    id: new_id,
                    name: worker_name(&cwd),
                    cwd,
                    runtime: WorkerRuntime { approval_mode: self.approval_mode.clone(), ..Default::default() },
                });
            }
            let next = self.workers[0].id;
            // Sentinel: the removed worker's runtime is gone, so switch_worker must not save into it.
            self.active_worker = 0;
            self.switch_worker(ctx, next);
        } else if let Some(idx) = self.worker_index(id) {
            if let Some(session) = self.workers[idx].runtime.session.take() {
                session.kill();
            }
            self.workers.remove(idx);
        }
        if !was_active {
            self.persist_workers();
            self.save_cfg();
        }
        self.toast(
            format!("{} · {name}", tr(self.lang, "Worker closed", "工作进程已关闭", "工作程序已關閉")),
            ToastKind::Info,
        );
    }

    pub fn worker_index(&self, id: u64) -> Option<usize> {
        self.workers.iter().position(|w| w.id == id)
    }

    /// Snapshot the multi-worker workspace list and active folder into preferences so the
    /// worker rail survives an app restart.
    fn persist_workers(&mut self) {
        let mut paths: Vec<PathBuf> = Vec::new();
        for w in &self.workers {
            if !paths.iter().any(|p| same_workspace(p, &w.cwd)) {
                paths.push(w.cwd.clone());
            }
        }
        self.cfg.worker_workspaces = paths.iter().map(|p| p.to_string_lossy().to_string()).collect();
        self.cfg.last_cwd = self.session_cwd.to_string_lossy().to_string();
    }

    fn take_active_runtime(&mut self) -> WorkerRuntime {
        WorkerRuntime {
            session: self.session.take(),
            session_id: self.session_id.take(),
            branch: std::mem::take(&mut self.branch),
            approval_mode: std::mem::take(&mut self.approval_mode),
            active_resume: self.active_resume.take(),
            starting: std::mem::replace(&mut self.starting, false),
            starting_since: self.starting_since.take(),
            session_ready: std::mem::replace(&mut self.session_ready, false),
            bootstrap_started: std::mem::replace(&mut self.bootstrap_started, false),
            last_poll: std::mem::replace(&mut self.last_poll, Instant::now() - Duration::from_secs(1)),
            since: std::mem::replace(&mut self.since, 0),
            chat: std::mem::take(&mut self.chat),
            history_raw: std::mem::take(&mut self.history_raw),
            pending: std::mem::take(&mut self.pending),
            cmd_seq: std::mem::replace(&mut self.cmd_seq, 0),
            last_error: self.last_error.take(),
            composer: std::mem::take(&mut self.composer),
        }
    }

    fn put_active_runtime(&mut self, rt: WorkerRuntime) {
        self.session = rt.session;
        self.session_id = rt.session_id;
        self.branch = rt.branch;
        self.approval_mode = if rt.approval_mode.is_empty() { "always-ask".into() } else { rt.approval_mode };
        self.active_resume = rt.active_resume;
        self.starting = rt.starting;
        self.starting_since = rt.starting_since;
        self.session_ready = rt.session_ready;
        self.bootstrap_started = rt.bootstrap_started;
        self.last_poll = rt.last_poll;
        self.since = rt.since;
        self.chat = rt.chat;
        self.history_raw = rt.history_raw;
        self.pending = rt.pending;
        self.cmd_seq = rt.cmd_seq;
        self.last_error = rt.last_error;
        self.composer = rt.composer;
        self.composer_cursor = self.composer.len();
    }

    pub fn switch_worker(&mut self, ctx: &egui::Context, id: u64) {
        if self.workers.is_empty() || id == self.active_worker || self.worker_index(id).is_none() {
            return;
        }
        if let Some(old_idx) = self.worker_index(self.active_worker) {
            let rt = self.take_active_runtime();
            self.workers[old_idx].runtime = rt;
        } else {
            // Active worker was already removed; drop its live view state without saving.
            self.session = None;
            self.chat.reset();
            self.history_raw.clear();
            self.pending.clear();
        }
        let Some(idx) = self.worker_index(id) else { return };
        self.active_worker = id;
        self.session_cwd = self.workers[idx].cwd.clone();
        let rt = std::mem::take(&mut self.workers[idx].runtime);
        let had_session = rt.session.is_some();
        self.put_active_runtime(rt);
        if self.branch.is_none() {
            self.branch = git_branch(&self.session_cwd);
        }
        self.popover = None;
        self.composer_focused = false;
        self.focus_composer = true;
        self.attachments.clear();
        self.slash_dismissed = false;
        self.view = View::Chat;
        self.persist_workers();
        self.save_cfg();
        if !had_session && !self.starting {
            let resume = self.active_resume.clone();
            self.start_session(ctx, self.session_cwd.clone(), resume, None, None, None);
        }
    }

    // ------------------------------------------------------------------
    // Self-update and tray helpers
    // ------------------------------------------------------------------
    pub fn spawn_update_check(&mut self, ctx: &egui::Context) {
        if self.update.checking {
            return;
        }
        self.update.checking = true;
        self.update.error = None;
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::update::check();
            let _ = tx.send(BgEvent::UpdateCheck(result));
            repaint.request_repaint();
        });
    }

    pub fn spawn_update_download(&mut self, ctx: &egui::Context) {
        if self.update.downloading || self.update.staged.is_some() {
            return;
        }
        let Some(release) = self.update.latest.clone() else {
            self.toast(tr(self.lang, "No update release to download", "没有可下载的更新版本", "沒有可下載的更新版本"), ToastKind::Warning);
            return;
        };
        if release.asset.is_none() {
            self.toast(tr(self.lang, "This release has no binary for this platform", "该版本没有适用于此平台的二进制文件", "該版本沒有適用於此平台的二進位檔"), ToastKind::Warning);
            return;
        }
        self.update.downloading = true;
        self.update.error = None;
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = crate::update::download(&release);
            let _ = tx.send(BgEvent::UpdateDownloaded(result));
            repaint.request_repaint();
        });
    }

    pub fn install_staged_update(&mut self, ctx: &egui::Context) {
        let Some(staged) = self.update.staged.clone() else { return };
        match crate::update::launch_install(&staged) {
            Ok(_) => {
                self.update.install_started = true;
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            Err(e) => {
                self.update.install_error = Some(e.clone());
                self.toast(e, ToastKind::Error);
            }
        }
    }

    pub fn init_tray(&mut self, ctx: &egui::Context) {
        if !self.cfg.tray {
            crate::tray::teardown(self.tray.take());
            return;
        }
        crate::tray::teardown(self.tray.take());
        match crate::tray::init(ctx, self.lang) {
            Ok(handle) => {
                self.tray = Some(handle);
                self.tray_error = None;
                self.tray_lang = self.lang;
            }
            Err(e) => {
                eprintln!("nyx: system tray unavailable: {e}");
                self.tray = None;
                self.tray_error = Some(e);
            }
        }
    }

    pub fn set_tray_enabled(&mut self, ctx: &egui::Context, on: bool) {
        self.cfg.tray = on;
        self.save_cfg();
        if on {
            self.init_tray(ctx);
        } else {
            crate::tray::teardown(self.tray.take());
        }
    }

    fn show_main_window(&self, ctx: &egui::Context) {
        ctx.send_viewport_cmd(egui::ViewportCommand::Visible(true));
        ctx.send_viewport_cmd(egui::ViewportCommand::Minimized(false));
        ctx.send_viewport_cmd(egui::ViewportCommand::Focus);
    }

    fn process_tray(&mut self, ctx: &egui::Context) {
        let actions = self.tray.as_ref().map(|t| t.drain()).unwrap_or_default();
        for action in actions {
            match action {
                crate::tray::TrayAction::Show => self.show_main_window(ctx),
                crate::tray::TrayAction::NewSession => {
                    self.show_main_window(ctx);
                    self.new_session(ctx);
                }
                crate::tray::TrayAction::NewWorker => {
                    self.show_main_window(ctx);
                    self.open_file_picker(PickerMode::NewWorker, self.home.clone());
                }
                crate::tray::TrayAction::CheckUpdate => {
                    self.show_main_window(ctx);
                    self.view = View::Settings;
                    self.settings.tab = crate::settings::SettingsTab::Updates;
                    self.on_view_enter(ctx);
                    self.spawn_update_check(ctx);
                }
                crate::tray::TrayAction::Quit => {
                    self.quitting = true;
                    ctx.send_viewport_cmd(egui::ViewportCommand::Close);
                }
            }
        }
    }

    pub fn new_session(&mut self, ctx: &egui::Context) {
        self.new_session_impl(ctx, false)
    }

    /// Force a new session after the confirmation modal was accepted.
    pub fn new_session_confirmed(&mut self, ctx: &egui::Context) {
        self.new_session_impl(ctx, true)
    }

    fn new_session_impl(&mut self, ctx: &egui::Context, confirmed: bool) {
        if self.chat.streaming && !confirmed {
            self.open_confirm(
                ctx,
                tr(self.lang, "Start a new session?", "开始新会话？", "開始新工作階段？"),
                tr(
                    self.lang,
                    "omp is still working on the current turn. Starting a new session will abort it.",
                    "omp 仍在处理当前回合。开始新会话会中止它。",
                    "omp 仍在處理目前回合。開始新工作階段會中止它。",
                ),
                tr(self.lang, "New session", "新建会话", "新增工作階段"),
                ConfirmAction::NewSession,
                false,
            );
            return;
        }
        if self.starting {
            self.toast(tr(self.lang, "The worker is still starting", "工作进程仍在启动中", "工作程序仍在啟動中"), ToastKind::Info);
            return;
        }
        if self.session.is_some() && !self.chat.closed {
            if self.chat.ready {
                // omp keeps one process per workspace; new_session gives the same worker another
                // conversation without restarting it.
                if self.send_rpc(ctx, json!({"type": "new_session"}), RpcKind::NewSession, 30000) {
                    self.view = View::Chat;
                }
            } else {
                self.toast(tr(self.lang, "The worker is still loading", "工作进程仍在加载中", "工作程序仍在載入中"), ToastKind::Info);
            }
            return;
        }
        let cwd = self.session_cwd.clone();
        self.active_resume = None;
        self.start_session(ctx, cwd, None, None, None, None);
        self.view = View::Chat;
    }

    pub fn resume_session(&mut self, ctx: &egui::Context, path: String, cwd: String) {
        self.resume_session_impl(ctx, path, cwd, false)
    }

    pub fn resume_session_confirmed(&mut self, ctx: &egui::Context, path: String, cwd: String) {
        self.resume_session_impl(ctx, path, cwd, true)
    }

    fn resume_session_impl(&mut self, ctx: &egui::Context, path: String, cwd: String, confirmed: bool) {
        // Re-opening the session that is already active must never relaunch omp: a second
        // worker resuming the same file can fork it into a duplicate. Just return to chat.
        if self.active_file().as_deref() == Some(path.as_str())
            && !self.chat.messages.is_empty()
            && !self.starting
            && !self.chat.closed
        {
            self.view = View::Chat;
            self.popover = None;
            self.focus_composer = true;
            return;
        }
        let cwd_buf = if cwd.is_empty() {
            self.session_cwd.clone()
        } else {
            PathBuf::from(&cwd)
        };
        let target = self
            .workers
            .iter()
            .find(|w| same_workspace(&w.cwd, &cwd_buf))
            .map(|w| w.id);
        let target_streaming = match target {
            Some(id) if id == self.active_worker => self.chat.streaming,
            Some(id) => self
                .workers
                .iter()
                .find(|w| w.id == id)
                .map(|w| w.runtime.chat.streaming)
                .unwrap_or(false),
            None => false,
        };
        let target_id = target.unwrap_or(self.active_worker);
        if target_streaming && !confirmed {
            self.open_confirm(
                ctx,
                tr(self.lang, "Open another session?", "打开其他会话？", "開啟其他工作階段？"),
                tr(
                    self.lang,
                    "omp is still working on the current turn. Opening this session will abort it.",
                    "omp 仍在处理当前回合。打开此会话会中止它。",
                    "omp 仍在處理目前回合。開啟此工作階段會中止它。",
                ),
                tr(self.lang, "Open session", "打开会话", "開啟工作階段"),
                ConfirmAction::Resume { cwd, path },
                false,
            );
            return;
        }
        if target.is_none() {
            // A session from a folder with no live worker gets its own workspace-bound worker.
            self.create_worker_with(ctx, cwd_buf, Some(path));
            self.view = View::Chat;
            return;
        }
        if target_id != self.active_worker {
            if let Some(idx) = self.worker_index(target_id) {
                if self.workers[idx].runtime.session.is_none() {
                    // switch_worker auto-starts an offline worker; give it this session to resume.
                    self.workers[idx].runtime.active_resume = Some(path.clone());
                }
            }
            self.switch_worker(ctx, target_id);
            if self.starting {
                self.view = View::Chat;
                return;
            }
        }
        self.switch_active_session(ctx, path);
    }

    /// Switch the active worker to another session file (or resume it if no worker is running).
    fn switch_active_session(&mut self, ctx: &egui::Context, path: String) {
        if self.starting {
            // The pending SessionReady handler will notice active_resume differs from the
            // process launch flags and issue switch_session once the worker is ready.
            self.active_resume = Some(path);
            self.view = View::Chat;
            return;
        }
        if self.session.is_none() || self.chat.closed {
            self.active_resume = Some(path.clone());
            let cwd = self.session_cwd.clone();
            self.start_session(ctx, cwd, Some(path), None, None, None);
            self.view = View::Chat;
            return;
        }
        self.active_resume = Some(path.clone());
        self.send_rpc(
            ctx,
            json!({"type": "switch_session", "sessionPath": path}),
            RpcKind::SwitchSession,
            30000,
        );
    }

    fn reload_active_session_view(&mut self, resume: Option<String>) {
        self.chat.reset();
        self.history_raw.clear();
        self.pending.clear();
        self.active_resume = resume;
        self.bootstrap_started = false;
        self.session_ready = false;
        if let Some(session) = &self.session {
            self.since = session.latest_seq();
        }
    }

    pub fn switch_workspace(&mut self, ctx: &egui::Context, path: String) {
        if path.trim().is_empty() {
            return;
        }
        let p = PathBuf::from(&path);
        if !p.is_dir() {
            self.toast(format!("Not a folder: {path}"), ToastKind::Error);
            return;
        }
        if same_workspace(&p, &self.session_cwd) {
            self.view = View::Chat;
            self.popover = None;
            return;
        }
        if let Some(existing) = self.workers.iter().find(|w| same_workspace(&w.cwd, &p)).map(|w| w.id) {
            self.switch_worker(ctx, existing);
        } else {
            self.create_worker(ctx, p);
        }
        self.view = View::Chat;
    }

    pub fn restart_with_approval(&mut self, ctx: &egui::Context, mode: String) {
        if self.starting {
            return;
        }
        let cwd = self.session_cwd.clone();
        let resume = self.resume_for_restart();
        self.approval_mode = mode.clone();
        self.start_session(ctx, cwd, resume, Some(mode), None, None);
    }

    pub fn resume_for_restart(&self) -> Option<String> {
        if self.chat.messages.is_empty() {
            return None;
        }
        self.chat
            .session_file
            .clone()
            .or_else(|| self.active_resume.clone())
    }

    pub fn active_file(&self) -> Option<String> {
        self.active_resume.clone().or_else(|| {
            if self.chat.messages.is_empty() {
                None
            } else {
                self.chat.session_file.clone()
            }
        })
    }

    fn handle_bg_event(&mut self, ctx: &egui::Context, ev: BgEvent) {
        match ev {
            BgEvent::SessionReady { worker_id, result, resume, approval } => {
                if worker_id != self.active_worker {
                    // A background worker finished starting after the user switched away.
                    if let Some(idx) = self.worker_index(worker_id) {
                        let rt = &mut self.workers[idx].runtime;
                        rt.starting = false;
                        rt.starting_since = None;
                        match result {
                            Ok(session) => {
                                if let Some(old) = rt.session.take() {
                                    if old.id != session.id {
                                        old.kill();
                                    }
                                }
                                rt.session = Some(session.clone());
                                rt.session_id = Some(session.id.clone());
                                rt.active_resume = resume;
                                if let Some(mode) = approval {
                                    rt.approval_mode = mode;
                                }
                                rt.since = 0;
                                rt.bootstrap_started = false;
                                rt.session_ready = false;
                                rt.history_raw.clear();
                                rt.pending.clear();
                                rt.chat.reset();
                                rt.last_error = None;
                                rt.composer.clear();
                                rt.last_poll = Instant::now() - Duration::from_secs(1);
                                let name = self.workers[idx].name.clone();
                                self.toast(format!("{} · {name}", tr(self.lang, "Worker ready", "工作进程已就绪", "工作程序已就緒")), ToastKind::Success);
                            }
                            Err(e) => {
                                rt.last_error = Some(e.clone());
                                let name = self.workers[idx].name.clone();
                                self.toast(format!("{} · {name}: {e}", tr(self.lang, "Failed to start worker", "启动工作进程失败", "啟動工作程序失敗")), ToastKind::Error);
                            }
                        }
                    }
                    return;
                }
                self.starting = false;
                self.starting_since = None;
                match result {
                    Ok(session) => {
                        if let Some(old) = self.session.take() {
                            if old.id != session.id {
                                old.kill();
                            }
                        }
                        self.session = Some(session.clone());
                        self.session_id = Some(session.id.clone());
                        self.session_cwd = session.cwd.clone();
                        self.branch = git_branch(&session.cwd);
                        let desired_session = self.active_resume.clone();
                        self.active_resume = resume.clone();
                        let pending_switch = desired_session.filter(|p| resume.as_deref() != Some(p.as_str()));
                        if let Some(mode) = approval {
                            self.approval_mode = mode;
                        }
                        if let Some(idx) = self.worker_index(worker_id) {
                            self.workers[idx].cwd = session.cwd.clone();
                            self.workers[idx].name = worker_name(&session.cwd);
                        }
                        self.since = 0;
                        self.bootstrap_started = false;
                        self.session_ready = false;
                        self.history_raw.clear();
                        self.pending.clear();
                        self.chat.reset();
                        self.popover = None;
                        self.slash_dismissed = false;
                        self.composer_focused = false;
                        self.last_poll = Instant::now() - Duration::from_secs(1);
                        self.persist_workers();
                        if let Err(e) = save_nyx_config(&self.cfg) {
                            self.toast(format!("Could not save preferences: {e}"), ToastKind::Error);
                        }
                        if !self.recent_ws.iter().any(|p| p == &self.session_cwd.to_string_lossy()) {
                            self.recent_ws.insert(0, self.session_cwd.to_string_lossy().to_string());
                        }
                        self.toast(
                            if resume.is_some() {
                                tr(self.lang, "Session resumed", "会话已恢复", "工作階段已恢復")
                            } else {
                                tr(self.lang, "New session ready", "新会话已就绪", "新工作階段已就緒")
                            },
                            ToastKind::Success,
                        );
                        self.agent_dir = omp::find_agent_dir(&self.omp, &self.home);
                        self.spawn_sessions(ctx);
                        if let Some(path) = pending_switch {
                            self.switch_active_session(ctx, path);
                        }
                    }
                    Err(e) => {
                        self.last_error = Some(e.clone());
                        self.toast(
                            format!("{}: {e}", tr(self.lang, "Failed to start omp", "启动 omp 失败", "啟動 omp 失敗")),
                            ToastKind::Error,
                        );
                    }
                }
            }
            BgEvent::Sessions(res) => {
                self.sessions.loading = false;
                match res {
                    Ok(rows) => {
                        self.recent_ws.clear();
                        let cur = self.session_cwd.to_string_lossy().to_string();
                        self.recent_ws.push(cur);
                        for s in &rows {
                            if !s.cwd.is_empty()
                                && !self.recent_ws.iter().any(|p| p == &s.cwd)
                                && Path::new(&s.cwd).is_dir()
                            {
                                self.recent_ws.push(s.cwd.clone());
                            }
                        }
                        self.sessions.items = rows;
                    }
                    Err(e) => self.sessions.error = Some(e),
                }
            }
            BgEvent::DeleteSession { path, result, active } => {
                match result {
                    Ok(_) => {
                        self.toast(tr(self.lang, "Session deleted", "会话已删除", "工作階段已刪除"), ToastKind::Success);
                        self.sessions.items.retain(|s| s.path != path);
                        self.spawn_sessions(ctx);
                        if active {
                            // The worker that owned the deleted file is gone; open a fresh session.
                            self.chat.reset();
                            self.history_raw.clear();
                            self.new_session(ctx);
                        }
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
            BgEvent::Models(res) => {
                self.models.loading = false;
                match res {
                    Ok(cat) => {
                        self.models.catalog = Some(cat);
                        self.models.error = None;
                    }
                    Err(e) => self.models.error = Some(e),
                }
            }
            BgEvent::ModelsRefresh(res) => {
                self.models.refreshing = false;
                match res {
                    Ok(_) => {
                        self.toast(tr(self.lang, "Model catalog refreshed", "模型目录已刷新", "模型目錄已重新整理"), ToastKind::Success);
                        self.models.catalog = None;
                        self.spawn_models(ctx);
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
            BgEvent::Usage(report) => {
                self.usage.loading = false;
                self.usage.usage = report.usage;
                self.usage.stats = report.stats;
                self.usage.errors = report.errors;
                self.usage.fetched_at = report.fetched_at;
                self.usage.loaded = true;
            }
            BgEvent::OmpConfig { all, global, enums } => {
                self.settings.omp_loading = false;
                self.settings.omp_enums = enums;
                match (all, global) {
                    (Ok(all), Ok(global)) => {
                        crate::backend::apply_omp_display_usage(&all, &mut self.defaults);
                        self.settings.omp_all = all
                            .as_object()
                            .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                            .unwrap_or_default();
                        self.settings.omp_global = global
                            .as_object()
                            .map(|o| o.iter().map(|(k, v)| (k.clone(), v.clone())).collect())
                            .unwrap_or_default();
                        self.settings.omp_loaded = true;
                        self.settings.omp_error = None;
                        self.settings.omp_drafts.clear();
                        self.settings.rebuild_rows();
                        if self.settings.omp_open.is_empty() {
                            // Open the most useful groups first, plus any group with explicit overrides.
                            let mut init = HashSet::new();
                            for g in ["tools", "ui", "modelRoles"] {
                                init.insert(g.to_string());
                            }
                            for k in self.settings.omp_global.keys() {
                                if let Some(g) = key_group(k) {
                                    if self.settings.omp_all.contains_key(k) {
                                        init.insert(g);
                                    }
                                }
                            }
                            self.settings.omp_open = init;
                        }
                    }
                    (Err(e), _) | (_, Err(e)) => self.settings.omp_error = Some(e),
                }
            }
            BgEvent::OmpSet { key, reset, result } => {
                self.settings.omp_saving.remove(&key);
                match result {
                    Ok(_) => {
                        self.toast(
                            if reset {
                                tr(self.lang, "Setting reset", "设置已重置", "設定已重設")
                            } else {
                                tr(self.lang, "Setting saved", "设置已保存", "設定已儲存")
                            },
                            ToastKind::Success,
                        );
                        self.settings.omp_loaded = false;
                        self.spawn_omp_config(ctx);
                    }
                    Err(e) => self.toast(format!("{key}: {e}"), ToastKind::Error),
                }
            }
            BgEvent::FileRead(res) => {
                self.settings.file_loading = false;
                match res {
                    Ok(doc) => {
                        self.settings.file_content = doc.content.clone();
                        self.settings.file_original = doc.content.clone();
                        self.settings.file_doc = Some(doc);
                        self.settings.file_error = None;
                        self.settings.file_rev = self.settings.file_rev.wrapping_add(1);
                    }
                    Err(e) => self.settings.file_error = Some(e),
                }
            }
            BgEvent::FileWritten { name, result } => {
                self.settings.file_saving = false;
                match result {
                    Ok(_) => {
                        self.settings.file_original = self.settings.file_content.clone();
                        if let Some(doc) = &mut self.settings.file_doc {
                            doc.content = self.settings.file_content.clone();
                            doc.exists = true;
                        }
                        self.toast(
                            format!("{} · {name}", tr(self.lang, "File saved", "文件已保存", "檔案已儲存")),
                            ToastKind::Success,
                        );
                        // Raw config edits can change display.usage; refresh the values mirrored from omp.
                        self.settings.omp_loaded = false;
                        self.spawn_omp_config(ctx);
                    }
                    Err(e) => self.toast(format!("{name}: {e}"), ToastKind::Error),
                }
            }
            BgEvent::OmpPath { omp, agent_dir, version } => {
                self.omp = omp.clone();
                self.recording.set_omp(omp);
                self.agent_dir = agent_dir;
                self.omp_version = version;
                self.settings.omp_loaded = false;
                self.models.catalog = None;
                // A Files-tab read may have raced ahead of `omp config path` on cold start;
                // drop that doc and re-read against the now-known agent directory.
                if self.settings.file_doc.is_some() || self.settings.file_loading {
                    self.settings.file_doc = None;
                    self.settings.file_content.clear();
                    self.settings.file_original.clear();
                    self.settings.file_loading = false;
                    if self.view == View::Settings && self.settings.tab == crate::settings::SettingsTab::Files {
                        let name = self.settings.file_name.clone();
                        self.spawn_file_read(ctx, name);
                    }
                }
                self.spawn_sessions(ctx);
            }
            BgEvent::UpdateCheck(result) => {
                self.update.checking = false;
                self.update.checked = true;
                match result {
                    Ok(Some(release)) => {
                        let newer = crate::update::is_newer(&release.version, &self.update.current);
                        let version = release.version.clone();
                        self.update.latest = Some(release);
                        self.update.error = None;
                        if newer {
                            self.update.dismissed = false;
                            if self.cfg.auto_update && self.update.staged.is_none() && !self.update.downloading {
                                self.toast(
                                    format!("{} v{version}", tr(self.lang, "Downloading Nyx update", "正在下载 Nyx 更新", "正在下載 Nyx 更新")),
                                    ToastKind::Info,
                                );
                                self.spawn_update_download(ctx);
                            } else if !self.cfg.auto_update {
                                self.toast(
                                    format!("{} v{version}", tr(self.lang, "Update available", "有可用更新", "有可用更新")),
                                    ToastKind::Info,
                                );
                            }
                        }
                    }
                    Ok(None) => {
                        self.update.latest = None;
                        self.update.error = None;
                    }
                    Err(e) => {
                        self.update.error = Some(e.clone());
                    }
                }
            }
            BgEvent::UpdateDownloaded(result) => {
                self.update.downloading = false;
                match result {
                    Ok(path) => {
                        self.update.staged = Some(path);
                        self.update.install_error = None;
                        self.update.dismissed = false;
                        self.toast(
                            if self.cfg.auto_update {
                                tr(self.lang, "Update ready — it installs when Nyx exits", "更新已就绪，退出 Nyx 时安装", "更新已就緒，結束 Nyx 時安裝")
                            } else {
                                tr(self.lang, "Update downloaded — restart to install", "更新已下载，重启即可安装", "更新已下載，重新啟動即可安裝")
                            },
                            ToastKind::Success,
                        );
                    }
                    Err(e) => {
                        self.update.install_error = Some(e.clone());
                        self.update.error = Some(e.clone());
                        self.toast(e, ToastKind::Error);
                    }
                }
            }
            BgEvent::CliValue { tag, result } => self.handle_cli_value(ctx, &tag, result),
            BgEvent::CliText { tag, result } => self.handle_cli_text(ctx, &tag, result),
        }
    }

    fn process_inactive_workers(&mut self, _ctx: &egui::Context) {
        let ids: Vec<u64> = self
            .workers
            .iter()
            .filter(|w| w.id != self.active_worker)
            .map(|w| w.id)
            .collect();
        for id in ids {
            let Some(idx) = self.worker_index(id) else { continue };
            let Some(session) = self.workers[idx].runtime.session.clone() else { continue };
            if self.workers[idx].runtime.last_poll.elapsed() < Duration::from_millis(80) {
                continue;
            }
            self.workers[idx].runtime.last_poll = Instant::now();
            let since = self.workers[idx].runtime.since;
            let poll = session.poll(since);
            if let Some(next) = poll.get("next").and_then(Value::as_u64) {
                self.workers[idx].runtime.since = next;
            }
            if poll.get("reset").and_then(Value::as_bool).unwrap_or(false) {
                // Keep the worker alive; when it is activated again the active loop bootstraps
                // state/history fresh instead of replaying a truncated ring.
                let rt = &mut self.workers[idx].runtime;
                rt.chat.reset();
                rt.history_raw.clear();
                rt.pending.clear();
                rt.bootstrap_started = false;
                rt.session_ready = false;
                continue;
            }
            let frames: Vec<Value> = poll
                .get("frames")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            let mut send_after: Vec<(String, Value, RpcKind)> = Vec::new();
            {
                let rt = &mut self.workers[idx].runtime;
                for frame in frames {
                    let kind = frame.get("type").and_then(Value::as_str).unwrap_or("");
                    if kind != "response" {
                        rt.chat.handle_frame(&frame);
                        continue;
                    }
                    let rid = frame.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let Some(pending) = rt.pending.remove(&rid) else { continue };
                    let success = frame.get("success").and_then(Value::as_bool).unwrap_or(true);
                    if !success {
                        continue;
                    }
                    let data = frame.get("data").cloned().unwrap_or(Value::Null);
                    match pending.kind {
                        RpcKind::State => {
                            rt.chat.apply_state(&data);
                            if let Some(sf) = data.get("sessionFile").and_then(Value::as_str) {
                                rt.chat.session_file = Some(sf.to_string());
                                if !rt.chat.messages.is_empty() {
                                    rt.active_resume = Some(sf.to_string());
                                }
                            }
                            rt.chat.maybe_initialized();
                        }
                        RpcKind::SessionStats => {
                            rt.chat.apply_session_stats(&data);
                        }
                        RpcKind::Commands => {
                            rt.chat.commands = data
                                .get("commands")
                                .and_then(Value::as_array)
                                .cloned()
                                .unwrap_or_default();
                            rt.chat.commands_loaded = true;
                            rt.chat.maybe_initialized();
                        }
                        RpcKind::MessagesPage => {
                            if let Some(arr) = data.get("messages").and_then(Value::as_array) {
                                rt.history_raw.extend(arr.iter().cloned());
                            }
                            let cursor = data.get("nextCursor").and_then(Value::as_str).unwrap_or("").to_string();
                            if !cursor.is_empty() {
                                rt.cmd_seq += 1;
                                let cid = format!("w{}-{}", id, rt.cmd_seq);
                                rt.pending.insert(cid.clone(), PendingRpc {
                                    kind: RpcKind::MessagesPage,
                                    deadline: None,
                                });
                                send_after.push((cid, json!({"type": "get_messages_page", "limit": 200, "cursor": cursor}), RpcKind::Generic));
                            } else {
                                rt.chat.messages = build_history(&rt.history_raw);
                                rt.history_raw.clear();
                                rt.chat.history_loaded = true;
                                rt.chat.maybe_initialized();
                            }
                        }
                        RpcKind::NewSession => {
                            rt.chat.reset();
                            rt.history_raw.clear();
                            rt.pending.clear();
                            rt.active_resume = None;
                            rt.bootstrap_started = false;
                            rt.session_ready = false;
                            rt.since = session.latest_seq();
                        }
                        RpcKind::SwitchSession => {
                            rt.chat.reset();
                            rt.history_raw.clear();
                            rt.pending.clear();
                            rt.bootstrap_started = false;
                            rt.session_ready = false;
                            rt.since = session.latest_seq();
                        }
                        _ => {}
                    }
                }
            }
            for (cid, cmd, _) in send_after {
                let mut cmd = cmd;
                if let Some(obj) = cmd.as_object_mut() {
                    obj.insert("id".into(), json!(cid));
                }
                let _ = session.send(&cmd);
            }
            if poll.get("closed").and_then(Value::as_bool).unwrap_or(false) {
                let rt = &mut self.workers[idx].runtime;
                rt.chat.closed = true;
                rt.chat.streaming = false;
                rt.chat.ready = false;
            }
        }
    }

    fn process_bg(&mut self, ctx: &egui::Context) {
        while let Ok(ev) = self.bg_rx.try_recv() {
            self.handle_bg_event(ctx, ev);
        }
        self.process_inactive_workers(ctx);
        let Some(session) = self.session.clone() else { return };
        if self.last_poll.elapsed() < Duration::from_millis(28) {
            return;
        }
        self.last_poll = Instant::now();
        let poll = session.poll(self.since);
        if let Some(next) = poll.get("next").and_then(Value::as_u64) {
            self.since = next;
        }
        let closed = poll.get("closed").and_then(Value::as_bool).unwrap_or(false);
        let ready = poll.get("ready").and_then(Value::as_bool).unwrap_or(false);
        let reset = poll.get("reset").and_then(Value::as_bool).unwrap_or(false);
        let mut frames: Vec<Value> = poll
            .get("frames")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        if reset {
            // The worker kept running while this view was inactive and its event ring wrapped.
            // Drop truncated frames and re-read the authoritative state/history from omp.
            self.chat.reset();
            self.history_raw.clear();
            self.pending.clear();
            self.bootstrap_started = false;
            self.session_ready = false;
            frames.clear();
        }
        if ready && !self.bootstrap_started {
            self.bootstrap_started = true;
            self.bootstrap_session(ctx);
        }
        for frame in frames {
            let kind = frame.get("type").and_then(Value::as_str).unwrap_or("");
            if kind == "response" {
                self.handle_response(ctx, &frame);
                continue;
            }
            if kind == "ready" && !self.bootstrap_started {
                self.bootstrap_started = true;
                self.chat.handle_frame(&frame);
                self.bootstrap_session(ctx);
                continue;
            }
            if self.handle_app_frame(ctx, &frame) {
                continue;
            }
            self.chat.handle_frame(&frame);
        }
        self.drain_chat_effects(ctx);
        if closed {
            self.on_closed();
        }
    }

    fn bootstrap_session(&mut self, ctx: &egui::Context) {
        self.chat.state_loaded = false;
        self.chat.commands_loaded = false;
        self.chat.history_loaded = false;
        self.chat.initialized = false;
        // `get_state` does not report these user-level omp settings. Seed them from omp's
        // config so dictation, extended context and retry/cache-warming toggles reflect what
        // the terminal UI shows.
        self.chat.dictation_available = self.defaults.stt_enabled;
        self.chat.computer_active = self.defaults.computer_enabled;
        self.chat.extended_context = self.defaults.extended_context;
        self.chat.auto_retry = self.defaults.auto_retry;
        self.chat.cache_warming = self.defaults.cache_warming.clone();
        self.chat.plan_mode = self.defaults.plan_on_startup;
        self.extension_widgets.clear();
        self.history_raw.clear();
        self.send_rpc(ctx, json!({"type": "negotiate_protocol", "protocolVersion": 2}), RpcKind::Generic, 8000);
        // Extension `ui.askDialog` requests are opt-in on the omp side; Nyx renders them natively.
        self.send_rpc(ctx, json!({"type": "set_ask_dialog", "enabled": true}), RpcKind::Generic, 8000);
        self.send_rpc(ctx, json!({"type": "get_state"}), RpcKind::State, 30000);
        self.request_session_stats(ctx);
        self.send_rpc(ctx, json!({"type": "get_available_commands"}), RpcKind::Commands, 20000);
        self.send_rpc(
            ctx,
            json!({"type": "get_messages_page", "limit": 200}),
            RpcKind::MessagesPage,
            30000,
        );
        // Ask omp to forward subagent updates and register Nyx as a host for tools + URIs.
        self.send_rpc(
            ctx,
            json!({"type": "set_subagent_subscription", "level": "progress"}),
            RpcKind::Subagents,
            15000,
        );
        self.register_host(ctx);
    }

    fn drain_chat_effects(&mut self, ctx: &egui::Context) {
        let notices: Vec<protocol::Notice> = self.chat.notices.drain(..).collect();
        for n in notices {
            let kind = match n.level.as_str() {
                "error" => ToastKind::Error,
                "warning" => ToastKind::Warning,
                _ => ToastKind::Info,
            };
            self.toast(n.text, kind);
        }
        if let Some(text) = self.chat.editor_text.take() {
            self.composer = text;
            self.focus_composer = true;
            self.slash_dismissed = false;
        }
        let requests: Vec<Value> = self.chat.ui_requests.drain(..).collect();
        for req in requests {
            self.handle_ui_request(ctx, req);
        }
        if self.chat.refresh_state {
            self.chat.refresh_state = false;
            self.request_state(ctx);
            self.request_session_stats(ctx);
        }
    }

    fn on_closed(&mut self) {
        if !self.session_ready && self.chat.closed {
            // already handled
        }
        self.session_ready = false;
        self.chat.ready = false;
        self.chat.closed = true;
        self.chat.streaming = false;
        for p in self.pending.drain() {
            match p.1.kind {
                RpcKind::ModelPicker { token } if token == self.picker.token => self.picker.loading = false,
                RpcKind::Login { .. } => self.models.login_pending = None,
                RpcKind::LoginProviders => self.models.login_loading = false,
                RpcKind::Prediction { .. } => self.prediction.in_flight = false,
                _ => {}
            }
        }
        self.last_error = Some(tr(self.lang, "Connection to omp was lost.", "与 omp 的连接已断开。", "與 omp 的連線已中斷。").to_string());
    }

    pub fn send_rpc(&mut self, _ctx: &egui::Context, mut cmd: Value, kind: RpcKind, timeout_ms: u64) -> bool {
        let Some(session) = self.session.clone() else {
            self.toast(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
            return false;
        };
        if self.chat.closed {
            self.toast(tr(self.lang, "The omp worker is closed", "omp 工作进程已关闭", "omp 工作程序已關閉"), ToastKind::Warning);
            return false;
        }
        self.cmd_seq += 1;
        let id = format!("c{}", self.cmd_seq);
        if let Some(obj) = cmd.as_object_mut() {
            obj.insert("id".into(), json!(id));
        }
        match session.send(&cmd) {
            Ok(_) => {
                let deadline = if timeout_ms == 0 {
                    None
                } else {
                    Some(Instant::now() + Duration::from_millis(timeout_ms))
                };
                self.pending.insert(id, PendingRpc { kind, deadline });
                true
            }
            Err(e) => {
                self.toast(format!("{}: {e}", tr(self.lang, "omp command failed", "omp 命令失败", "omp 命令失敗")), ToastKind::Error);
                false
            }
        }
    }

    /// Last-resort transcript recovery for resumed sessions whose RPC history came back empty.
    /// This keeps old sessions readable even when the worker starts on a fresh empty file.
    fn recover_empty_history_from_disk(&mut self) {
        if !self.chat.messages.is_empty() {
            return;
        }
        let source = self.active_resume.clone().or_else(|| self.chat.session_file.clone());
        let Some(path) = source else { return };
        let raw = backend::read_session_history(Path::new(&path));
        if raw.is_empty() {
            return;
        }
        self.chat.messages = build_history(&raw);
        self.chat.session_file = Some(path);
    }

    pub fn request_session_stats(&mut self, ctx: &egui::Context) {
        if self.session.is_none() || self.chat.closed || self.starting {
            return;
        }
        if self.pending.values().any(|p| matches!(p.kind, RpcKind::SessionStats)) {
            return;
        }
        self.send_rpc(ctx, json!({"type": "get_session_stats"}), RpcKind::SessionStats, 15000);
    }

    pub fn request_state(&mut self, ctx: &egui::Context) {
        if self.session.is_none() || self.chat.closed {
            return;
        }
        let has = self.pending.values().any(|p| matches!(p.kind, RpcKind::State));
        if !has {
            self.send_rpc(ctx, json!({"type": "get_state"}), RpcKind::State, 30000);
        }
    }

    fn handle_response(&mut self, ctx: &egui::Context, frame: &Value) {
        let id = frame.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let Some(pending) = self.pending.remove(&id) else { return };
        let success = frame.get("success").and_then(Value::as_bool).unwrap_or(true);
        let data = frame.get("data").cloned().unwrap_or(Value::Null);
        let err = frame
            .get("error")
            .and_then(Value::as_str)
            .unwrap_or("Command failed")
            .to_string();
        if !success {
            match &pending.kind {
                RpcKind::ModelPicker { token } if *token == self.picker.token => {
                    self.picker.loading = false;
                    self.picker.error = Some(err.clone());
                }
                RpcKind::LoginProviders => {
                    self.models.login_loading = false;
                    self.models.login_error = Some(err.clone());
                }
                RpcKind::Login { .. } => {
                    self.models.login_pending = None;
                    self.models.login_error = Some(err.clone());
                    if !err.to_ascii_lowercase().contains("cancel") {
                        self.toast(format!("{}: {err}", tr(self.lang, "Sign-in failed", "登录失败", "登入失敗")), ToastKind::Error);
                    }
                }
                RpcKind::Prompt { optimistic_id } => {
                    if let Some(oid) = optimistic_id {
                        if let Some(m) = self.chat.messages.iter_mut().find(|m| &m.id == oid) {
                            m.pending = false;
                            m.error = Some(err.clone());
                        }
                    }
                    self.toast(format!("{}: {err}", tr(self.lang, "omp command failed", "omp 命令失败", "omp 命令失敗")), ToastKind::Error);
                }
                RpcKind::SetFast { .. } => {
                    self.chat.fast_enabled = false;
                    self.chat.fast_active = false;
                    self.toast(format!("{}: {err}", tr(self.lang, "omp command failed", "omp 命令失败", "omp 命令失敗")), ToastKind::Error);
                    self.request_state(ctx);
                }
                RpcKind::LiveStart | RpcKind::LiveStop => {
                    self.live.starting = false;
                    self.live.error = Some(err.clone());
                    self.toast(format!("Live voice: {err}"), ToastKind::Error);
                }
                RpcKind::DictationStart | RpcKind::DictationStop => {
                    self.dictation.starting = false;
                    self.dictation.active = false;
                    self.dictation.capture_id = None;
                    self.toast(format!("Dictation: {err}"), ToastKind::Error);
                }
                RpcKind::SubagentCancel { .. } | RpcKind::SubagentSteer => {
                    self.toast(format!("Subagent: {err}"), ToastKind::Error);
                }
                RpcKind::Tree => {
                    self.tree.loading = false;
                    self.tree.error = Some(err.clone());
                }
                RpcKind::BranchMessages => {
                    self.tree.branch_loading = false;
                    self.tree.branch_error = Some(err.clone());
                }
                RpcKind::Fork | RpcKind::Branch | RpcKind::NavigateTree => {
                    self.tree.busy = false;
                    self.toast(format!("Session tree: {err}"), ToastKind::Error);
                }
                RpcKind::Subagents => {
                    self.agents.loading = false;
                    self.agents.error = Some(err.clone());
                }
                RpcKind::SubagentMessages { id: _ } => {
                    self.agents.transcript_loading = false;
                    self.agents.transcript_error = Some(err.clone());
                }
                RpcKind::SessionStats => {}
                RpcKind::NewSession | RpcKind::SwitchSession => {
                    self.toast(format!("{}: {err}", tr(self.lang, "Session action failed", "会话操作失败", "工作階段操作失敗")), ToastKind::Error);
                }
                RpcKind::Bash { .. } => {
                    self.chat.bash_running = false;
                    self.toast(format!("{}: {err}", tr(self.lang, "Shell command failed", "Shell 命令失败", "Shell 命令失敗")), ToastKind::Error);
                }
                RpcKind::ClearContext | RpcKind::CopyLastReply | RpcKind::AbortAndDeliver | RpcKind::AbortAndRestore | RpcKind::ExtendedContext { .. } => {
                    self.toast(format!("{}: {err}", tr(self.lang, "omp command failed", "omp 命令失败", "omp 命令失敗")), ToastKind::Error);
                }
                RpcKind::Prediction { .. } => {
                    // Ghost-text prediction is best-effort; never toast on failure.
                }
                RpcKind::BtwHistory => {
                    self.toast(format!("{}: {err}", tr(self.lang, "Side questions failed", "侧边提问失败", "側邊提問失敗")), ToastKind::Error);
                }
                _ => {
                    self.toast(format!("{}: {err}", tr(self.lang, "omp command failed", "omp 命令失败", "omp 命令失敗")), ToastKind::Error);
                }
            }
            return;
        }
        match pending.kind {
            RpcKind::SessionStats => {
                self.chat.apply_session_stats(&data);
            }
            RpcKind::State => {
                self.chat.apply_state(&data);
                let actual = data.get("sessionFile").and_then(Value::as_str).map(str::to_string);
                let message_count = data.get("messageCount").and_then(Value::as_u64).unwrap_or(0);
                if let (Some(requested), Some(actual)) = (self.active_resume.clone(), actual.as_deref()) {
                    // omp can silently come back on a fresh empty session when a resume path
                    // cannot be adopted (notably old or foreign workspace sessions). Ask the
                    // worker explicitly to switch before rendering a blank welcome screen.
                    if message_count == 0
                        && !same_workspace(Path::new(&requested), Path::new(actual))
                        && Path::new(&requested).is_file()
                        && self.resume_retries.insert(requested.clone())
                    {
                        self.send_rpc(
                            ctx,
                            json!({"type": "switch_session", "sessionPath": requested}),
                            RpcKind::SwitchSession,
                            30000,
                        );
                    }
                }
                if let Some(sf) = actual {
                    self.chat.session_file = Some(sf.clone());
                    if self.chat.messages.is_empty() {
                        // Keep the launch path as-is for empty sessions; it will be replaced as history loads.
                    } else {
                        self.active_resume = Some(sf);
                    }
                }
                self.chat.maybe_initialized();
            }
            RpcKind::Commands => {
                let arr = data.get("commands").and_then(Value::as_array).cloned().unwrap_or_default();
                self.chat.commands = arr;
                self.chat.commands_loaded = true;
                self.chat.maybe_initialized();
            }
            RpcKind::MessagesPage => {
                if let Some(arr) = data.get("messages").and_then(Value::as_array) {
                    self.history_raw.extend(arr.iter().cloned());
                }
                let cursor = data.get("nextCursor").and_then(Value::as_str).unwrap_or("").to_string();
                if !cursor.is_empty() {
                    self.send_rpc(
                        ctx,
                        json!({"type": "get_messages_page", "limit": 200, "cursor": cursor}),
                        RpcKind::MessagesPage,
                        30000,
                    );
                } else {
                    self.chat.messages = build_history(&self.history_raw);
                    self.history_raw.clear();
                    self.recover_empty_history_from_disk();
                    self.chat.history_loaded = true;
                    self.chat.maybe_initialized();
                    if let Some(last) = self.chat.messages.last() {
                        if last.role == Role::Assistant && last.streaming {
                            // A live resumed stream will continue through new frames.
                        }
                    }
                }
            }
            RpcKind::ModelPicker { token } => {
                if token == self.picker.token {
                    self.picker.loading = false;
                    self.picker.error = None;
                    self.picker.rows = data.get("rows").and_then(Value::as_array).cloned().unwrap_or_default();
                    self.picker.recent = data.get("recent").and_then(Value::as_u64).unwrap_or(0) as usize;
                    self.picker.total = data.get("total").and_then(Value::as_u64).unwrap_or(self.picker.rows.len() as u64) as usize;
                }
            }
            RpcKind::SetModel { provider, id, name } => {
                if let Some(m) = data.get("model").and_then(parse_model) {
                    self.chat.model = Some(m);
                } else {
                    self.chat.model = Some(ModelRef { provider, id, name, context_window: None });
                }
                self.popover = None;
                self.toast(tr(self.lang, "Model changed", "模型已切换", "模型已切換"), ToastKind::Success);
                self.chat.refresh_state = true;
                self.request_state(ctx);
            }
            RpcKind::SetThinking { level } => {
                self.chat.configured_thinking = level.clone();
                if level != "auto" && level != "inherit" {
                    self.chat.thinking_level = level;
                }
                self.popover = None;
                self.toast(tr(self.lang, "Thinking level updated", "推理强度已更新", "推理強度已更新"), ToastKind::Success);
                self.request_state(ctx);
            }
            RpcKind::SetFast { enabled } => {
                self.chat.fast_enabled = enabled;
                self.chat.fast_active = enabled;
                self.toast(
                    if enabled {
                        tr(self.lang, "Fast mode on", "快速模式已开启", "快速模式已開啟")
                    } else {
                        tr(self.lang, "Fast mode off", "快速模式已关闭", "快速模式已關閉")
                    },
                    ToastKind::Success,
                );
                self.request_state(ctx);
            }
            RpcKind::Goal => {
                self.request_state(ctx);
            }
            RpcKind::SetSessionName { name } => {
                self.chat.session_name = Some(name);
                self.toast(tr(self.lang, "Session renamed", "会话已重命名", "工作階段已重新命名"), ToastKind::Success);
                self.spawn_sessions(ctx);
            }
            RpcKind::Prompt { optimistic_id } => {
                if let Some(oid) = optimistic_id {
                    // The authoritative message_start frame adopts this bubble. If a turn failed
                    // without one, clear the pending shimmer after the response arrives.
                    if let Some(m) = self.chat.messages.iter_mut().find(|m| m.id == oid) {
                        if !m.pending {
                            let _ = m;
                        }
                    }
                }
            }
            RpcKind::LoginProviders => {
                let providers = data.get("providers").and_then(Value::as_array).cloned().unwrap_or_default();
                self.models.login_providers = providers.clone();
                self.models.login_loading = false;
                self.models.login_loaded = true;
                self.models.login_error = None;
                self.models.accounts.clear();
                for p in &providers {
                    let authed = p.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
                    if authed {
                        let provider_id = p.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                        let name = p.get("name").and_then(Value::as_str).unwrap_or(&provider_id).to_string();
                        self.send_rpc(
                            ctx,
                            json!({"type": "get_logout_accounts", "providerId": provider_id}),
                            RpcKind::LogoutAccounts { provider: provider_id, name },
                            15000,
                        );
                    }
                }
            }
            RpcKind::LogoutAccounts { provider, name } => {
                if let Some(arr) = data.get("accounts").and_then(Value::as_array) {
                    for mut acc in arr.iter().cloned() {
                        if let Some(obj) = acc.as_object_mut() {
                            obj.entry("provider").or_insert(json!(provider));
                            obj.entry("providerName").or_insert(json!(name));
                        }
                        self.models.accounts.push(acc);
                    }
                }
            }
            RpcKind::Login { provider_name } => {
                self.models.login_pending = None;
                self.toast(
                    format!("{} · {provider_name}", tr(self.lang, "Signed in", "已完成登录", "已完成登入")),
                    ToastKind::Success,
                );
                self.load_login_providers(ctx);
            }
            RpcKind::Logout => {
                self.toast(tr(self.lang, "Signed out", "已退出登录", "已登出"), ToastKind::Success);
                self.load_login_providers(ctx);
            }
            RpcKind::Tree => self.on_tree_response(ctx, &data),
            RpcKind::BranchMessages => self.on_branch_messages(&data),
            RpcKind::Fork => self.on_fork_branch_result(ctx, &data, false),
            RpcKind::Branch => self.on_fork_branch_result(ctx, &data, true),
            RpcKind::NavigateTree => self.on_navigate_tree(ctx, &data),
            RpcKind::ExportHtml => self.on_export_html(ctx, &data),
            RpcKind::Handoff => self.on_handoff(ctx, &data),
            RpcKind::Subagents => self.on_subagents(&data),
            RpcKind::SubagentMessages { id } => self.on_subagent_messages(&id, &data),
            RpcKind::SubagentCancel { id } => self.on_subagent_cancel(&id),
            RpcKind::SubagentSteer => {
                self.toast(tr(self.lang, "Message sent to subagent", "已向子智能体发送消息", "已向子智慧體傳送訊息"), ToastKind::Success);
            }
            RpcKind::LiveStart => self.on_live_start(&data),
            RpcKind::LiveStop => self.on_live_stop(),
            RpcKind::LiveMute => self.on_live_mute(&data),
            RpcKind::DictationStart => self.on_dictation_start(),
            RpcKind::DictationStop => self.on_dictation_stop(&data),
            RpcKind::SetSlow => {
                if let Some(on) = data.get("enabled").and_then(Value::as_bool) {
                    self.chat.slow_mode_enabled = on;
                }
                self.chat.refresh_state = true;
            }
            RpcKind::SetAutoCompaction => {
                self.chat.auto_compaction = !self.chat.auto_compaction;
                self.chat.refresh_state = true;
            }
            RpcKind::SetAutoRetry => {
                self.chat.auto_retry = !self.chat.auto_retry;
                self.chat.refresh_state = true;
            }
            RpcKind::SetCacheWarming => {
                if let Some(m) = data.get("mode").and_then(Value::as_str) {
                    self.chat.cache_warming = m.to_string();
                }
            }
            RpcKind::SetSteeringMode => {
                self.chat.steering_mode = if self.chat.steering_mode == "all" { "one-at-a-time".into() } else { "all".into() };
                self.chat.refresh_state = true;
            }
            RpcKind::SetFollowUpMode => {
                self.chat.follow_up_mode = if self.chat.follow_up_mode == "all" { "one-at-a-time".into() } else { "all".into() };
                self.chat.refresh_state = true;
            }
            RpcKind::SetInterruptMode => {
                self.chat.interrupt_mode = if self.chat.interrupt_mode == "immediate" { "wait".into() } else { "immediate".into() };
                self.chat.refresh_state = true;
            }
            RpcKind::NewSession => {
                self.reload_active_session_view(None);
                self.toast(tr(self.lang, "New session started", "已开始新会话", "已開始新工作階段"), ToastKind::Success);
                self.view = View::Chat;
                self.spawn_sessions(ctx);
            }
            RpcKind::SwitchSession => {
                let path = self.active_resume.clone();
                self.reload_active_session_view(path);
                self.toast(tr(self.lang, "Session opened", "会话已打开", "工作階段已開啟"), ToastKind::Success);
                self.view = View::Chat;
            }
            RpcKind::Bash { command } => {
                self.chat.bash_running = false;
                let output = data.get("output").and_then(Value::as_str).unwrap_or("").to_string();
                let exit = data.get("exitCode").and_then(Value::as_i64).unwrap_or(0);
                let cancelled = data.get("cancelled").and_then(Value::as_bool).unwrap_or(false);
                let mut text = format!("$ {command}");
                if !output.trim().is_empty() {
                    text.push('\n');
                    text.push_str(output.trim_end());
                }
                if cancelled {
                    text.push_str("\n[cancelled]");
                } else if exit != 0 {
                    text.push_str(&format!("\n[exit {exit}]"));
                }
                self.chat.messages.push(Message::system(text, "command", now_ms()));
            }
            RpcKind::ClearContext => {
                self.chat.messages.clear();
                self.history_raw.clear();
                self.chat.btw_done.clear();
                self.toast(
                    tr(self.lang, "Context cleared for the next turn", "已清空后续回合的上下文", "已清空後續回合的上下文"),
                    ToastKind::Success,
                );
                self.request_state(ctx);
            }
            RpcKind::CopyLastReply => {
                let text = data.get("text").and_then(Value::as_str).unwrap_or("");
                if text.is_empty() {
                    self.toast(tr(self.lang, "No assistant reply to copy yet", "还没有可复制的助手回复", "還沒有可複製的助手回覆"), ToastKind::Warning);
                } else {
                    ctx.copy_text(text.to_string());
                    self.toast(tr(self.lang, "Copied last reply", "已复制最新回复", "已複製最新回覆"), ToastKind::Success);
                }
            }
            RpcKind::AbortAndDeliver => {
                self.toast(tr(self.lang, "Stopped; queued messages were sent", "已停止并发送排队消息", "已停止並傳送排隊訊息"), ToastKind::Info);
                self.request_state(ctx);
            }
            RpcKind::AbortAndRestore => {
                self.toast(tr(self.lang, "Stopped; queued messages restored to the composer", "已停止，排队消息已恢复到输入框", "已停止，排隊訊息已恢復到輸入框"), ToastKind::Info);
                self.request_state(ctx);
            }
            RpcKind::ExtendedContext { want } => {
                self.chat.extended_context = want;
                self.toast(
                    if want {
                        tr(self.lang, "Extended context on", "已开启扩展上下文", "已開啟擴展上下文")
                    } else {
                        tr(self.lang, "Extended context off", "已关闭扩展上下文", "已關閉擴展上下文")
                    },
                    ToastKind::Success,
                );
                self.request_state(ctx);
            }
            RpcKind::Prediction { token } => {
                self.prediction.in_flight = false;
                if token == self.prediction.token {
                    let suffix = data.get("suffix").and_then(Value::as_str).unwrap_or("");
                    let at_end = self.composer_cursor >= self.composer.chars().count();
                    if !suffix.is_empty() && self.composer == self.prediction.for_text && at_end {
                        self.prediction.suffix = suffix.to_string();
                    } else {
                        self.prediction.suffix.clear();
                    }
                }
            }
            RpcKind::BtwHistory => {
                let records = data.get("records").and_then(Value::as_array).cloned().unwrap_or_default();
                if records.is_empty() {
                    self.toast(tr(self.lang, "No side questions yet", "还没有侧边提问", "還沒有側邊提問"), ToastKind::Info);
                } else {
                    for record in records.iter().rev().take(10) {
                        let latest = record
                            .get("followUps")
                            .and_then(Value::as_array)
                            .and_then(|a| a.last())
                            .cloned()
                            .unwrap_or_else(|| record.clone());
                        let question = latest
                            .get("question")
                            .or_else(|| record.get("question"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let answer = latest
                            .get("answer")
                            .or_else(|| record.get("answer"))
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        let status = record.get("status").and_then(Value::as_str).unwrap_or("");
                        let text = if !answer.is_empty() {
                            format!("Side question · {question}\n\n{answer}")
                        } else if !question.is_empty() {
                            format!("Side question · {question} ({status})")
                        } else {
                            continue;
                        };
                        self.chat.system(&text, "command");
                    }
                }
            }
            RpcKind::Generic => {}
        }
    }

    pub fn load_login_providers(&mut self, ctx: &egui::Context) {
        if self.models.login_loading || self.session.is_none() || self.chat.closed {
            return;
        }
        self.models.login_loading = true;
        self.models.login_error = None;
        self.models.login_providers.clear();
        self.models.accounts.clear();
        self.send_rpc(ctx, json!({"type": "get_login_providers"}), RpcKind::LoginProviders, 20000);
    }

    fn check_timeouts(&mut self, ctx: &egui::Context) {
        let now = Instant::now();
        let expired: Vec<String> = self
            .pending
            .iter()
            .filter(|(_, p)| p.deadline.map(|d| d <= now).unwrap_or(false))
            .map(|(k, _)| k.clone())
            .collect();
        for id in expired {
            if let Some(p) = self.pending.remove(&id) {
                let silent = matches!(p.kind, RpcKind::Prediction { .. });
                match p.kind {
                    RpcKind::ModelPicker { token } if token == self.picker.token => {
                        self.picker.loading = false;
                        self.picker.error = Some(tr(self.lang, "omp did not reply in time", "omp 未在规定时间内回复", "omp 未在時間內回覆").into());
                    }
                    RpcKind::Login { .. } => self.models.login_pending = None,
                    RpcKind::LoginProviders => self.models.login_loading = false,
                    RpcKind::Bash { .. } => self.chat.bash_running = false,
                    RpcKind::Prediction { .. } => self.prediction.in_flight = false,
                    _ => {}
                }
                if !silent {
                    self.toast(tr(self.lang, "omp did not reply in time", "omp 未在规定时间内回复", "omp 未在時間內回覆"), ToastKind::Warning);
                }
            }
        }
        // UI request timeout.
        if let Some(deadline) = self.ui_deadline {
            if now >= deadline {
                if let Some(Modal::Ui(ui_modal)) = self.modal.take() {
                    self.send_ui_response(&ui_modal.id, json!({"cancelled": true, "timedOut": true}));
                    self.ui_active_id = None;
                    self.ui_deadline = None;
                }
            }
        }
        let _ = ctx;
    }

    pub fn send_ui_response(&mut self, id: &str, payload: Value) {
        let mut frame = json!({"type": "extension_ui_response", "id": id});
        if let (Some(dst), Some(src)) = (frame.as_object_mut(), payload.as_object()) {
            for (k, v) in src {
                dst.insert(k.clone(), v.clone());
            }
        }
        if let Some(session) = self.session.clone() {
            if let Err(e) = session.send(&frame) {
                self.toast(format!("UI response: {e}"), ToastKind::Error);
            }
        }
    }

    fn request_model_picker(&mut self, ctx: &egui::Context, query: String) {
        if self.session.is_none() || self.chat.closed {
            self.picker.loading = false;
            self.picker.error = Some(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段").into());
            return;
        }
        self.picker.token += 1;
        let token = self.picker.token;
        self.picker.loading = true;
        self.picker.error = None;
        self.picker.changed_at = None;
        self.send_rpc(
            ctx,
            json!({"type": "get_model_picker", "query": query, "limit": 80}),
            RpcKind::ModelPicker { token },
            20000,
        );
    }

    fn tick_modal(&mut self, ctx: &egui::Context) {
        if self.modal.is_none() {
            if let Some(req) = self.ui_queue.pop_front() {
                self.open_ui_modal(ctx, req);
            }
        }
        if self.modal.is_none() && !self.sessions.loading && self.sessions.items.is_empty() && self.sessions.error.is_none() {
            // Sessions are loaded at startup and after session changes; nothing to do here.
        }
    }

    fn handle_ui_request(&mut self, ctx: &egui::Context, req: Value) {
        let method = req.get("method").and_then(Value::as_str).unwrap_or("").to_string();
        match method.as_str() {
            "notify" => {
                let msg = req
                    .get("message")
                    .or_else(|| req.get("text"))
                    .and_then(Value::as_str)
                    .unwrap_or("");
                let level = req
                    .get("notifyType")
                    .or_else(|| req.get("level"))
                    .and_then(Value::as_str)
                    .unwrap_or("info");
                let kind = match level {
                    "error" => ToastKind::Error,
                    "warning" => ToastKind::Warning,
                    "success" => ToastKind::Success,
                    _ => ToastKind::Info,
                };
                self.toast(msg, kind);
            }
            "setStatus" => {
                self.chat.ui_status = req.get("statusText").and_then(Value::as_str).unwrap_or("").to_string();
            }
            "setWidget" => {
                let key = req.get("widgetKey").and_then(Value::as_str).unwrap_or("").to_string();
                if !key.is_empty() {
                    let lines: Vec<String> = req
                        .get("widgetLines")
                        .and_then(Value::as_array)
                        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
                        .unwrap_or_default();
                    self.extension_widgets.retain(|w| w.key != key);
                    if !lines.is_empty() {
                        let above = req.get("widgetPlacement").and_then(Value::as_str) != Some("belowEditor");
                        self.extension_widgets.push(ExtensionWidget { key, lines, above_editor: above });
                    }
                }
            }
            "setTitle" => {
                if let Some(t) = req.get("title").and_then(Value::as_str) {
                    if !t.trim().is_empty() {
                        self.window_title = format!("{} — Nyx", t.trim());
                        ctx.send_viewport_cmd(egui::ViewportCommand::Title(self.window_title.clone()));
                    }
                }
            }
            "set_editor_text" => {
                if let Some(t) = req.get("text").and_then(Value::as_str) {
                    self.composer = t.to_string();
                    self.focus_composer = true;
                    self.slash_dismissed = false;
                    let _ = ctx;
                }
            }
            "open_url" => {
                let url = req
                    .get("launchUrl")
                    .or_else(|| req.get("url"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                if !url.is_empty() && self.modal.is_none() {
                    self.modal = Some(Modal::Link(LinkModal {
                        title: tr(self.lang, "Open link", "打开链接", "開啟連結").into(),
                        url,
                        body: req.get("instructions").and_then(Value::as_str).unwrap_or("").to_string(),
                    }));
                }
            }
            "cancel" => {
                if let Some(target) = req.get("targetId").and_then(Value::as_str) {
                    self.ui_queue.retain(|q| q.get("id").and_then(Value::as_str) != Some(target));
                    if self.ui_active_id.as_deref() == Some(target) {
                        self.modal = None;
                        self.ui_active_id = None;
                        self.ui_deadline = None;
                    }
                }
            }
            "confirm" | "select" | "input" | "editor" | "ask" | "form" => {
                if self.ui_active_id.as_deref() == Some(req.get("id").and_then(Value::as_str).unwrap_or("")) {
                    return;
                }
                if self.ui_queue.iter().any(|q| q.get("id") == req.get("id")) {
                    return;
                }
                if self.modal.is_none() {
                    self.open_ui_modal(ctx, req);
                } else {
                    self.ui_queue.push_back(req);
                }
            }
            _ => {}
        }
    }

    fn handle_modal_key(&mut self, ctx: &egui::Context) {
        if self.modal.is_none() {
            return;
        }
        let esc = ctx.input(|i| i.key_pressed(Key::Escape));
        if esc {
            self.cancel_modal(ctx);
        }
    }

    pub fn open_confirm(
        &mut self,
        _ctx: &egui::Context,
        title: &str,
        body: &str,
        confirm_label: &str,
        action: ConfirmAction,
        danger: bool,
    ) {
        self.modal = Some(Modal::Confirm(ConfirmModal {
            title: title.to_string(),
            body: body.to_string(),
            confirm_label: confirm_label.to_string(),
            action,
            danger,
        }));
    }

    pub fn open_prompt(&mut self, modal: PromptModal) {
        self.modal = Some(Modal::Prompt(modal));
    }

    pub fn open_palette(&mut self, ctx: &egui::Context) {
        self.modal = Some(Modal::Palette(PaletteModal {
            query: String::new(),
            index: 0,
        }));
        let _ = ctx;
    }

    pub fn open_file_picker(&mut self, mode: PickerMode, initial: PathBuf) {
        let path = if initial.is_dir() {
            initial
        } else {
            self.home.clone()
        };
        let entries = backend::list_dir(&path).unwrap_or_default();
        self.modal = Some(Modal::Workspace(FilePickerModal {
            mode,
            path: path.clone(),
            input: path.to_string_lossy().to_string(),
            entries,
            error: None,
        }));
    }

    pub fn palette_items(&self) -> Vec<PaletteItem> {
        let l = self.lang;
        let mut v = vec![
            PaletteItem {
                label: tr(l, "New session", "新建会话", "新增工作階段").into(),
                hint: "Start a fresh omp conversation".into(),
                icon: Icon::Plus,
                action: PaletteAction::NewSession,
            },
            PaletteItem {
                label: tr(l, "Open chat", "打开对话", "開啟對話").into(),
                hint: "Conversation".into(),
                icon: Icon::Chat,
                action: PaletteAction::View(View::Chat),
            },
            PaletteItem {
                label: tr(l, "Sessions", "会话", "工作階段").into(),
                hint: "Resume past conversations".into(),
                icon: Icon::Sessions,
                action: PaletteAction::View(View::Sessions),
            },
            PaletteItem {
                label: tr(l, "Models", "模型", "模型").into(),
                hint: "Catalog, roles and provider sign-in".into(),
                icon: Icon::Models,
                action: PaletteAction::View(View::Models),
            },
            PaletteItem {
                label: tr(l, "Usage", "用量", "用量").into(),
                hint: "Spend, tokens and limits".into(),
                icon: Icon::Usage,
                action: PaletteAction::View(View::Usage),
            },
            PaletteItem {
                label: tr(l, "Agents & jobs", "智能体与作业", "智慧體與作業").into(),
                hint: "Subagents, background jobs and collab hosts".into(),
                icon: Icon::Agents,
                action: PaletteAction::View(View::Agents),
            },
            PaletteItem {
                label: tr(l, "Workers", "工作进程", "工作程序").into(),
                hint: "Workspace-bound omp processes and their sessions".into(),
                icon: Icon::Workers,
                action: PaletteAction::View(View::Workers),
            },
            PaletteItem {
                label: tr(l, "New worker", "新建工作进程", "新增工作程序").into(),
                hint: "Pick a workspace folder and start an omp worker there".into(),
                icon: Icon::Folder,
                action: PaletteAction::NewWorker,
            },
            PaletteItem {
                label: tr(l, "Integrations", "集成", "整合").into(),
                hint: "MCP, plugins, marketplace, skills, credentials".into(),
                icon: Icon::Integrations,
                action: PaletteAction::View(View::Integrations),
            },
            PaletteItem {
                label: tr(l, "Check for updates", "检查更新", "檢查更新").into(),
                hint: "GitHub releases, auto-update and install".into(),
                icon: Icon::Download,
                action: PaletteAction::CheckUpdate,
            },
            PaletteItem {
                label: tr(l, "Quit Nyx", "退出 Nyx", "結束 Nyx").into(),
                hint: "Close the window and all workers".into(),
                icon: Icon::X,
                action: PaletteAction::Quit,
            },
            PaletteItem {
                label: tr(l, "Session tree", "会话树", "工作階段樹").into(),
                hint: "Inspect branches, fork or navigate".into(),
                icon: Icon::Sessions,
                action: PaletteAction::SessionTree,
            },
            PaletteItem {
                label: tr(l, "Settings", "设置", "設定").into(),
                hint: "General preferences".into(),
                icon: Icon::Settings,
                action: PaletteAction::View(View::Settings),
            },
            PaletteItem {
                label: tr(l, "omp settings", "omp 设置", "omp 設定").into(),
                hint: "Edit every omp config key".into(),
                icon: Icon::Settings,
                action: PaletteAction::SettingsTab(crate::settings::SettingsTab::Omp),
            },
            PaletteItem {
                label: tr(l, "Edit config files", "编辑配置文件", "編輯設定檔案").into(),
                hint: "config.yml, models.yml, AGENTS.md".into(),
                icon: Icon::File,
                action: PaletteAction::SettingsTab(crate::settings::SettingsTab::Files),
            },
            PaletteItem {
                label: tr(l, "Rename session", "重命名会话", "重新命名工作階段").into(),
                hint: "omp set_session_name".into(),
                icon: Icon::Edit,
                action: PaletteAction::Rename,
            },
            PaletteItem {
                label: tr(l, "Compact context", "压缩上下文", "壓縮上下文").into(),
                hint: "/compact".into(),
                icon: Icon::Plan,
                action: PaletteAction::Compact,
            },
            PaletteItem {
                label: tr(l, "Stop omp worker", "停止 omp 工作进程", "停止 omp 工作程序").into(),
                hint: "Kill the active RPC worker".into(),
                icon: Icon::Stop,
                action: PaletteAction::StopWorker,
            },
            PaletteItem {
                label: tr(l, "Toggle sidebar", "切换侧栏", "切換側邊欄").into(),
                hint: "".into(),
                icon: Icon::Sidebar,
                action: PaletteAction::ToggleSidebar,
            },
            PaletteItem {
                label: tr(l, "Toggle background motion", "切换背景动效", "切換背景動效").into(),
                hint: "".into(),
                icon: Icon::Bolt,
                action: PaletteAction::ToggleMotion,
            },
            PaletteItem {
                label: "English".into(),
                hint: "Language".into(),
                icon: Icon::Globe,
                action: PaletteAction::Language(Lang::En),
            },
            PaletteItem {
                label: "简体中文".into(),
                hint: "Language".into(),
                icon: Icon::Globe,
                action: PaletteAction::Language(Lang::ZhCn),
            },
            PaletteItem {
                label: "繁體中文".into(),
                hint: "Language".into(),
                icon: Icon::Globe,
                action: PaletteAction::Language(Lang::ZhTw),
            },
            PaletteItem {
                label: tr(l, "Reload sessions", "重新加载会话列表", "重新載入工作階段清單").into(),
                hint: "Scan ~/.omp sessions".into(),
                icon: Icon::Refresh,
                action: PaletteAction::ReloadSessions,
            },
        ];
        if !self.composer.trim().is_empty() {
            v.insert(
                0,
                PaletteItem {
                    label: format!("/{}", self.composer.trim().trim_start_matches('/')),
                    hint: "Send command in composer".into(),
                    icon: Icon::Command,
                    action: PaletteAction::Send(self.composer.trim().to_string()),
                },
            );
        }
        v
    }

    pub fn run_palette_action(&mut self, ctx: &egui::Context, action: PaletteAction) {
        match action {
            PaletteAction::NewSession => self.new_session(ctx),
            PaletteAction::View(view) => {
                self.view = view;
                self.on_view_enter(ctx);
            }
            PaletteAction::SettingsTab(tab) => {
                self.view = View::Settings;
                self.settings.tab = tab;
                self.on_view_enter(ctx);
            }
            PaletteAction::Send(text) => {
                self.composer = text;
                self.slash_dismissed = false;
                self.focus_composer = true;
                self.send_current(ctx);
            }
            PaletteAction::ToggleSidebar => {
                self.sidebar_collapsed = !self.sidebar_collapsed;
                self.cfg.sidebar_collapsed = self.sidebar_collapsed;
                self.save_cfg();
            }
            PaletteAction::ToggleMotion => {
                self.cfg.bg_motion = !self.cfg.bg_motion;
                self.save_cfg();
            }
            PaletteAction::Rename => self.open_rename_modal(),
            PaletteAction::Compact => self.run_slash(ctx, "/compact"),
            PaletteAction::StopWorker => self.stop_worker(),
            PaletteAction::Language(lang) => self.set_language(lang),
            PaletteAction::ReloadSessions => self.spawn_sessions(ctx),
            PaletteAction::SessionTree => self.open_session_tree(ctx),
            PaletteAction::NewWorker => self.open_file_picker(PickerMode::NewWorker, self.home.clone()),
            PaletteAction::CheckUpdate => {
                self.view = View::Settings;
                self.settings.tab = crate::settings::SettingsTab::Updates;
                self.on_view_enter(ctx);
                self.spawn_update_check(ctx);
            }
            PaletteAction::Quit => {
                self.quitting = true;
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
    }

    pub fn on_view_enter(&mut self, ctx: &egui::Context) {
        match self.view {
            View::Sessions => {
                if !self.sessions.loaded && !self.sessions.loading {
                    self.sessions.loaded = true;
                    self.spawn_sessions(ctx);
                }
            }
            View::Models => {
                if self.models.catalog.is_none() && !self.models.loading {
                    self.spawn_models(ctx);
                }
                if !self.settings.omp_loaded && !self.settings.omp_loading {
                    self.spawn_omp_config(ctx);
                }
                if self.chat.ready && !self.models.login_loaded && !self.models.login_loading && !self.chat.closed {
                    self.load_login_providers(ctx);
                }
            }
            View::Usage => {
                if !self.usage.loaded && !self.usage.loading {
                    self.spawn_usage(ctx);
                }
                if self.usage.reset_text.is_none() && !self.usage.reset_loading {
                    self.usage.reset_loading = true;
                    self.spawn_cli_text(ctx, "usage_resets", vec!["usage".into(), "reset".into()], 30);
                }
            }
            View::Agents => {
                self.load_agents_cli(ctx);
            }
            View::Workers => {
                if !self.sessions.loaded && !self.sessions.loading {
                    self.sessions.loaded = true;
                    self.spawn_sessions(ctx);
                }
            }
            View::Integrations => {
                self.load_integrations(ctx);
            }
            View::Settings => {
                if self.settings.tab == crate::settings::SettingsTab::Omp
                    && !self.settings.omp_loaded
                    && !self.settings.omp_loading
                {
                    self.spawn_omp_config(ctx);
                }
                if self.settings.tab == crate::settings::SettingsTab::Files
                    && self.settings.file_doc.is_none()
                    && !self.settings.file_loading
                {
                    let name = self.settings.file_name.clone();
                    self.spawn_file_read(ctx, name);
                }
                if self.settings.tab == crate::settings::SettingsTab::Updates
                    && !self.update.checked
                    && !self.update.checking
                {
                    self.spawn_update_check(ctx);
                }
            }
            View::Chat => {}
        }
    }

    pub fn set_language(&mut self, lang: Lang) {
        self.lang = lang;
        self.cfg.lang = lang.code().to_string();
        self.save_cfg();
        if self.cfg.tray && self.tray_lang != lang {
            let ctx = self.last_ctx.clone();
            if let Some(ctx) = ctx {
                self.init_tray(&ctx);
            }
        }
    }

    pub fn open_rename_modal(&mut self) {
        if self.session.is_none() || self.chat.closed {
            self.toast(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
            return;
        }
        let current = self
            .chat
            .session_name
            .clone()
            .unwrap_or_default();
        self.open_prompt(PromptModal {
            title: tr(self.lang, "Rename session", "重命名会话", "重新命名工作階段").into(),
            label: tr(self.lang, "Session name", "会话名称", "工作階段名稱").into(),
            value: current,
            placeholder: tr(self.lang, "Session name", "会话名称", "工作階段名稱").into(),
            multiline: false,
            confirm_label: tr(self.lang, "Rename", "重命名", "重新命名").into(),
            action: PromptAction::RenameSession,
            error: None,
        });
    }

    pub fn open_goal_modal(&mut self) {
        if self.chat.goal.is_some() {
            self.toast(tr(self.lang, "A goal is already active", "已有进行中的目标", "已有進行中的目標"), ToastKind::Warning);
            return;
        }
        self.open_prompt(PromptModal {
            title: tr(self.lang, "New goal", "新建目标", "新增目標").into(),
            label: tr(self.lang, "Objective", "目标描述", "目標描述").into(),
            value: String::new(),
            placeholder: tr(self.lang, "What should omp keep working toward?", "你希望 omp 持续完成什么？", "你希望 omp 持續完成什麼？").into(),
            multiline: true,
            confirm_label: tr(self.lang, "Start goal", "开始目标", "開始目標").into(),
            action: PromptAction::NewGoal,
            error: None,
        });
    }

    pub fn toggle_recording(&mut self, ctx: &egui::Context) {
        if self.recording.is_active() {
            self.stop_recording(ctx);
        } else {
            self.recording.start("Nyx".into());
            self.toast(
                tr(self.lang, "Screen recording started", "屏幕录制已开始", "螢幕錄製已開始"),
                ToastKind::Info,
            );
        }
    }

    fn stop_recording(&mut self, ctx: &egui::Context) {
        match self.recording.stop() {
            Ok(path) => {
                let name = path
                    .file_name()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| path.to_string_lossy().to_string());
                self.toast(
                    format!(
                        "{}: {}",
                        tr(self.lang, "Recording saved", "录制已保存", "錄製已儲存"),
                        name
                    ),
                    ToastKind::Success,
                );
                if let Err(e) = self.recording.open_player(ctx, &path) {
                    self.toast(format!("Could not open recording: {e}"), ToastKind::Error);
                }
            }
            Err(e) => self.toast(format!("Recording failed: {e}"), ToastKind::Error),
        }
    }

    fn handle_recording_event(&mut self, ctx: &egui::Context, event: crate::recording::RecordingEvent) {
        match event {
            crate::recording::RecordingEvent::None => {}
            crate::recording::RecordingEvent::Stop => self.stop_recording(ctx),
            crate::recording::RecordingEvent::OpenRecording(path) => {
                if let Err(e) = self.recording.open_player(ctx, &path) {
                    self.toast(format!("Could not open recording: {e}"), ToastKind::Error);
                }
            }
            crate::recording::RecordingEvent::ClipRecording(path) => {
                self.open_clip_for(path, None);
            }
            crate::recording::RecordingEvent::ClosePlayer => self.recording.close_player(),
            crate::recording::RecordingEvent::CloseLibrary => self.recording.close_library(),
            crate::recording::RecordingEvent::CloseClip => self.recording.close_clip(),
        }
    }

    fn open_clip_for(&mut self, path: PathBuf, title: Option<String>) {
        self.recording.open_clip_for(path, title);
    }

    pub fn open_clip_latest(&mut self, title: Option<String>) {
        if let Err(e) = self.recording.open_clip_latest(title) {
            self.toast(e, ToastKind::Warning);
        }
    }

    fn handle_nyx_slash(&mut self, ctx: &egui::Context, text: &str) -> bool {
        let trimmed = text.trim();
        if trimmed == "/record" {
            self.toggle_recording(ctx);
            return true;
        }
        if trimmed == "/play" {
            self.recording.open_library();
            return true;
        }
        if let Some(rest) = trimmed.strip_prefix("/clip") {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let arg = rest.trim();
                if !arg.is_empty() {
                    let candidate = PathBuf::from(arg);
                    if candidate.is_file() {
                        self.recording.open_clip_for(candidate, None);
                        return true;
                    }
                }
                self.open_clip_latest(if arg.is_empty() { None } else { Some(arg.to_string()) });
                return true;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("/btw") {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let arg = rest.trim();
                if arg.is_empty() {
                    self.send_rpc(ctx, json!({"type": "get_btw_history"}), RpcKind::BtwHistory, 20000);
                } else if arg.eq_ignore_ascii_case("cancel") {
                    self.send_rpc(ctx, json!({"type": "btw_cancel"}), RpcKind::Generic, 15000);
                    self.toast(tr(self.lang, "Cancelling side question…", "正在取消侧边提问…", "正在取消側邊提問…"), ToastKind::Info);
                } else {
                    self.send_rpc(
                        ctx,
                        json!({"type": "btw", "question": arg}),
                        RpcKind::Generic,
                        30000,
                    );
                    self.toast(tr(self.lang, "Side question started", "已开始侧边提问", "已開始側邊提問"), ToastKind::Info);
                }
                return true;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("/goal") {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                let arg = rest.trim();
                match arg {
                    "" | "show" => {
                        if let Some(goal) = &self.chat.goal {
                            let objective = crate::protocol::goal_objective(goal);
                            let status = goal.get("status").and_then(Value::as_str).unwrap_or("");
                            self.toast(format!("Goal ({status}): {objective}"), ToastKind::Info);
                        } else {
                            self.toast(tr(self.lang, "No active goal", "没有进行中的目标", "沒有進行中的目標"), ToastKind::Info);
                        }
                    }
                    "pause" | "resume" | "drop" | "clear" => {
                        let op = if arg == "clear" { "drop" } else { arg };
                        self.send_rpc(ctx, json!({"type": "goal", "op": op}), RpcKind::Goal, 20000);
                    }
                    other => {
                        let objective = other.strip_prefix("set ").unwrap_or(other).trim();
                        if !objective.is_empty() {
                            self.send_rpc(
                                ctx,
                                json!({"type": "goal", "op": "create", "objective": objective}),
                                RpcKind::Goal,
                                20000,
                            );
                        }
                    }
                }
                return true;
            }
        }
        if let Some(rest) = trimmed.strip_prefix("/plan") {
            if rest.is_empty() || rest.starts_with(char::is_whitespace) {
                self.toast(
                    tr(
                        self.lang,
                        "omp's RPC mode does not expose plan mode — use the omp terminal UI or --plan-yolo",
                        "omp 的 RPC 模式未提供计划模式——请在 omp 终端界面使用，或使用 --plan-yolo",
                        "omp 的 RPC 模式未提供計畫模式——請在 omp 終端介面使用，或使用 --plan-yolo",
                    ),
                    ToastKind::Warning,
                );
                return true;
            }
        }
        if trimmed == "/collab" || trimmed.starts_with("/collab ") {
            let arg = trimmed.strip_prefix("/collab").unwrap_or("").trim();
            self.view = View::Agents;
            self.agents.tab = crate::extras::AgentsTab::Collab;
            self.agents.loaded_collab = false;
            self.load_agents_cli(ctx);
            if !arg.is_empty() && arg != "list" && arg != "status" {
                self.toast(
                    tr(
                        self.lang,
                        "Starting or stopping a collab host needs the omp terminal UI; active hosts are listed here",
                        "启动或停止协作宿主需要在 omp 终端界面操作；这里会列出活动宿主",
                        "啟動或停止協作主機需要在 omp 終端介面操作；這裡會列出活動主機",
                    ),
                    ToastKind::Info,
                );
            }
            return true;
        }
        if trimmed == "/join" || trimmed.starts_with("/join ") {
            self.toast(
                tr(
                    self.lang,
                    "Joining a collab guest session needs the omp terminal UI (`omp join`)",
                    "加入协作访客会话需要在 omp 终端界面操作（`omp join`）",
                    "加入協作訪客工作階段需要在 omp 終端介面操作（`omp join`）",
                ),
                ToastKind::Warning,
            );
            return true;
        }
        false
    }

    pub fn run_slash(&mut self, ctx: &egui::Context, text: &str) {
        if self.handle_nyx_slash(ctx, text) {
            return;
        }
        if self.session.is_none() || self.chat.closed {
            self.toast(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
            return;
        }
        self.send_rpc(
            ctx,
            json!({"type": "prompt", "message": text}),
            RpcKind::Prompt { optimistic_id: None },
            30000,
        );
    }

    pub fn stop_worker(&mut self) {
        self.halt_worker();
        self.toast(tr(self.lang, "omp worker stopped", "omp 工作进程已停止", "omp 工作程序已停止"), ToastKind::Info);
    }

    /// Kill the active omp worker and detach it from the UI state without toasting.
    pub(crate) fn halt_worker(&mut self) {
        if let Some(session) = self.session.take() {
            session.kill();
        }
        self.session_id = None;
        self.session_ready = false;
        self.bootstrap_started = false;
        self.pending.clear();
        self.chat.ready = false;
        self.chat.closed = true;
        self.chat.streaming = false;
        self.active_resume = None;
        self.popover = None;
    }

    pub fn slash_items(&self) -> Vec<(String, String, String)> {
        let query = self.composer.trim_start_matches('/').to_ascii_lowercase();
        let mut all: Vec<(String, String, String)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for c in &self.chat.commands {
            let name = c.get("name").and_then(Value::as_str).unwrap_or("").trim_start_matches('/').to_string();
            if name.is_empty() || !seen.insert(name.clone()) {
                continue;
            }
            let desc = c.get("description").and_then(Value::as_str).unwrap_or("").replace('\n', " ");
            let source = c.get("source").and_then(Value::as_str).unwrap_or("").to_string();
            all.push((name, desc, source));
        }
        for (name, desc, source) in [
            ("goal", "Set, pause, show or clear the active goal (omp RPC)", "nyx"),
            ("compact", "Summarize and compact the conversation context", "omp"),
            ("btw", "Ask a side question; /btw cancel or empty /btw for history", "nyx"),
            ("record", "Start or stop a native Nyx screen recording", "nyx"),
            ("play", "Open saved Nyx and omp recordings", "nyx"),
            ("clip", "Upload the latest recording with omp clip", "nyx"),
        ] {
            if seen.insert(name.into()) {
                all.push((name.into(), desc.into(), source.into()));
            }
        }
        let mut scored: Vec<(i32, usize, (String, String, String))> = Vec::new();
        for (idx, (name, desc, source)) in all.into_iter().enumerate() {
            let n = name.to_ascii_lowercase();
            let d = desc.to_ascii_lowercase();
            let score = if query.is_empty() {
                0
            } else if n == query {
                -1
            } else if n.starts_with(&query) {
                0
            } else if n.contains(&query) {
                1
            } else if d.contains(&query) {
                2
            } else {
                continue;
            };
            scored.push((score, idx, (name, desc, source)));
        }
        scored.sort_by(|a, b| {
            if query.is_empty() {
                a.1.cmp(&b.1)
            } else {
                a.0.cmp(&b.0)
                    .then(a.2 .0.len().cmp(&b.2 .0.len()))
                    .then(a.1.cmp(&b.1))
            }
        });
        scored.into_iter().take(500).map(|x| x.2).collect()
    }

    pub fn slash_open(&self) -> bool {
        if self.slash_dismissed || self.chat.closed {
            return false;
        }
        let t = self.composer.as_str();
        t.starts_with('/') && !t.chars().any(|c| c.is_whitespace())
    }

    pub fn send_current(&mut self, ctx: &egui::Context) {
        let text = self.composer.trim().to_string();
        let atts: Vec<Attachment> = self.attachments.drain(..).collect();
        if text.is_empty() && atts.is_empty() {
            return;
        }
        self.composer.clear();
        self.composer_cursor = 0;
        self.prediction.suffix.clear();
        self.prediction.for_text.clear();
        self.prediction.changed_at = None;
        self.slash_dismissed = false;
        self.focus_composer = true;
        if atts.is_empty() && self.handle_nyx_slash(ctx, &text) {
            return;
        }
        if atts.is_empty() {
            if let Some(command) = text.strip_prefix('!') {
                let command = command.trim();
                if !command.is_empty() {
                    if self.session.is_none() || self.chat.closed {
                        self.toast(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
                        self.composer = text;
                        return;
                    }
                    self.chat.bash_running = true;
                    let sent = self.send_rpc(
                        ctx,
                        json!({"type": "bash", "command": command}),
                        RpcKind::Bash { command: command.to_string() },
                        0,
                    );
                    if !sent {
                        self.chat.bash_running = false;
                        self.composer = text;
                    }
                    return;
                }
            }
        }
        if self.session.is_none() || self.chat.closed {
            self.toast(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
            self.composer = text;
            self.attachments = atts;
            return;
        }
        if atts.is_empty()
            && !self.chat.streaming
            && self.chat.continue_shortcuts.iter().any(|s| s == &text)
        {
            // Mirror omp's TUI shortcuts (`.` / `c`): continue the last turn instead of sending
            // the shortcut as a prompt.
            self.send_rpc(ctx, json!({"type": "resume"}), RpcKind::Generic, 30000);
            return;
        }
        if text.starts_with('/') && atts.is_empty() {
            self.send_rpc(
                ctx,
                json!({"type": "prompt", "message": text}),
                RpcKind::Prompt { optimistic_id: None },
                30000,
            );
            return;
        }
        let busy = self.chat.streaming;
        let optimistic_id = if busy {
            None
        } else {
            let id = format!("local-{}", now_ms());
            let images: Vec<(String, String)> = atts.iter().map(|a| (a.data.clone(), a.mime.clone())).collect();
            self.chat.messages.push(Message::user(id.clone(), text.clone(), images, now_ms()));
            if let Some(last) = self.chat.messages.last_mut() {
                last.pending = true;
            }
            Some(id)
        };
        let mut cmd = json!({"type": "prompt", "message": text});
        if busy {
            cmd["streamingBehavior"] = json!(if self.cfg.queue_mode == "follow-up" { "followUp" } else { "steer" });
        }
        if !atts.is_empty() {
            let images: Vec<Value> = atts
                .iter()
                .map(|a| json!({"type": "image", "data": a.data, "mimeType": a.mime}))
                .collect();
            cmd["images"] = json!(images);
        }
        if !self.send_rpc(ctx, cmd, RpcKind::Prompt { optimistic_id }, 45000) {
            if let Some(last) = self.chat.messages.last_mut() {
                if last.pending {
                    last.pending = false;
                    last.error = Some("omp worker unavailable".into());
                }
            }
        }
    }

    pub fn handle_abort(&mut self, ctx: &egui::Context) {
        if self.session.is_none() {
            return;
        }
        if self.chat.bash_running {
            self.chat.bash_running = false;
            self.send_rpc(ctx, json!({"type": "abort_bash"}), RpcKind::Generic, 15000);
        }
        if self.chat.streaming {
            self.send_rpc(ctx, json!({"type": "abort"}), RpcKind::Generic, 15000);
        }
    }

    pub fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        let (cmd, shift, alt, ctrl) = ctx.input(|i| {
            (
                i.modifiers.command || i.modifiers.ctrl,
                i.modifiers.shift,
                i.modifiers.alt,
                i.modifiers.ctrl,
            )
        });
        let _ = ctrl;
        if ctx.input(|i| i.key_pressed(Key::K) && cmd && !shift) {
            self.open_palette(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Comma) && cmd) {
            self.view = View::Settings;
            self.settings.tab = crate::settings::SettingsTab::General;
        }
        if ctx.input(|i| i.key_pressed(Key::B) && cmd) {
            self.sidebar_collapsed = !self.sidebar_collapsed;
            self.cfg.sidebar_collapsed = self.sidebar_collapsed;
            self.save_cfg();
        }
        if ctx.input(|i| i.key_pressed(Key::O) && cmd && shift) {
            self.new_session(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Period) && cmd) {
            self.handle_abort(ctx);
        }
        if self.view == View::Settings
            && self.settings.tab == crate::settings::SettingsTab::Files
            && ctx.input(|i| i.key_pressed(Key::S) && cmd)
        {
            if self.settings.file_content != self.settings.file_original {
                self.spawn_file_write(ctx);
            }
        }
        if ctx.input(|i| i.key_pressed(Key::Num1) && alt) {
            self.view = View::Chat;
        }
        if ctx.input(|i| i.key_pressed(Key::Num2) && alt) {
            self.view = View::Sessions;
            self.on_view_enter(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Num3) && alt) {
            self.view = View::Models;
            self.on_view_enter(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Num4) && alt) {
            self.view = View::Usage;
            self.on_view_enter(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Num5) && alt) {
            self.view = View::Agents;
            self.on_view_enter(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Num6) && alt) {
            self.view = View::Workers;
            self.on_view_enter(ctx);
        }
        if ctx.input(|i| i.key_pressed(Key::Num7) && alt) {
            self.view = View::Integrations;
            self.on_view_enter(ctx);
        }
    }

    // ------------------------------------------------------------------
    // Shell
    // ------------------------------------------------------------------

    fn render_sidebar(&mut self, ui: &mut Ui, ctx: &egui::Context, sidebar_open: f32) {
        let pal = self.pal;
        let lang = self.lang;
        // The panel width animates; cross-fade the compact rail and full layout around the
        // midpoint so expanding/collapsing reads as one motion instead of a hard swap.
        let rail = sidebar_open < 0.35;
        let rail_alpha = (1.0 - sidebar_open / 0.35).clamp(0.0, 1.0);
        let expanded_alpha = ((sidebar_open - 0.35) / 0.65).clamp(0.0, 1.0);
        let width = ui.available_width();
        ui.set_opacity(if rail { rail_alpha } else { expanded_alpha });
        // Footer lives in its own bottom panel so the recent-session list above can never
        // paint over it on short windows (e.g. the 1024x700 minimum height).
        if !rail {
            egui::Panel::bottom("nyx-sidebar-footer")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    ui.set_opacity(expanded_alpha);
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        if let Some(resp) = footer_row(
                            ui,
                            &pal,
                            Icon::Command,
                            tr(lang, "Command palette", "命令面板", "命令面板"),
                            width - 28.0,
                        ) {
                            if resp.clicked() {
                                self.open_palette(ctx);
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        if let Some(resp) = footer_row(
                            ui,
                            &pal,
                            Icon::Settings,
                            tr(lang, "Settings", "设置", "設定"),
                            width - 28.0,
                        ) {
                            if resp.clicked() {
                                self.view = View::Settings;
                                self.on_view_enter(ctx);
                            }
                        }
                    });
                    ui.add_space(2.0);
                    ui.horizontal(|ui| {
                        ui.add_space(14.0);
                        if let Some(resp) = footer_row(ui, &pal, Icon::Globe, lang.native_name(), width - 28.0) {
                            if resp.clicked() {
                                self.open_popover_from_response(PopoverKind::Language, resp.rect, ctx);
                            }
                        }
                    });
                    ui.add_space(8.0);
                });
        } else {
            egui::Panel::bottom("nyx-sidebar-footer-collapsed")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::NONE)
                .show(ui, |ui| {
                    ui.set_opacity(rail_alpha);
                    ui.add_space(6.0);
                    ui.vertical_centered(|ui| {
                        if icon_button(ui, Icon::Command, false, true, tr(lang, "Command palette", "命令面板", "命令面板")).clicked() {
                            self.open_palette(ctx);
                        }
                        ui.add_space(4.0);
                        if icon_button(ui, Icon::Settings, self.view == View::Settings, true, tr(lang, "Settings", "设置", "設定")).clicked() {
                            self.view = View::Settings;
                            self.on_view_enter(ctx);
                        }
                    });
                    ui.add_space(10.0);
                });
        }
        ui.add_space(if rail { 8.0 } else { 9.0 });
        ui.horizontal(|ui| {
            ui.add_space(if rail { 13.0 } else { 16.0 });
            // The Night Iris brand mark: the SVG source is embedded as a PNG texture at startup.
            let logo_side = if rail { 28.0 } else { 30.0 };
            let (rect, resp) = ui.allocate_exact_size(Vec2::splat(logo_side), Sense::click());
            if let Some(tex) = &self.logo {
                let uv = Rect::from_min_max(Pos2::new(0.0, 0.0), Pos2::new(1.0, 1.0));
                ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
            } else {
                let rr = CornerRadius::same(if rail { 9 } else { 10 });
                ui.painter().rect_filled(rect, rr, pal.accent);
                let g = ui.painter().layout_no_wrap("Nyx".into(), pal.display(14.0), Color32::from_rgb(18, 9, 28));
                ui.painter().galley(rect.center() - g.size() / 2.0, g, Color32::from_rgb(18, 9, 28));
            }
            if resp.clicked() {
                self.view = View::Chat;
            }
            if !rail {
                ui.add_space(9.0);
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 0.0;
                    ui.add(egui::Label::new(
                        egui::RichText::new("Nyx").font(pal.display(19.0)).color(pal.text),
                    ));
                    let mut tagline = egui::text::LayoutJob::default();
                    tagline.append(
                        tr(lang, "A NOCTURNE FOR OMP", "为 omp 而作的夜曲", "為 omp 而作的夜曲"),
                        0.0,
                        egui::TextFormat {
                            font_id: FontId::new(9.0, egui::FontFamily::Proportional),
                            color: pal.dim,
                            extra_letter_spacing: 1.25,
                            ..Default::default()
                        },
                    );
                    ui.add(egui::Label::new(tagline));
                });
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Sidebar, false, true, tr(lang, "Collapse sidebar", "收起侧栏", "收起側邊欄")).clicked() {
                        self.sidebar_collapsed = true;
                        self.cfg.sidebar_collapsed = true;
                        self.save_cfg();
                    }
                });
            }
        });
        ui.add_space(if rail { 8.0 } else { 12.0 });
        if rail {
            ui.vertical_centered(|ui| {
                if icon_button(ui, Icon::Sidebar, false, true, tr(lang, "Expand sidebar", "展开侧栏", "展開側邊欄")).clicked() {
                    self.sidebar_collapsed = false;
                    self.cfg.sidebar_collapsed = false;
                    self.save_cfg();
                }
                ui.add_space(4.0);
                let resp = sidebar_circle_button(ui, &pal, Icon::Plus, true, tr(lang, "New session", "新建会话", "新增工作階段"));
                if resp.clicked() {
                    self.new_session(ctx);
                }
            });
            ui.add_space(8.0);
            for (view, icon, label_en, label_cn, label_tw) in [
                (View::Chat, Icon::Chat, "Chat", "对话", "對話"),
                (View::Sessions, Icon::Sessions, "Sessions", "会话", "工作階段"),
                (View::Models, Icon::Models, "Models", "模型", "模型"),
                (View::Usage, Icon::Usage, "Usage", "用量", "用量"),
                (View::Agents, Icon::Agents, "Agents", "智能体", "智慧體"),
                (View::Workers, Icon::Workers, "Workers", "工作进程", "工作程序"),
                (View::Integrations, Icon::Integrations, "Integrations", "集成", "整合"),
            ] {
                let active = self.view == view;
                let label = tr(lang, label_en, label_cn, label_tw);
                ui.vertical_centered(|ui| {
                    if icon_button(ui, icon, active, true, label).clicked() {
                        self.view = view;
                        self.on_view_enter(ctx);
                    }
                });
                ui.add_space(2.0);
            }
            return;
        }

        // New session button
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            let w = width - 30.0;
            let (rect, response) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
            let hover = ctx.animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
            let fill = Color32::from_rgb(
                (pal.accent.r() as f32 * (1.0 + 0.06 * hover)).min(255.0) as u8,
                (pal.accent.g() as f32 * (1.0 + 0.06 * hover)).min(255.0) as u8,
                (pal.accent.b() as f32 * (1.0 + 0.06 * hover)).min(255.0) as u8,
            );
            ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
            ui.painter().rect_stroke(rect, CornerRadius::same(11), Stroke::new(1.0, alpha(Color32::WHITE, 36)), egui::StrokeKind::Inside);
            let g = ui.painter().layout_no_wrap(
                tr(lang, "New session", "新建会话", "新增工作階段").into(),
                FontId::new(13.6, egui::FontFamily::Proportional),
                Color32::from_rgb(16, 9, 26),
            );
            let ir = Rect::from_min_size(Pos2::new(rect.left() + 18.0, rect.center().y - 7.5), Vec2::splat(15.0));
            paint_icon(ui.painter(), ir, Icon::Plus, Color32::from_rgb(16, 9, 26));
            ui.painter().galley(
                Pos2::new(rect.left() + 42.0, rect.center().y - g.size().y / 2.0),
                g,
                Color32::from_rgb(16, 9, 26),
            );
            // shortcut hint
            let hint = format!("{}+Shift+O", crate::i18n::mod_symbol());
            let hg = ui.painter().layout_no_wrap(hint.into(), pal.mono(9.5), Color32::from_rgb(40, 22, 58));
            ui.painter().galley(
                Pos2::new(rect.right() - hg.size().x - 12.0, rect.center().y - hg.size().y / 2.0),
                hg,
                Color32::from_rgb(40, 22, 58),
            );
            if response.clicked() {
                self.new_session(ctx);
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        });
        ui.add_space(12.0);

        // Nav
        let nav = [
            (View::Chat, Icon::Chat, "Chat", "对话", "對話", None),
            (View::Sessions, Icon::Sessions, "Sessions", "会话", "工作階段", Some(self.sessions.items.len())),
            (View::Models, Icon::Models, "Models", "模型", "模型", None),
            (View::Usage, Icon::Usage, "Usage", "用量", "用量", None),
            (View::Agents, Icon::Agents, "Agents", "智能体", "智慧體", Some(self.agents.subagents.len())),
            (View::Workers, Icon::Workers, "Workers", "工作进程", "工作程序", Some(self.workers.len())),
            (View::Integrations, Icon::Integrations, "Integrations", "集成", "整合", None),
        ];
        ui.scope(|ui| {
        ui.spacing_mut().item_spacing.y = 2.0;
        for (view, icon, en, cn, tw, count) in nav {
            ui.horizontal(|ui| {
                ui.add_space(10.0);
                let w = width - 20.0;
                let (rect, response) = ui.allocate_exact_size(Vec2::new(w, 40.0), Sense::click());
                let active = self.view == view;
                let hover = ctx.animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
                if active {
                    ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.accent, 26));
                    ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, alpha(pal.accent, 70)), egui::StrokeKind::Inside);
                    let bar = Rect::from_min_size(Pos2::new(rect.left() - 10.0, rect.top() + 10.0), Vec2::new(2.5, 20.0));
                    ui.painter().rect_filled(bar, CornerRadius::same(2), pal.accent);
                } else if hover > 0.0 {
                    ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.surface3, (hover * 170.0) as u8));
                }
                let color = if active { pal.text } else { pal.text2 };
                let ir = Rect::from_min_size(Pos2::new(rect.left() + 13.0, rect.center().y - 8.5), Vec2::splat(17.0));
                paint_icon(ui.painter(), ir, icon, if active { pal.accent2 } else { color });
                let g = ui.painter().layout_no_wrap(
                    tr(lang, en, cn, tw).into(),
                    FontId::new(13.8, egui::FontFamily::Proportional),
                    color,
                );
                ui.painter().galley(
                    Pos2::new(rect.left() + 41.0, rect.center().y - g.size().y / 2.0),
                    g,
                    color,
                );
                if let Some(n) = count {
                    if n > 0 {
                        let cg = ui.painter().layout_no_wrap(n.to_string(), pal.mono(10.0), pal.muted);
                        let chip_r = Rect::from_min_size(
                            Pos2::new(rect.right() - cg.size().x - 20.0, rect.center().y - 9.0),
                            Vec2::new(cg.size().x + 14.0, 18.0),
                        );
                        ui.painter().rect_filled(chip_r, CornerRadius::same(6), alpha(pal.surface3, 190));
                        ui.painter().galley(
                            Pos2::new(chip_r.center().x - cg.size().x / 2.0, chip_r.center().y - cg.size().y / 2.0),
                            cg,
                            pal.muted,
                        );
                    }
                }
                if response.clicked() {
                    self.view = view;
                    self.on_view_enter(ctx);
                }
                if response.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
            });
            ui.add_space(1.0);
        }
        });

        ui.add_space(10.0);
        let mut picked: Option<(String, String)> = None;
        let mut delete_picked: Option<String> = None;
        let recent_room = ui.available_height();
        if recent_room > 48.0 {
            ui.horizontal(|ui| {
                ui.add_space(18.0);
                widgets::eyebrow(ui, tr(lang, "RECENT SESSIONS", "最近会话", "最近工作階段"), pal.dim);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if icon_button(ui, Icon::Refresh, false, !self.sessions.loading, tr(lang, "Refresh sessions", "刷新会话", "重新整理工作階段")).clicked() {
                    self.spawn_sessions(ctx);
                }
            });
        });
        ui.add_space(4.0);
        let active = self.active_file();
        let rows: Vec<(String, String, String, String)> = self
            .sessions
            .items
            .iter()
            .take(14)
            .map(|s| (s.path.clone(), s.title.clone(), crate::config::pretty_path(Path::new(&s.cwd)), s.model.clone()))
            .collect();
        if rows.is_empty() && !self.sessions.loading {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.add_space(16.0);
                ui.add(egui::Label::new(egui::RichText::new(tr(lang, "No saved sessions yet", "还没有保存的会话", "還沒有儲存的工作階段")).size(11.5).color(pal.dim)));
            });
        } else {
            let avail_h = ui.available_height();
            if avail_h > 24.0 {
            ScrollArea::vertical().id_salt("sidebar-sessions").max_height(avail_h).show(ui, |ui| {
                for (path, title, cwd, model) in &rows {
                    ui.horizontal(|ui| {
                        ui.add_space(8.0);
                        let w = ui.available_width() - 10.0;
                        let (rect, response) = ui.allocate_exact_size(Vec2::new(w, 52.0), Sense::click());
                        let is_active = active.as_deref() == Some(path.as_str());
                        let hover = ctx.animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
                        if is_active {
                            ui.painter().rect_filled(rect, CornerRadius::same(9), alpha(pal.accent, 22));
                            ui.painter().rect_stroke(rect, CornerRadius::same(9), Stroke::new(1.0, alpha(pal.accent, 60)), egui::StrokeKind::Inside);
                        } else if hover > 0.0 {
                            ui.painter().rect_filled(rect, CornerRadius::same(9), alpha(pal.surface2, (hover * 190.0) as u8));
                        }
                        let text_w = (rect.width() - 42.0).max(24.0);
                        let title_clip = ellipsize_width(ui.painter(), title, FontId::new(12.8, egui::FontFamily::Proportional), pal.text, text_w);
                        let tg = ui.painter().layout_no_wrap(title_clip, FontId::new(12.8, egui::FontFamily::Proportional), pal.text);
                        ui.painter().galley(Pos2::new(rect.left() + 9.0, rect.top() + 9.0), tg, pal.text);
                        let sub = format!("{} · {}", if model.is_empty() { tr(lang, "omp session", "omp 会话", "omp 工作階段") } else { model.as_str() }, cwd);
                        let sub_clip = ellipsize_width(ui.painter(), &sub, FontId::new(10.6, egui::FontFamily::Proportional), pal.muted, text_w);
                        let sg = ui.painter().layout_no_wrap(sub_clip, FontId::new(10.6, egui::FontFamily::Proportional), pal.muted);
                        ui.painter().galley(Pos2::new(rect.left() + 9.0, rect.top() + 29.0), sg, pal.muted);
                        // One-click delete affordance on every recent row; opens the shared
                        // confirmation so a misclick can't destroy a transcript.
                        let trash_rect = Rect::from_center_size(
                            Pos2::new(rect.right() - 18.0, rect.center().y),
                            Vec2::splat(28.0),
                        );
                        let trash_resp = ui.interact(trash_rect, response.id.with("del"), Sense::click());
                        let trash_hot = trash_resp.hovered() || is_active;
                        if trash_hot {
                            ui.painter().rect_filled(trash_rect, CornerRadius::same(7), alpha(if trash_resp.hovered() { pal.red } else { pal.surface3 }, if trash_resp.hovered() { 36 } else { 150 }));
                        }
                        paint_icon(ui.painter(), trash_rect.shrink(8.0), Icon::Trash, if trash_resp.hovered() { pal.red } else if trash_hot { pal.text2 } else { pal.dim });
                        if trash_resp.clicked() {
                            delete_picked = Some(path.clone());
                        } else if response.clicked() {
                            picked = Some((path.clone(), String::new()));
                        }
                        if response.hovered() || trash_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                    });
                    ui.add_space(2.0);
                }
            });
            }
        }
        }
        if let Some(path) = delete_picked {
            if let Some(s) = self.sessions.items.iter().find(|s| s.path == path) {
                let title = s.title.clone();
                self.open_confirm(
                    ctx,
                    tr(lang, "Delete this session?", "删除这个会话？", "刪除這個工作階段？"),
                    &format!("{}: {}\n{}", tr(lang, "This removes the transcript and its local artifacts", "这会删除对话记录及其本地附件", "這會刪除對話記錄與其本機附件"), title, s.path),
                    tr(lang, "Delete", "删除", "刪除"),
                    ConfirmAction::DeleteSession { path: s.path.clone(), title: s.title.clone() },
                    true,
                );
            }
        }
        if let Some((path, _)) = picked {
            if let Some(s) = self.sessions.items.iter().find(|s| s.path == path) {
                let cwd = s.cwd.clone();
                self.resume_session(ctx, path, cwd);
            }
        }
    }

    fn render_topbar(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.add_space(14.0);
            if self.sidebar_collapsed {
                if icon_button(ui, Icon::Sidebar, false, true, tr(lang, "Expand sidebar", "展开侧栏", "展開側邊欄")).clicked() {
                    self.sidebar_collapsed = false;
                    self.cfg.sidebar_collapsed = false;
                    self.save_cfg();
                }
            }
            // Workspace selector
            let raw_cwd_name = self
                .session_cwd
                .file_name()
                .and_then(|s| s.to_str())
                .unwrap_or("workspace")
                .to_string();
            let cwd_name = truncate_chars(&raw_cwd_name, 22);
            let resp = chip(ui, Icon::Folder, &cwd_name, false, true, true, tr(lang, "Switch workspace", "切换工作区", "切換工作區"));
            if resp.clicked() {
                self.open_popover_from_response(PopoverKind::Workspace, resp.rect, ctx);
            }
            if let Some(branch) = self.branch.clone() {
                ui.add_space(2.0);
                let resp = chip(ui, Icon::Edit, &branch, false, false, false, "");
                let _ = resp;
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(12.0);
                if icon_button(ui, Icon::Settings, self.view == View::Settings, true, tr(lang, "Settings", "设置", "設定")).clicked() {
                    self.view = View::Settings;
                    self.on_view_enter(ctx);
                }
                let more_resp = icon_button(ui, Icon::More, false, true, tr(lang, "Session menu", "会话菜单", "工作階段選單"));
                if more_resp.clicked() {
                    self.open_popover_from_response(PopoverKind::SessionMenu, more_resp.rect, ctx);
                }
                if icon_button(ui, Icon::Command, false, true, tr(lang, "Command palette", "命令面板", "命令面板")).clicked() {
                    self.open_palette(ctx);
                }
                let motion_active = self.cfg.bg_motion && !self.cfg.reduce_motion;
                if icon_button(ui, Icon::Bolt, motion_active, true, tr(lang, "Toggle background motion", "切换背景动效", "切換背景動效")).clicked() {
                    self.cfg.bg_motion = !self.cfg.bg_motion;
                    self.save_cfg();
                }
                if self.update.update_available() && !self.update.dismissed {
                    let ver = self.update.latest.as_ref().map(|r| r.version.clone()).unwrap_or_default();
                    let label = format!("{} v{ver}", tr(lang, "Update", "更新", "更新"));
                    if chip(ui, Icon::Download, &label, true, true, true, tr(lang, "Update available", "有可用更新", "有可用更新")).clicked() {
                        self.view = View::Settings;
                        self.settings.tab = crate::settings::SettingsTab::Updates;
                        self.on_view_enter(ctx);
                    }
                }
                if !self.workers.is_empty() && self.workers.len() > 1 {
                    let wlabel = format!("{} {}", tr(lang, "Workers", "工作进程", "工作程序"), self.workers.len());
                    if chip(ui, Icon::Workers, &wlabel, false, true, true, tr(lang, "Manage workers", "管理工作进程", "管理工作程序")).clicked() {
                        self.view = View::Workers;
                        self.on_view_enter(ctx);
                    }
                }
                if let Some((_label, text)) = self.ui_status_text() {
                    let label = format!("● {text}");
                    status_pill_color(ui, &pal, &label, pal.accent2);
                }
                if let Some((done, total)) = self.todo_progress() {
                    let label = format!("{} {done}/{total}", tr(lang, "Tasks", "任务", "任務"));
                    status_pill_color(ui, &pal, &label, pal.accent2);
                }
                let conn_label = self.connection_label();
                let conn_kind = self.connection_kind();
                status_pill_kind(ui, &pal, &conn_label, conn_kind);
            });
        });
        ui.add_space(6.0);
        let rect = ui.max_rect();
        ui.painter().line_segment(
            [Pos2::new(rect.left(), rect.bottom() - 1.0), Pos2::new(rect.right(), rect.bottom() - 1.0)],
            Stroke::new(1.0, alpha(pal.line, 150)),
        );
    }

    fn connection_label(&self) -> String {
        let l = self.lang;
        if self.starting {
            tr(l, "starting omp", "正在启动 omp", "正在啟動 omp").to_string()
        } else if self.session.is_none() {
            tr(l, "offline", "未连接", "未連線").to_string()
        } else if self.chat.closed {
            tr(l, "disconnected", "连接已断开", "連線已中斷").to_string()
        } else if !self.chat.ready {
            tr(l, "waking omp", "正在唤醒 omp", "正在喚醒 omp").to_string()
        } else {
            tr(l, "omp connected", "omp 已连接", "omp 已連線").to_string()
        }
    }

    fn connection_kind(&self) -> ToastKind {
        if self.starting || (self.session.is_some() && !self.chat.closed && !self.chat.ready) {
            ToastKind::Warning
        } else if self.session.is_some() && !self.chat.closed {
            ToastKind::Success
        } else {
            ToastKind::Error
        }
    }

    fn ui_status_text(&self) -> Option<(String, String)> {
        if self.chat.ui_status.trim().is_empty() {
            None
        } else {
            Some((self.chat.ui_status.clone(), self.chat.ui_status.clone()))
        }
    }

    fn todo_progress(&self) -> Option<(usize, usize)> {
        if self.chat.todo_phases.is_empty() {
            return None;
        }
        let mut done = 0usize;
        let mut total = 0usize;
        for phase in &self.chat.todo_phases {
            if let Some(tasks) = phase.get("tasks").and_then(Value::as_array) {
                total += tasks.len();
                for task in tasks {
                    let completed = task.get("completed").and_then(Value::as_bool).unwrap_or(false)
                        || task.get("status").and_then(Value::as_str).map(|s| s == "completed" || s == "done").unwrap_or(false);
                    if completed {
                        done += 1;
                    }
                }
            } else if let Some(tasks) = phase.get("items").and_then(Value::as_array) {
                total += tasks.len();
                for task in tasks {
                    if task.get("completed").and_then(Value::as_bool).unwrap_or(false) {
                        done += 1;
                    }
                }
            }
        }
        if total == 0 {
            None
        } else {
            Some((done, total))
        }
    }

    pub fn open_popover_from_response(&mut self, kind: PopoverKind, anchor: Rect, ctx: &egui::Context) {
        if let Some(p) = &self.popover {
            if p.kind == kind {
                self.popover = None;
                return;
            }
        }
        self.popover = Some(PopoverState { kind, anchor, opened_frame: self.frame_no });
        self.slash_dismissed = true;
        if kind == PopoverKind::Model {
            self.picker.query.clear();
            self.picker.rows.clear();
            self.picker.error = None;
            self.picker.loading = true;
            self.request_model_picker(ctx, String::new());
        }
    }

    // ------------------------------------------------------------------
    // Chat page + composer
    // ------------------------------------------------------------------

    fn render_chat_page(&mut self, ui: &mut Ui) {
        if self.chat.messages.is_empty() && self.chat.initialized && self.cfg.show_welcome {
            self.render_welcome(ui);
            return;
        }
        if self.chat.messages.is_empty() && !self.chat.initialized {
            let pal = self.pal;
            ui.vertical_centered(|ui| {
                ui.add_space(120.0);
                if self.starting || !self.chat.closed {
                    widgets::spinner(ui, 28.0);
                    ui.add_space(10.0);
                    ui.add(egui::Label::new(
                        egui::RichText::new(if self.starting {
                            tr(self.lang, "Starting omp worker…", "正在启动 omp 工作进程…", "正在啟動 omp 工作程序…")
                        } else {
                            tr(self.lang, "Loading session…", "正在加载会话…", "正在載入工作階段…")
                        })
                        .size(13.0)
                        .color(pal.muted),
                    ));
                } else {
                    widgets::empty_state(
                        ui,
                        Icon::Alert,
                        tr(self.lang, "omp is not running", "omp 未在运行", "omp 未在執行"),
                        self.last_error.as_deref().unwrap_or(tr(self.lang, "Start a new session to reconnect.", "新建会话即可重新连接。", "新增工作階段即可重新連線。")),
                    );
                    if button(ui, tr(self.lang, "Open settings", "打开设置", "開啟設定"), ButtonKind::Secondary, true).clicked() {
                        self.view = View::Settings;
                        self.settings.tab = crate::settings::SettingsTab::General;
                    }
                }
            });
            return;
        }
        if self.chat.messages.is_empty() && !self.cfg.show_welcome {
            return;
        }
        let mut toggle_actions: Vec<(usize, usize)> = Vec::new();
        ScrollArea::vertical()
            .id_salt("nyx-transcript")
            .auto_shrink([false, false])
            .stick_to_bottom(true)
            .show(ui, |ui| {
                ui.add_space(10.0);
                ui.vertical_centered(|ui| {
                    let avail = (ui.available_width() - 32.0).max(320.0);
                    ui.allocate_ui_with_layout(Vec2::new(avail.min(MAX_W), 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(avail.min(MAX_W));
                        ui.spacing_mut().item_spacing.y = 4.0;
                        let count = self.chat.messages.len();
                        for i in 0..count {
                            self.render_message(ui, i, &mut toggle_actions);
                            ui.add_space(8.0);
                        }
                        if count > 0 && !self.chat.streaming && self.chat.initialized {
                            // quiet end spacing
                        }
                        ui.add_space(4.0);
                    });
                });
            });
        for (mi, bi) in toggle_actions {
            if let Some(m) = self.chat.messages.get_mut(mi) {
                if let Some(block) = m.blocks.get_mut(bi) {
                    match block {
                        protocol::Block::Tool(t) => t.open = !t.open,
                        protocol::Block::Thinking { open, .. } => *open = !*open,
                        _ => {}
                    }
                }
            }
        }
    }

    fn render_message(&mut self, ui: &mut Ui, idx: usize, _toggles: &mut Vec<(usize, usize)>) {
        let pal = self.pal;
        let lang = self.lang;
        let show_thinking = self.cfg.show_thinking;
        let show_time = self.defaults.usage_enabled
            && self.defaults.usage_items.iter().any(|item| item == "request.stamp");
        let expand_tools = self.cfg.expand_tools;
        let Some(msg_snapshot) = self.chat.messages.get(idx) else { return };
        let role = msg_snapshot.role;
        let msg_id = msg_snapshot.id.clone();
        let ts = msg_snapshot.ts;
        let streaming = msg_snapshot.streaming;
        let pending = msg_snapshot.pending;
        let error = msg_snapshot.error.clone();
        let model = msg_snapshot.model.clone();
        let provider = msg_snapshot.provider.clone();
        let duration = msg_snapshot.duration;
        let ttft = msg_snapshot.ttft;
        let usage = msg_snapshot.usage.clone();
        let blocks_len = msg_snapshot.blocks.len();
        let system_kind = msg_snapshot.system_kind.clone();
        let local_tools = msg_snapshot.local_tools;

        match role {
            Role::System => {
                let text = msg_snapshot.text();
                if text.trim().is_empty() {
                    return;
                }
                let col_w = ui.available_width().min(MAX_W);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 0.0;
                    ui.add_space(26.0);
                    let w = (col_w - 52.0).max(200.0);
                    let is_err = system_kind == "error";
                    let is_cmd = system_kind == "command";
                    let color = if is_err { pal.red } else if is_cmd { pal.text2 } else { pal.muted };
                    egui::Frame::new()
                        .fill(if is_err { alpha(pal.red, 16) } else { alpha(pal.surface, 160) })
                        .stroke(Stroke::new(1.0, if is_err { alpha(pal.red, 80) } else { pal.line }))
                        .corner_radius(CornerRadius::same(11))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_max_width(w - 26.0);
                            if is_cmd {
                                ui.add(egui::Label::new(egui::RichText::new(text).font(pal.mono(12.0)).color(color)).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                            } else {
                                ui.add(egui::Label::new(egui::RichText::new(text).size(12.2).color(color)).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                            }
                        });
                });
            }
            Role::User => {
                let col_w = ui.available_width().min(MAX_W);
                let mut img_cache = std::mem::take(&mut self.image_cache);
                ui.horizontal_top(|ui| {
                    // avatar
                    let (ar, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    ui.painter().circle_filled(ar.center(), 14.0, pal.surface3);
                    ui.painter().circle_stroke(ar.center(), 14.0, Stroke::new(1.0, pal.line_strong));
                    paint_icon(ui.painter(), ar.shrink(8.0), Icon::User, pal.text2);
                    let content_w = (col_w - 38.0).min(660.0).max(200.0);
                    ui.allocate_ui_with_layout(Vec2::new(content_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(content_w);
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(egui::RichText::new(tr(lang, "You", "你", "你")).font(pal.display(13.2)).color(pal.text)));
                            if pending {
                                ui.add(egui::Label::new(egui::RichText::new(tr(lang, "sending…", "发送中…", "傳送中…")).size(10.5).color(pal.muted)));
                            }
                        });
                        ui.add_space(2.0);
                        egui::Frame::new()
                            .fill(Color32::from_rgb(18, 16, 29))
                            .stroke(Stroke::new(1.0, pal.line_strong))
                            .corner_radius(CornerRadius::same(13))
                            .inner_margin(Margin::symmetric(13, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                let msg = &self.chat.messages[idx];
                                for b in &msg.blocks {
                                    match b {
                                        protocol::Block::Text(t) => {
                                            if !t.is_empty() {
                                                ui.add(egui::Label::new(egui::RichText::new(t).size(14.2).color(pal.text)).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                                            }
                                        }
                                        protocol::Block::Image { mime, data } => {
                                            ui.add_space(4.0);
                                            crate::extras::image_thumb(ui, &mut img_cache, &pal, data, mime);
                                        }
                                        _ => {}
                                    }
                                }
                            });
                        if let Some(err) = &error {
                            ui.add_space(3.0);
                            ui.add(egui::Label::new(egui::RichText::new(err).size(11.8).color(pal.red)).wrap_mode(egui::TextWrapMode::Wrap));
                        }
                    });
                });
                self.image_cache = img_cache;
            }
            Role::Assistant => {
                // If only local tool messages exist, skip the avatar header and draw just tool cards.
                if local_tools && blocks_len == 1 && self.chat.messages.get(idx).map(|m| m.blocks.iter().all(|b| matches!(b, protocol::Block::Tool(_)))).unwrap_or(false) {
                    let col_w = ui.available_width().min(MAX_W);
                    ui.horizontal_top(|ui| {
                        ui.spacing_mut().item_spacing.x = 0.0;
                        ui.add_space(38.0);
                        let w = (col_w - 38.0).max(200.0);
                        ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                            ui.set_width(w);
                            self.render_blocks(ui, idx, show_thinking, show_time, expand_tools, streaming);
                        });
                    });
                    return;
                }
                let col_w = ui.available_width().min(MAX_W);
                ui.horizontal_top(|ui| {
                    let (ar, _) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::hover());
                    if let Some(tex) = &self.logo {
                        ui.painter().image(tex.id(), ar, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    } else {
                        ui.painter().circle_filled(ar.center(), 14.0, pal.accent);
                        ui.painter().circle_stroke(ar.center(), 14.0, Stroke::new(1.0, alpha(pal.accent2, 120)));
                        let g = ui.painter().layout_no_wrap("N".into(), pal.display(15.0), Color32::from_rgb(18, 9, 28));
                        ui.painter().galley(ar.center() - g.size() / 2.0 + Vec2::new(0.0, 0.5), g, Color32::from_rgb(18, 9, 28));
                    }
                    let content_w = (col_w - 38.0).max(200.0);
                    ui.allocate_ui_with_layout(Vec2::new(content_w, 0.0), Layout::top_down(Align::Min), |ui| {
                        ui.set_width(content_w);
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(egui::RichText::new("Nyx").font(pal.display(13.4)).color(pal.text)));
                            let model_tag = match (&provider, &model) {
                                (Some(p), Some(m)) if !p.is_empty() => format!("{p}/{m}"),
                                (None, Some(m)) => m.clone(),
                                _ => {
                                    let m = self.chat.model.as_ref().map(|m| m.selector()).unwrap_or_default();
                                    m
                                }
                            };
                            if !model_tag.is_empty() {
                                badge(ui, &model_tag, pal.muted);
                            }
                            if streaming {
                                widgets::spinner(ui, 13.0);
                            }
                        });
                        ui.add_space(3.0);
                        self.render_blocks(ui, idx, show_thinking, show_time, expand_tools, streaming);
                        if let Some(err) = &error {
                            ui.add_space(3.0);
                            egui::Frame::new()
                                .fill(alpha(pal.red, 15))
                                .stroke(Stroke::new(1.0, alpha(pal.red, 80)))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(10, 7))
                                .show(ui, |ui| {
                                    ui.add(egui::Label::new(egui::RichText::new(err).size(12.2).color(pal.red)).wrap_mode(egui::TextWrapMode::Wrap));
                                });
                        }
                        if !streaming && self.defaults.usage_enabled {
                            let mut parts: Vec<String> = Vec::new();
                            if let Some(u) = &usage {
                                if u.total > 0 || u.input > 0 || u.output > 0 {
                                    parts.push(format!("↑ {} · ↓ {}", format_compact(u.input), format_compact(u.output)));
                                }
                                if u.cache_read > 0 || u.cache_write > 0 {
                                    parts.push(format!(
                                        "cache {}{}",
                                        format_compact(u.cache_read),
                                        if u.cache_write > 0 { format!(" / {}", format_compact(u.cache_write)) } else { String::new() }
                                    ));
                                }
                                if u.cost > 0.0 {
                                    parts.push(format_cost(u.cost));
                                }
                                if let Some(d) = duration {
                                    if d > 0.0 {
                                        parts.push(format_duration(d / 1000.0));
                                    }
                                }
                                if let Some(t) = ttft {
                                    if t > 0.0 {
                                        parts.push(format!("ttft {}", format_duration(t / 1000.0)));
                                    }
                                }
                            }
                            // omp renders request timestamps as part of the usage line when
                            // `display.usage.items` includes `request.stamp`; mirror that here.
                            if show_time && ts > 0 {
                                parts.push(format_clock(ts));
                            }
                            if !parts.is_empty() {
                                ui.add_space(3.0);
                                ui.add(egui::Label::new(egui::RichText::new(parts.join(" · ")).font(pal.mono(10.8)).color(pal.muted)).wrap_mode(egui::TextWrapMode::Wrap));
                            }
                        }
                    });
                });
            }
        }
        let _ = msg_id;
    }

    fn render_blocks(
        &mut self,
        ui: &mut Ui,
        idx: usize,
        show_thinking: bool,
        _show_time: bool,
        expand_tools: bool,
        streaming: bool,
    ) {
        let pal = self.pal;
        let lang = self.lang;
        let blocks_len = self.chat.messages[idx].blocks.len();
        let mut img_cache = std::mem::take(&mut self.image_cache);
        for bi in 0..blocks_len {
            // Clone the block snapshot so UI closures never hold a borrow of self.chat.
            let block = self.chat.messages[idx].blocks[bi].clone();
            match block {
                protocol::Block::Text(text) => {
                    if text.is_empty() {
                        continue;
                    }
                    markdown::render(ui, &text);
                }
                protocol::Block::Image { mime, data } => {
                    crate::extras::image_thumb(ui, &mut img_cache, &pal, &data, &mime);
                    ui.add_space(4.0);
                }
                protocol::Block::Thinking { text, mut open, redacted } => {
                    if !show_thinking || text.trim().is_empty() {
                        continue;
                    }
                    let header = if streaming && !open {
                        tr(lang, "Thinking…", "思考中…", "思考中…")
                    } else {
                        tr(lang, "Thought", "思考过程", "思考過程")
                    };
                    let header_w = ui.available_width().min(MAX_W);
                    let inner_w = (header_w - 24.0).max(160.0);
                    egui::Frame::new()
                        .fill(alpha(pal.surface, 185))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(11))
                        .inner_margin(Margin::symmetric(12, 8))
                        .show(ui, |ui| {
                            ui.set_width(inner_w);
                            let resp = ui
                                .horizontal(|ui| {
                                    widgets::icon(ui, Icon::Brain, 14.0, pal.accent2);
                                    ui.add_space(3.0);
                                    ui.add(egui::Label::new(egui::RichText::new(header).size(12.0).color(pal.text2)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        widgets::icon(ui, if open { Icon::ChevronDown } else { Icon::ChevronRight }, 14.0, pal.muted);
                                    });
                                })
                                .response
                                .interact(Sense::click());
                            if resp.clicked() {
                                open = !open;
                            }
                            if open {
                                ui.add_space(4.0);
                                let color = if redacted { pal.muted } else { pal.muted };
                                ui.add(egui::Label::new(egui::RichText::new(&text).size(12.2).color(color)).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                            }
                        });
                    if ui.ctx().input(|i| i.pointer.any_click()) {
                        // no-op: click handled via response above
                    }
                    if open != matches!(&self.chat.messages[idx].blocks[bi], protocol::Block::Thinking { open: true, .. }) {
                        if let protocol::Block::Thinking { open: o, .. } = &mut self.chat.messages[idx].blocks[bi] {
                            *o = open;
                        }
                    }
                    ui.add_space(3.0);
                }
                protocol::Block::Tool(mut t) => {
                    if expand_tools && !t.open && !t.result_text.as_ref().map(|s| s.is_empty()).unwrap_or(true) && t.status == ToolStatus::Done {
                        // cfg.expand_tools only affects default initial state for newly seen tools;
                        // user toggles are respected by `t.open`.
                    }
                    let toggled = self.render_tool_card(ui, &mut t);
                    if let Some(m) = self.chat.messages.get_mut(idx) {
                        if let Some(protocol::Block::Tool(orig)) = m.blocks.get_mut(bi) {
                            orig.open = t.open;
                            let _ = toggled;
                        }
                    }
                    ui.add_space(4.0);
                }
            }
        }
        self.image_cache = img_cache;
        if streaming {
            let pal = self.pal;
            ui.horizontal(|ui| {
                widgets::spinner(ui, 13.0);
                ui.add_space(2.0);
                ui.add(egui::Label::new(egui::RichText::new(tr(lang, "omp is working…", "omp 正在处理…", "omp 正在處理…")).size(11.2).color(pal.muted)));
            });
        }
    }

    fn render_tool_card(&mut self, ui: &mut Ui, t: &mut ToolBlock) -> bool {
        let pal = self.pal;
        let lang = self.lang;
        let width = ui.available_width().min(MAX_W);
        let status_color = match t.status {
            ToolStatus::Done => pal.green,
            ToolStatus::Running => pal.amber,
            ToolStatus::Error => pal.red,
            ToolStatus::Pending => pal.muted,
        };
        let icon = match protocol::tool_icon_hint(&t.name) {
            "search" => Icon::Search,
            "edit" => Icon::Edit,
            "terminal" => Icon::Command,
            "plan" => Icon::Plan,
            "sparkles" => Icon::Models,
            _ => Icon::Settings,
        };
        let summary = tool_summary(&t.name, &t.args_text);
        let mut clicked = false;
        ui.horizontal(|ui| {
            let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 44.0), Sense::click());
            let hover = ui.ctx().animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
            ui.painter().rect_filled(rect, CornerRadius::same(12), if hover > 0.0 { Color32::from_rgb(20, 18, 32) } else { alpha(pal.surface, 205) });
            ui.painter().rect_stroke(rect, CornerRadius::same(12), Stroke::new(1.0, if t.open { alpha(pal.accent, 95) } else { pal.line }), egui::StrokeKind::Inside);
            let icon_bg = Rect::from_min_size(Pos2::new(rect.left() + 11.0, rect.center().y - 12.5), Vec2::splat(25.0));
            ui.painter().rect_filled(icon_bg, CornerRadius::same(7), alpha(pal.surface3, 220));
            paint_icon(ui.painter(), icon_bg.shrink(6.5), icon, pal.accent2);
            let ng = ui.painter().layout_no_wrap(t.name.clone(), pal.mono(12.4), pal.text);
            ui.painter().galley(Pos2::new(icon_bg.right() + 10.0, rect.center().y - ng.size().y / 2.0), ng, pal.text);
            let name_w = ui.fonts_mut(|f| f.layout_no_wrap(t.name.clone(), pal.mono(12.4), pal.text).size().x);
            let sx = rect.left() + 58.0 + name_w + 10.0;
            let max_sx = rect.right() - 128.0;
            if sx + 24.0 < max_sx {
                let summary_clip = ellipsize_width(ui.painter(), &summary, FontId::new(12.0, egui::FontFamily::Proportional), pal.muted, max_sx - sx);
                let sg = ui.painter().layout_no_wrap(summary_clip, FontId::new(12.0, egui::FontFamily::Proportional), pal.muted);
                ui.painter().galley(Pos2::new(sx, rect.center().y - sg.size().y / 2.0), sg, pal.muted);
            }
            // status pill
            let label = match t.status {
                ToolStatus::Running => tr(lang, "Running", "运行中", "執行中"),
                ToolStatus::Done => tr(lang, "Done", "完成", "完成"),
                ToolStatus::Error => tr(lang, "Error", "失败", "失敗"),
                ToolStatus::Pending => tr(lang, "Queued", "排队中", "排隊中"),
            };
            let fg = ui.painter().layout_no_wrap(label.into(), FontId::new(10.4, egui::FontFamily::Proportional), status_color);
            let pw = fg.size().x + 16.0;
            let pr = Rect::from_min_size(Pos2::new(rect.right() - pw - 34.0, rect.center().y - 10.0), Vec2::new(pw, 20.0));
            ui.painter().rect_filled(pr, CornerRadius::same(7), alpha(status_color, 22));
            ui.painter().rect_stroke(pr, CornerRadius::same(7), Stroke::new(1.0, alpha(status_color, 65)), egui::StrokeKind::Inside);
            ui.painter().galley(Pos2::new(pr.center().x - fg.size().x / 2.0, pr.center().y - fg.size().y / 2.0), fg, status_color);
            paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.right() - 24.0, rect.center().y - 6.0), Vec2::splat(12.0)), if t.open { Icon::ChevronDown } else { Icon::ChevronRight }, pal.muted);
            if response.clicked() {
                t.open = !t.open;
                clicked = true;
            }
            if response.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
        });
        if t.open {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 0.0;
                let avail = ui.available_width().min(MAX_W);
                let body_w = (avail - 32.0).max(160.0);
                ui.add_space(8.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(11, 10, 19))
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(11))
                    .inner_margin(Margin::symmetric(12, 10))
                    .show(ui, |ui| {
                        ui.set_width(body_w);
                        if !t.args_text.trim().is_empty() {
                            widgets::eyebrow(ui, tr(lang, "INPUT", "输入", "輸入"), pal.dim);
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(egui::RichText::new(t.args_text.clone()).font(pal.mono(11.9)).color(pal.text2)).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                        }
                        let output = t.output();
                        if !output.trim().is_empty() {
                            if !t.args_text.trim().is_empty() {
                                ui.add_space(10.0);
                            }
                            widgets::eyebrow(
                                ui,
                                if t.is_error {
                                    tr(lang, "ERROR", "错误", "錯誤")
                                } else {
                                    tr(lang, "OUTPUT", "输出", "輸出")
                                },
                                if t.is_error { pal.red } else { pal.dim },
                            );
                            ui.add_space(4.0);
                            if output.lines().count() <= 24 {
                                markdown::render(ui, &output);
                            } else {
                                ui.add(egui::Label::new(egui::RichText::new(output.clone()).font(pal.mono(11.8)).color(if t.is_error { pal.red } else { pal.text2 })).wrap_mode(egui::TextWrapMode::Wrap).selectable(true));
                            }
                        } else if t.status == ToolStatus::Running {
                            ui.add_space(5.0);
                            ui.horizontal(|ui| {
                                widgets::spinner(ui, 12.0);
                                ui.add(egui::Label::new(egui::RichText::new(tr(lang, "Waiting for output…", "等待输出…", "等待輸出…")).size(11.0).color(pal.muted)));
                            });
                        }
                    });
            });
            ui.add_space(2.0);
        }
        clicked
    }

    fn render_welcome(&mut self, ui: &mut Ui) {
        let pal = self.pal;
        let lang = self.lang;
        let mut send_prompt: Option<String> = None;
        let avail_h = ui.available_height();
        let compact = avail_h > 0.0 && avail_h < 560.0;
        ScrollArea::vertical().id_salt("nyx-welcome").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(if compact { 10.0 } else { 46.0 });
            ui.vertical_centered(|ui| {
                let w = (ui.available_width() - 32.0).max(320.0).min(MAX_W);
                ui.allocate_ui_with_layout(Vec2::new(w, 0.0), Layout::top_down(Align::Min), |ui| {
                    ui.set_width(w);
                    // Eyebrow with dash
                    ui.horizontal(|ui| {
                        let (r, _) = ui.allocate_exact_size(Vec2::new(28.0, 12.0), Sense::hover());
                        ui.painter().line_segment([Pos2::new(r.left(), r.center().y), Pos2::new(r.right(), r.center().y)], Stroke::new(1.0, pal.accent2));
                        ui.add_space(4.0);
                        widgets::eyebrow(ui, tr(lang, "NYX  /  OH-MY-PI CLIENT", "NYX  /  OH-MY-PI 客户端", "NYX  /  OH-MY-PI 用戶端"), pal.muted);
                    });
                    ui.add_space(if compact { 2.0 } else { 8.0 });
                    let scale = self.cfg.font_scale.clamp(0.85, 1.25);
                    let title_px = if compact { 38.0 } else { 56.0 } * scale;
                    ui.add(egui::Label::new(egui::RichText::new(tr(lang, "For the late shift,", "夜深了，", "夜深了，")).font(pal.display(title_px)).color(pal.text)));
                    ui.add_space(if compact { -6.0 } else { -9.0 });
                    ui.add(egui::Label::new(egui::RichText::new(tr(lang, "omp in full view.", "omp 尽在眼前。", "omp 盡在眼前。")).font(pal.display(title_px)).color(pal.accent2)));
                    ui.add_space(if compact { 8.0 } else { 18.0 });
                    widgets::paragraph(
                        ui,
                        tr(
                            lang,
                            "Every omp capability, moved out of the terminal. Pick a workspace, choose a model, and let the agent work — approvals, tools, and sessions stay in reach.",
                            "把 omp 的全部能力从终端里带出来。选择工作区与模型，让智能体开始工作——审批、工具调用与会话始终触手可及。",
                            "把 omp 的全部能力從終端裡帶出來。選擇工作區與模型，讓智慧體開始工作——核准、工具呼叫與工作階段始終觸手可及。",
                        ),
                        if compact { 12.4 } else { 14.8 },
                        pal.text2,
                        720.0,
                    );
                    ui.add_space(if compact { 8.0 } else { 14.0 });
                    ui.horizontal_wrapped(|ui| {
                        let model = self.chat.model.as_ref().map(|m| m.label()).unwrap_or_else(|| tr(lang, "No model", "无模型", "無模型").into());
                        let provider = self.chat.model.as_ref().map(|m| m.provider.as_str()).unwrap_or("");
                        hero_chip(ui, &pal, widgets::provider_icon(provider), &model, pal.accent2);
                        hero_chip(ui, &pal, Icon::Shield, approval_label(lang, &self.approval_mode), pal.muted);
                        let folder = self.session_cwd.file_name().and_then(|s| s.to_str()).unwrap_or("workspace");
                        hero_chip(ui, &pal, Icon::Folder, folder, pal.muted);
                    });
                    ui.add_space(if compact { 10.0 } else { 22.0 });
                    let gap = 12.0;
                    let card_w = (w - gap) / 2.0;
                    let suggestions = [
                        (Icon::File, tr(lang, "Explain this codebase", "解释这个代码库", "解釋這個程式庫"), "Explain this codebase. Start with the architecture, then point me at the most important files."),
                        (Icon::Plan, tr(lang, "Plan a refactor", "规划一次重构", "規劃一次重構"), "/plan Design a focused refactor plan for this project."),
                        (Icon::Search, tr(lang, "Find a failing test", "找出失败的测试", "找出失敗的測試"), "Find failing tests and suggest the smallest safe fix."),
                        (Icon::Shield, tr(lang, "Review my changes", "审查我的改动", "審查我的改動"), "Review my uncommitted changes and flag real risks."),
                    ];
                    ui.horizontal(|ui| {
                        if suggestion_card(ui, &pal, card_w, suggestions[0].0, suggestions[0].1).clicked() {
                            send_prompt = Some(suggestions[0].2.to_string());
                        }
                        ui.add_space(gap);
                        if suggestion_card(ui, &pal, card_w, suggestions[1].0, suggestions[1].1).clicked() {
                            send_prompt = Some(suggestions[1].2.to_string());
                        }
                    });
                    ui.add_space(if compact { 6.0 } else { 10.0 });
                    ui.horizontal(|ui| {
                        if suggestion_card(ui, &pal, card_w, suggestions[2].0, suggestions[2].1).clicked() {
                            send_prompt = Some(suggestions[2].2.to_string());
                        }
                        ui.add_space(gap);
                        if suggestion_card(ui, &pal, card_w, suggestions[3].0, suggestions[3].1).clicked() {
                            send_prompt = Some(suggestions[3].2.to_string());
                        }
                    });
                    ui.add_space(if compact { 8.0 } else { 18.0 });
                    ui.horizontal(|ui| {
                        widgets::kbd(ui, &format!("{} K", crate::i18n::mod_symbol()));
                        ui.add(egui::Label::new(egui::RichText::new(tr(lang, "Command palette", "命令面板", "命令面板")).size(11.0).color(pal.muted)));
                        ui.add_space(10.0);
                        ui.add(egui::Label::new(egui::RichText::new(tr(lang, "Press Enter to send · Shift+Enter for a new line", "Enter 发送 · Shift+Enter 换行", "Enter 傳送 · Shift+Enter 換行")).size(11.0).color(pal.muted)));
                    });
                    ui.add_space(if compact { 8.0 } else { 14.0 });
                });
            });
        });
        if let Some(prompt) = send_prompt {
            self.composer = prompt;
            self.slash_dismissed = false;
            self.send_current(ui.ctx());
        }
    }

    fn render_composer(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        let model_info = self.chat.model.as_ref().map(|m| {
            (widgets::provider_icon(&m.provider), m.label())
        });
        let context_ratio = self.chat.context_ratio();
        let context_window = self.chat.resolved_context_window();
        let context_tokens = self.chat.context_tokens;
        let session_tokens = self.chat.session_tokens();
        let session_cost = self.chat.session_cost();
        let session_tool_calls = self.chat.session_tool_calls();
        let last_cache_rate = self.chat.last_reply_cache_rate();
        let context_data = ContextTooltipData {
            pct: context_ratio.map(|r| (r * 100.0).round()),
            tokens: context_tokens,
            window: context_window,
            prompt_tokens: session_tokens.map(|(i, _)| i),
            output_tokens: session_tokens.map(|(_, o)| o),
            cache_rate: last_cache_rate,
            cost: session_cost,
            tool_calls: session_tool_calls,
        };
        let context_meter = context_ratio.map(|r| {
            let pct = r * 100.0;
            let color = if pct >= 90.0 { pal.red } else if pct >= 50.0 { pal.amber } else { pal.accent };
            (r, color)
        });
        // Draw subtle top gradient line for separation? Let background show through.
        let full_w = ui.available_width();
        let content_w = full_w.min(MAX_W);
        ui.allocate_ui_with_layout(Vec2::new(full_w, 0.0), Layout::top_down(Align::Center), |ui| {
            ui.set_width(full_w);
            ui.allocate_ui_with_layout(Vec2::new(content_w, 0.0), Layout::top_down(Align::Min), |ui| {
                ui.set_width(content_w);

                // Goal bar
                if let Some(goal) = self.chat.goal.clone() {
                    let objective = goal_objective(&goal);
                    let paused = goal.get("status").and_then(Value::as_str) == Some("paused")
                        || goal.get("paused").and_then(Value::as_bool).unwrap_or(false);
                    egui::Frame::new()
                        .fill(alpha(pal.accent, 15))
                        .stroke(Stroke::new(1.0, alpha(pal.accent, 70)))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::symmetric(12, 7))
                        .show(ui, |ui| {
                            ui.set_width(content_w - 28.0);
                            ui.horizontal(|ui| {
                                paint_icon(ui.painter(), Rect::from_min_size(ui.cursor().min, Vec2::splat(14.0)), Icon::Target, pal.accent2);
                                ui.add_space(18.0);
                                let label = if paused {
                                    tr(lang, "Goal · paused", "目标 · 已暂停", "目標 · 已暫停")
                                } else {
                                    tr(lang, "Active goal", "当前目标", "目前目標")
                                };
                                let goal_text_w = (ui.available_width() - 180.0).max(80.0);
                                ui.allocate_ui_with_layout(
                                    Vec2::new(goal_text_w, 0.0),
                                    Layout::left_to_right(Align::Center),
                                    |ui| {
                                        ui.set_width(goal_text_w);
                                        ui.add(
                                            egui::Label::new(
                                                egui::RichText::new(format!("{label}: {objective}"))
                                                    .size(12.0)
                                                    .color(pal.text2),
                                            )
                                            .truncate(),
                                        );
                                    },
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if button(ui, tr(lang, "Drop", "移除", "移除"), ButtonKind::Ghost, true).clicked() {
                                        self.send_rpc(ctx, json!({"type": "goal", "op": "drop"}), RpcKind::Goal, 20000);
                                    }
                                    if button(ui, if paused { tr(lang, "Resume", "继续", "繼續") } else { tr(lang, "Pause", "暂停", "暫停") }, ButtonKind::Ghost, true).clicked() {
                                        self.send_rpc(ctx, json!({"type": "goal", "op": if paused { "resume" } else { "pause" }}), RpcKind::Goal, 20000);
                                    }
                                });
                            });
                        });
                    ui.add_space(6.0);
                }

                // Queued messages
                let steering = self.chat.queued_steering.clone();
                let follow = self.chat.queued_follow.clone();
                let live_steered = self.chat.live_steered.min(steering.len());
                if !steering.is_empty() || !follow.is_empty() {
                    let mut remove: Option<(String, String)> = None;
                    let mut promote: Option<String> = None;
                    ui.horizontal_wrapped(|ui| {
                        if !steering.is_empty() {
                            ui.add(egui::Label::new(egui::RichText::new(tr(lang, "Steer", "引导", "引導")).size(10.5).color(pal.muted)));
                        }
                        for (idx, msg) in steering.iter().enumerate() {
                            // Leading entries are already live-steered; omp rejects queue edits for them.
                            let taken = idx < live_steered;
                            let resp = queued_chip(ui, &pal, msg, if taken { pal.dim } else { pal.accent2 });
                            if !taken {
                                if resp.clicked() {
                                    remove = Some((msg.clone(), "steering".into()));
                                } else if resp.secondary_clicked() {
                                    promote = Some(msg.clone());
                                }
                            }
                        }
                        if !follow.is_empty() {
                            ui.add(egui::Label::new(egui::RichText::new(tr(lang, "Follow up", "后续", "後續")).size(10.5).color(pal.muted)));
                        }
                        for msg in &follow {
                            let resp = queued_chip(ui, &pal, msg, pal.blue);
                            if resp.clicked() {
                                remove = Some((msg.clone(), "followUp".into()));
                            } else if resp.secondary_clicked() {
                                promote = Some(msg.clone());
                            }
                        }
                    });
                    if let Some((message, queue)) = remove {
                        self.send_rpc(
                            ctx,
                            json!({"type": "remove_queued_message", "message": message, "queue": queue}),
                            RpcKind::Generic,
                            15000,
                        );
                    } else if let Some(message) = promote {
                        self.send_rpc(
                            ctx,
                            json!({"type": "promote_queued_message", "message": message}),
                            RpcKind::Generic,
                            15000,
                        );
                    }
                    ui.add_space(6.0);
                }

                // Slash palette (rendered directly above the composer)
                if self.slash_open() {
                    let items = self.slash_items();
                    if !items.is_empty() {
                        let idx = self.slash_index.min(items.len().saturating_sub(1));
                        let mut pick: Option<String> = None;
                        egui::Frame::new()
                            .fill(Color32::from_rgb(13, 12, 21))
                            .stroke(Stroke::new(1.0, pal.line_strong))
                            .corner_radius(CornerRadius::same(13))
                            .inner_margin(Margin::same(6))
                            .show(ui, |ui| {
                                ui.set_width(content_w - 12.0);
                                ui.horizontal(|ui| {
                                    widgets::eyebrow(ui, tr(lang, "COMMANDS", "命令", "命令"), pal.dim);
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.add(egui::Label::new(egui::RichText::new("↑↓ · Tab · Enter · Esc").font(pal.mono(10.0)).color(pal.dim)));
                                    });
                                });
                                ui.add_space(3.0);
                                ScrollArea::vertical()
                                    .id_salt("nyx-slash-palette")
                                    .max_height(306.0)
                                    .auto_shrink([false, false])
                                    .show(ui, |ui| {
                                        for (i, (name, desc, source)) in items.iter().enumerate() {
                                            let resp = slash_row(ui, &pal, name, desc, source, i == idx, content_w - 12.0);
                                            if i == idx {
                                                ui.scroll_to_rect(resp.rect, Some(Align::Center));
                                            }
                                            if resp.clicked() {
                                                pick = Some(name.clone());
                                            }
                                        }
                                    });
                            });
                        if let Some(name) = pick {
                            self.composer = format!("/{name} ");
                            self.slash_index = 0;
                            self.focus_composer = true;
                            self.slash_dismissed = false;
                        }
                        ui.add_space(6.0);
                    }
                }

                // Attachment chips
                if !self.attachments.is_empty() {
                    let mut remove: Option<usize> = None;
                    ui.horizontal_wrapped(|ui| {
                        for (i, a) in self.attachments.iter().enumerate() {
                            if attachment_chip(ui, &pal, &a.name).clicked() {
                                remove = Some(i);
                            }
                        }
                    });
                    if let Some(i) = remove {
                        if i < self.attachments.len() {
                            self.attachments.remove(i);
                        }
                    }
                    ui.add_space(6.0);
                }

                self.render_extension_widgets(ui, true);
                self.render_dictation_strip(ui);
                self.render_live_strip(ui, ctx);

                // Main composer frame
                let focus_t = ctx.animate_bool_with_time(Id::unique("nyx-composer-focus"), self.composer_focused, 0.14);
                let border = blend(pal.line_strong, alpha(pal.accent, 190), focus_t);
                let frame_resp = egui::Frame::new()
                    .fill(Color32::from_rgb(17, 16, 27))
                    .stroke(Stroke::new(1.0, border))
                    .corner_radius(CornerRadius::same(18))
                    .inner_margin(Margin::symmetric(12, 8))
                    .show(ui, |ui| {
                        ui.set_width(content_w - 28.0);
                        // top chip row (compact so it stays on one line at typical widths)
                        let mut toggle_queue = false;
                        ui.scope(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        ui.horizontal_wrapped(|ui| {
                            let offline = self.session.is_none() || self.chat.closed;
                            let model_active = self.popover.as_ref().map(|p| p.kind == PopoverKind::Model).unwrap_or(false);
                            let model_resp = if let Some((icon, label)) = &model_info {
                                let resp = if let Some(meter) = context_meter {
                                    widgets::chip_compact_meter(ui, *icon, label, model_active, true, !offline && !self.starting, meter)
                                } else {
                                    widgets::chip_compact(ui, *icon, label, model_active, true, !offline && !self.starting, "")
                                };
                                resp.on_hover_ui(|ui| {
                                    context_tooltip_ui(ui, &pal, lang, &context_data);
                                })
                            } else {
                                let label = tr(lang, "No model", "无模型", "無模型");
                                widgets::chip_compact(ui, Icon::Models, label, model_active, true, !offline && !self.starting, tr(lang, "Model", "模型", "模型"))
                            };
                            if model_resp.clicked() {
                                self.open_popover_from_response(PopoverKind::Model, model_resp.rect, ctx);
                            }
                            let level = if self.chat.configured_thinking.is_empty() { "inherit".to_string() } else { self.chat.configured_thinking.clone() };
                            let thinking_lbl = thinking_label(lang, &level);
                            let thinking_active = level != "off" && level != "inherit";
                            let thinking_resp = widgets::chip_compact(ui, Icon::Brain, thinking_lbl, thinking_active, true, !offline, tr(lang, "Thinking level", "推理强度", "推理強度"));
                            if thinking_resp.clicked() {
                                self.open_popover_from_response(PopoverKind::Thinking, thinking_resp.rect, ctx);
                            }
                            let appr_lbl = match self.approval_mode.as_str() {
                                "always-ask-cached" => tr(lang, "Ask once", "询问一次", "詢問一次"),
                                "write" | "auto-edit" => tr(lang, "Auto edits", "自动编辑", "自動編輯"),
                                "yolo" => "YOLO",
                                _ => tr(lang, "Always ask", "每次询问", "每次詢問"),
                            };
                            let appr_resp = widgets::chip_compact(ui, Icon::Shield, appr_lbl, self.approval_mode != "always-ask", true, !offline, approval_label(lang, &self.approval_mode));
                            if appr_resp.clicked() {
                                self.open_popover_from_response(PopoverKind::Approval, appr_resp.rect, ctx);
                            }
                            let fast_on = self.chat.fast_enabled || self.chat.fast_active;
                            let fast_disabled = offline || self.chat.fast_supported == Some(false);
                            let fast_tip = if self.chat.fast_supported == Some(false) {
                                tr(lang, "Fast mode is not supported by this model", "当前模型不支持快速模式", "目前模型不支援快速模式")
                            } else {
                                tr(lang, "Priority processing when supported", "在支持时启用优先处理", "在支援時啟用優先處理")
                            };
                            let fast_resp = widgets::chip_compact(ui, Icon::Bolt, tr(lang, "Fast", "快速", "快速"), fast_on, false, !fast_disabled, fast_tip);
                            if fast_resp.clicked() {
                                let want = !fast_on;
                                self.send_rpc(ctx, json!({"type": "set_fast_mode", "enabled": want}), RpcKind::SetFast { enabled: want }, 20000);
                            }
                            let plan_on = self.chat.plan_mode;
                            let plan_disabled = offline || self.chat.streaming;
                            let plan_tip = tr(
                                lang,
                                "omp's RPC mode does not expose plan mode — use the omp terminal UI or --plan-yolo",
                                "omp 的 RPC 模式未提供计划模式——请在 omp 终端界面使用，或使用 --plan-yolo",
                                "omp 的 RPC 模式未提供計畫模式——請在 omp 終端介面使用，或使用 --plan-yolo",
                            );
                            if widgets::chip_compact(ui, Icon::Plan, tr(lang, "Plan", "计划", "計畫"), plan_on, false, !plan_disabled, plan_tip).clicked() {
                                self.toast(plan_tip, ToastKind::Warning);
                            }
                            let has_goal = self.chat.goal.is_some();
                            let goal_lbl = if let Some(g) = &self.chat.goal {
                                let paused = g.get("status").and_then(Value::as_str) == Some("paused")
                                    || g.get("paused").and_then(Value::as_bool).unwrap_or(false);
                                if paused {
                                    tr(lang, "Goal paused", "目标暂停", "目標暫停")
                                } else {
                                    tr(lang, "Goal", "目标", "目標")
                                }
                            } else {
                                tr(lang, "Goal", "目标", "目標")
                            };
                            let goal_resp = widgets::chip_compact(ui, Icon::Target, goal_lbl, has_goal, true, !offline, tr(lang, "Goal", "目标", "目標"));
                            if goal_resp.clicked() {
                                self.open_popover_from_response(PopoverKind::Goal, goal_resp.rect, ctx);
                            }
                            let ql = if self.cfg.queue_mode == "follow-up" {
                                tr(lang, "Follow up", "后续", "後續")
                            } else {
                                tr(lang, "Steer", "引导", "引導")
                            };
                            if widgets::chip_compact(ui, Icon::ArrowDown, ql, false, false, true, tr(lang, "How messages are queued while omp is busy", "omp 忙碌时的排队方式", "omp 忙碌時的排隊方式")).clicked() {
                                toggle_queue = true;
                            }
                        });
                        if toggle_queue {
                            self.cfg.queue_mode = if self.cfg.queue_mode == "follow-up" { "steer".into() } else { "follow-up".into() };
                            self.save_cfg();
                        }
                        });
                        ui.add_space(2.0);

                        // Input + smooth caret
                        self.render_composer_input(ui, ctx, content_w - 28.0);

                        // bottom row
                        ui.horizontal(|ui| {
                            let can_attach = self.session.is_some() && !self.chat.closed;
                            if icon_button(ui, Icon::Paperclip, false, can_attach, tr(lang, "Attach image", "添加图片", "附加圖片")).clicked() {
                                self.open_file_picker(PickerMode::Attach, self.session_cwd.clone());
                            }
                            if icon_button(ui, Icon::File, false, can_attach, tr(lang, "Mention a file (@)", "提及文件（@）", "提及檔案（@）")).clicked() {
                                self.open_file_picker(PickerMode::Mention, self.session_cwd.clone());
                            }
                            let dictation_available = self.settings.omp_all
                                .get("stt.enabled")
                                .and_then(|v| v.get("value"))
                                .and_then(Value::as_bool)
                                .unwrap_or(self.chat.dictation_available);
                            let dict_tip = if dictation_available {
                                if self.dictation.active {
                                    tr(lang, "Stop dictation", "停止听写", "停止聽寫")
                                } else {
                                    tr(lang, "Start dictation (stt.enabled)", "开始听写（stt.enabled）", "開始聽寫（stt.enabled）")
                                }
                            } else {
                                tr(lang, "Enable stt.enabled in omp settings to dictate", "在 omp 设置中启用 stt.enabled 以使用听写", "在 omp 設定中啟用 stt.enabled 以使用聽寫")
                            };
                            if icon_button(ui, Icon::Mic, self.dictation.active, can_attach && dictation_available && !self.live.active, dict_tip).clicked() {
                                self.toggle_dictation(ctx);
                            }
                            let live_on = self.live.active || self.live.starting;
                            let live_tip = if live_on {
                                tr(lang, "Stop live voice", "停止实时语音", "停止即時語音")
                            } else {
                                tr(lang, "Start live voice", "开始实时语音", "開始即時語音")
                            };
                            if icon_button(ui, Icon::Broadcast, live_on, can_attach, live_tip).clicked() {
                                self.toggle_live(ctx);
                            }
                            let hint = if self.cfg.send_key == "mod-enter" {
                                tr(lang, "Ctrl+Enter sends · Enter newline", "Ctrl+Enter 发送 · Enter 换行", "Ctrl+Enter 傳送 · Enter 換行")
                            } else {
                                tr(lang, "Enter sends · Shift+Enter newline", "Enter 发送 · Shift+Enter 换行", "Enter 傳送 · Shift+Enter 換行")
                            };
                            ui.add(egui::Label::new(egui::RichText::new(hint).size(11.4).color(pal.dim)));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let has_text = !self.composer.trim().is_empty() || !self.attachments.is_empty();
                                let enabled = has_text && self.session.is_some() && !self.chat.closed;
                                if circle_send(ui, &pal, enabled, ctx).clicked() {
                                    self.send_current(ctx);
                                }
                                if self.chat.streaming || self.chat.bash_running {
                                    ui.add_space(2.0);
                                    if circle_stop(ui, &pal, ctx).clicked() {
                                        self.handle_abort(ctx);
                                    }
                                }
                            });
                        });
                    });
                let _ = frame_resp;
                self.render_extension_widgets(ui, false);
                ui.add_space(12.0);
            });
        });
    }

    fn render_extension_widgets(&self, ui: &mut Ui, above: bool) {
        let pal = self.pal;
        for widget in self.extension_widgets.iter().filter(|w| w.above_editor == above) {
            egui::Frame::new()
                .fill(alpha(pal.surface, 210))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(10, 5))
                .show(ui, |ui| {
                    ui.set_width((ui.available_width() - 20.0).max(120.0));
                    for line in &widget.lines {
                        ui.add(
                            egui::Label::new(RichText::new(line).font(pal.mono(11.0)).color(pal.text2))
                                .selectable(true),
                        );
                    }
                });
            ui.add_space(4.0);
        }
    }

    fn render_composer_input(&mut self, ui: &mut Ui, ctx: &egui::Context, width: f32) {
        let pal = self.pal;
        let lang = self.lang;
        let id = Id::unique("nyx-composer-input");
        let focused_before = ctx.memory(|m| m.has_focus(id));
        if self.focus_composer {
            ctx.memory_mut(|m| m.request_focus(id));
            self.focus_composer = false;
        }
        let slash_open = self.slash_open();
        let composer_chars = self.composer.chars().count();
        let ghost_ready = focused_before
            && !slash_open
            && !self.prediction.suffix.is_empty()
            && self.prediction.for_text == self.composer
            && self.composer_cursor >= composer_chars;
        let had_ghost = !self.prediction.suffix.is_empty() && self.prediction.for_text == self.composer;
        let ghost_feedback_text = self.prediction.for_text.clone();
        let ghost_feedback_suffix = self.prediction.suffix.clone();
        let mut accepted_ghost = false;
        let mut send_now = false;
        let mut pending_cursor: Option<usize> = None;

        if focused_before {
            // Pre-process keys before TextEdit so Enter/Tab can be repurposed.
            enum Act {
                Send,
                SlashUp,
                SlashDown,
                SlashPick,
                SlashEsc,
                Tab,
                AcceptPrediction,
            }
            let mut acts: Vec<Act> = Vec::new();
            ctx.input_mut(|i| {
                i.events.retain(|ev| {
                    if let egui::Event::Key { key, pressed: true, modifiers, .. } = ev {
                        match key {
                            Key::Escape if slash_open && !modifiers.command && !modifiers.ctrl => {
                                acts.push(Act::SlashEsc);
                                return false;
                            }
                            Key::ArrowUp if slash_open => {
                                acts.push(Act::SlashUp);
                                return false;
                            }
                            Key::ArrowDown if slash_open => {
                                acts.push(Act::SlashDown);
                                return false;
                            }
                            Key::Tab if slash_open && !modifiers.shift => {
                                acts.push(Act::SlashPick);
                                return false;
                            }
                            Key::Enter if slash_open && !modifiers.shift && !modifiers.alt => {
                                acts.push(Act::SlashPick);
                                return false;
                            }
                            Key::Tab if !slash_open && !modifiers.shift && !modifiers.ctrl && !modifiers.command && !modifiers.alt => {
                                acts.push(if ghost_ready { Act::AcceptPrediction } else { Act::Tab });
                                return false;
                            }
                            Key::Enter if !slash_open && !modifiers.alt => {
                                let should_send = if self.cfg.send_key == "mod-enter" {
                                    modifiers.command || modifiers.ctrl
                                } else {
                                    !modifiers.shift
                                };
                                if should_send {
                                    acts.push(Act::Send);
                                    return false;
                                }
                            }
                            _ => {}
                        }
                    }
                    true
                });
            });
            for act in acts {
                match act {
                    Act::SlashUp => {
                        let len = self.slash_items().len().max(1);
                        self.slash_index = (self.slash_index + len - 1) % len;
                    }
                    Act::SlashDown => {
                        let len = self.slash_items().len().max(1);
                        self.slash_index = (self.slash_index + 1) % len;
                    }
                    Act::SlashPick => {
                        let items = self.slash_items();
                        if let Some((name, _, _)) = items.get(self.slash_index.min(items.len().saturating_sub(1))) {
                            self.composer = format!("/{name} ");
                            self.slash_index = 0;
                            self.slash_dismissed = false;
                            pending_cursor = Some(self.composer.chars().count());
                        }
                    }
                    Act::SlashEsc => {
                        self.slash_dismissed = true;
                        self.slash_index = 0;
                    }
                    Act::AcceptPrediction => {
                        let suffix = self.prediction.suffix.clone();
                        if !suffix.is_empty() && self.prediction.for_text == self.composer {
                            let shown = self.prediction.for_text.clone();
                            let cursor = utf16_offset(&shown, shown.chars().count());
                            self.send_rpc(
                                ctx,
                                json!({
                                    "type": "predict_word_feedback",
                                    "text": shown,
                                    "cursor": cursor,
                                    "suggestion": suffix,
                                    "accepted": true
                                }),
                                RpcKind::Generic,
                                5000,
                            );
                            self.composer.push_str(&suffix);
                            pending_cursor = Some(self.composer.chars().count());
                            self.prediction.suffix.clear();
                            self.prediction.for_text.clear();
                            self.prediction.changed_at = None;
                            accepted_ghost = true;
                        }
                    }
                    Act::Tab => {
                        let chars: Vec<char> = self.composer.chars().collect();
                        let pos = self.composer_cursor.clamp(0, chars.len());
                        let byte_idx = self
                            .composer
                            .char_indices()
                            .nth(pos)
                            .map(|(b, _)| b)
                            .unwrap_or(self.composer.len());
                        self.composer.insert_str(byte_idx, "  ");
                        pending_cursor = Some(pos + 2);
                    }
                    Act::Send => {
                        send_now = true;
                    }
                }
            }
        }
        if let Some(pos) = pending_cursor {
            if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
                state.store(ctx, id);
            } else {
                let mut state = egui::text_edit::TextEditState::default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(pos))));
                TextEdit::store_state(ctx, id, state);
            }
            self.composer_cursor = pos;
        }

        let line_count = self.composer.matches('\n').count() + 1;
        let rows = line_count.clamp(1, 9);
        let hint = if self.starting {
            tr(lang, "Starting omp…", "正在启动 omp…", "正在啟動 omp…")
        } else {
            tr(lang, "Ask omp anything — / for commands, @ for files", "向 omp 提问——/ 命令，@ 文件", "向 omp 提問——/ 命令，@ 檔案")
        };
        let font = pal.body(15.2);
        let layout_ghost = if !slash_open
            && !self.prediction.suffix.is_empty()
            && self.prediction.for_text == self.composer
            && self.composer_cursor >= self.composer.chars().count()
        {
            self.prediction.suffix.clone()
        } else {
            String::new()
        };
        let text_font = font.clone();
        let text_color = pal.text;
        let ghost_color = pal.dim;
        let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
            let mut job = egui::text::LayoutJob::default();
            job.wrap.max_width = wrap_width;
            job.append(
                buf.as_str(),
                0.0,
                egui::text::TextFormat {
                    font_id: text_font.clone(),
                    color: text_color,
                    ..Default::default()
                },
            );
            if !layout_ghost.is_empty() {
                job.append(
                    &layout_ghost,
                    0.0,
                    egui::text::TextFormat {
                        font_id: text_font.clone(),
                        color: ghost_color,
                        ..Default::default()
                    },
                );
            }
            ui.fonts_mut(|f| f.layout_job(job))
        };
        // The composer draws its own eased caret; hide only the native cursor inside this scope.
        let output = ui
            .scope(|ui| {
                ui.visuals_mut().text_cursor.stroke = Stroke::NONE;
                ui.visuals_mut().text_cursor.blink = false;
                ui.visuals_mut().text_cursor.preview = false;
                TextEdit::multiline(&mut self.composer)
                    .id(id)
                    .frame(egui::Frame::NONE)
                    .margin(Margin::ZERO)
                    .desired_width(width)
                    .desired_rows(rows)
                    .align(egui::Align2::LEFT_CENTER)
                    .hint_text(RichText::new(hint).size(14.8).color(pal.dim))
                    .font(font)
                    .text_color(pal.text)
                    .layouter(&mut layouter)
                    .show(ui)
            })
            .inner;

        let focused = output.response.has_focus();
        self.composer_focused = focused;
        let composer_chars_now = self.composer.chars().count();
        if self.composer_cursor > composer_chars_now {
            self.composer_cursor = composer_chars_now;
        }
        if output.response.changed() {
            if had_ghost
                && !accepted_ghost
                && !ghost_feedback_suffix.is_empty()
                && self.prediction.for_text == ghost_feedback_text
                && self.composer != ghost_feedback_text
            {
                let cursor = utf16_offset(&ghost_feedback_text, ghost_feedback_text.chars().count());
                self.send_rpc(
                    ctx,
                    json!({
                        "type": "predict_word_feedback",
                        "text": ghost_feedback_text,
                        "cursor": cursor,
                        "suggestion": ghost_feedback_suffix,
                        "accepted": false
                    }),
                    RpcKind::Generic,
                    5000,
                );
                self.prediction.suffix.clear();
                self.prediction.for_text.clear();
            }
            self.prediction.changed_at = Some(Instant::now());
            self.slash_dismissed = false;
            self.slash_index = 0;
        }
        if let Some(range) = output.cursor_range {
            self.composer_cursor = usize::from(range.primary.index).min(composer_chars_now);
        }
        if !self.prediction.suffix.is_empty()
            && (self.composer != self.prediction.for_text || self.composer_cursor < composer_chars_now)
        {
            self.prediction.suffix.clear();
        }
        // Typing `@` at a word boundary opens the native mention picker instead of leaving a
        // dangling token in the prompt.
        if output.response.changed() && self.modal.is_none() && !self.chat.closed && self.session.is_some() {
            let chars: Vec<char> = self.composer.chars().collect();
            let pos = self.composer_cursor.min(chars.len());
            if pos > 0 && chars[pos - 1] == '@' && (pos == 1 || chars[pos - 2].is_whitespace()) {
                let mut next = chars;
                next.remove(pos - 1);
                self.composer = next.into_iter().collect();
                self.composer_cursor = pos - 1;
                self.open_file_picker(PickerMode::Mention, self.session_cwd.clone());
            }
        }
        // Clipboard image paste.
        let pasted_images = ctx.input(|i| {
            i.events.iter().any(|e| match e {
                egui::Event::Paste(text) => text.starts_with("data:image/"),
                _ => false,
            })
        });
        if pasted_images {
            // Data URLs from clipboard are not written to disk; keep a temp file so read_attachment
            // can normalize them without growing a second decoder.
            if let Some(url) = ctx.input(|i| {
                i.events.iter().find_map(|e| match e {
                    egui::Event::Paste(text) if text.starts_with("data:image/") => Some(text.clone()),
                    _ => None,
                })
            }) {
                if let Some((head, b64)) = url.split_once(',') {
                    let mime = head.trim_start_matches("data:").split(';').next().unwrap_or("image/png");
                    if self.attachments.len() < 4 {
                        self.attachments.push(Attachment {
                            name: format!("pasted-{}", self.attachments.len() + 1),
                            mime: mime.to_string(),
                            data: b64.to_string(),
                        });
                    } else {
                        self.toast(tr(lang, "At most 4 images per message", "每条消息最多 4 张图片", "每則訊息最多 4 張圖片"), ToastKind::Warning);
                    }
                }
            }
        }

        // Smooth caret overlay (native cursor is disabled in theme).
        if focused {
            let cursor = output
                .cursor_range
                .map(|r| r.primary)
                .unwrap_or_else(|| egui::text::CCursor::new(self.composer.chars().count()));
            let has_selection = output
                .cursor_range
                .map(|r| r.primary != r.secondary)
                .unwrap_or(false);
            if !has_selection {
                let caret_rect = output.galley.pos_from_cursor(cursor);
                let target = Pos2::new(output.galley_pos.x + caret_rect.left(), output.galley_pos.y + caret_rect.top());
                let h = caret_rect.height().max(18.0);
                let now = self.now;
                if !self.caret.init {
                    self.caret.from = target;
                    self.caret.to = target;
                    self.caret.start = now;
                    self.caret.height = h;
                    self.caret.init = true;
                } else if self.caret.to.distance(target) > 0.4 || (self.caret.height - h).abs() > 0.5 {
                    self.caret.from = self.caret.pos(now);
                    self.caret.to = target;
                    self.caret.start = now;
                    self.caret.height = h;
                }
                let pos = self.caret.pos(now);
                let painter = ui.painter().with_clip_rect(output.text_clip_rect.expand(2.0));
                let glow = Rect::from_min_size(pos, Vec2::new(3.0, h));
                painter.rect_filled(glow, CornerRadius::same(2), alpha(pal.accent, 56));
                let bar = Rect::from_min_size(pos + Vec2::new(0.5, 1.0), Vec2::new(2.0, (h - 2.0).max(4.0)));
                painter.rect_filled(bar, CornerRadius::same(1), pal.accent2);
                if self.caret.settle(now) {
                    ctx.request_repaint();
                }
            }
        } else {
            self.caret.init = false;
        }

        if send_now {
            self.send_current(ctx);
        }
        self.maybe_request_prediction(ctx);
    }

    fn maybe_request_prediction(&mut self, ctx: &egui::Context) {
        if !self.defaults.predictions
            || self.session.is_none()
            || self.chat.closed
            || self.chat.streaming
            || self.starting
            || self.modal.is_some()
        {
            self.prediction.suffix.clear();
            self.prediction.changed_at = None;
            return;
        }
        let Some(since) = self.prediction.changed_at else {
            return;
        };
        let wait = Duration::from_millis(420);
        if let Some(remaining) = wait.checked_sub(since.elapsed()) {
            ctx.request_repaint_after(remaining);
            return;
        }
        if self.prediction.in_flight {
            return;
        }
        let text = self.composer.clone();
        let chars = text.chars().count();
        if text.trim().is_empty()
            || text.starts_with('/')
            || self.composer_cursor < chars
            || self.slash_open()
        {
            self.prediction.changed_at = None;
            return;
        }
        if self.prediction.for_text == text && !self.prediction.suffix.is_empty() {
            self.prediction.changed_at = None;
            return;
        }
        self.prediction.changed_at = None;
        self.prediction.for_text = text.clone();
        self.prediction.suffix.clear();
        self.prediction.token += 1;
        let token = self.prediction.token;
        self.prediction.in_flight = true;
        if !self.send_rpc(
            ctx,
            json!({"type": "predict_word", "text": text, "cursor": utf16_offset(&text, chars)}),
            RpcKind::Prediction { token },
            155000,
        ) {
            self.prediction.in_flight = false;
        }
    }

}

fn utf16_offset(text: &str, char_idx: usize) -> usize {
    let byte_idx = text
        .char_indices()
        .nth(char_idx)
        .map(|(b, _)| b)
        .unwrap_or(text.len());
    text[..byte_idx].encode_utf16().count()
}

fn load_logo_texture(ctx: &egui::Context) -> Option<egui::TextureHandle> {
    let bytes = include_bytes!("../assets/icon.png");
    let img = image::load_from_memory(bytes).ok()?;
    let img = img.resize(128, 128, image::imageops::FilterType::Lanczos3).to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color = egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    Some(ctx.load_texture("nyx-logo", color, egui::TextureOptions::LINEAR))
}

#[derive(Clone)]
struct ContextTooltipData {
    pct: Option<f32>,
    tokens: u64,
    window: u64,
    prompt_tokens: Option<u64>,
    output_tokens: Option<u64>,
    cache_rate: Option<f32>,
    cost: Option<f64>,
    tool_calls: Option<u64>,
}

fn context_tooltip_row(ui: &mut Ui, pal: &Palette, label: &str, value: String, color: Color32) {
    ui.horizontal(|ui| {
        ui.add(egui::Label::new(egui::RichText::new(label).size(11.8).color(pal.muted)));
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            ui.add(egui::Label::new(egui::RichText::new(value).font(pal.mono(11.4)).color(color)));
        });
    });
}

fn context_tooltip_ui(ui: &mut Ui, pal: &Palette, lang: Lang, data: &ContextTooltipData) {
    ui.set_min_width(250.0);
    ui.set_max_width(280.0);
    ui.spacing_mut().item_spacing.y = 5.0;
    ui.add(egui::Label::new(
        egui::RichText::new(tr(lang, "Context window", "上下文窗口", "上下文視窗")).size(12.4).color(pal.text2),
    ));
    if let Some(pct) = data.pct {
        let color = if pct >= 90.0 { pal.red } else if pct >= 70.0 { pal.amber } else { pal.text };
        ui.add(egui::Label::new(
            egui::RichText::new(format!("{} {:.0}%", tr(lang, "Used", "已使用", "已使用"), pct))
                .size(15.5)
                .color(color),
        ));
        if data.window > 0 {
            ui.add(egui::Label::new(
                egui::RichText::new(format!(
                    "{} / {} tokens",
                    crate::backend::format_compact(data.tokens.min(data.window)),
                    crate::backend::format_compact(data.window)
                ))
                .size(11.0)
                .color(pal.muted),
            ));
        }
    } else {
        ui.add(egui::Label::new(
            egui::RichText::new(tr(lang, "Context usage not reported yet", "尚未返回上下文用量", "尚未回傳上下文用量"))
                .size(11.2)
                .color(pal.muted),
        ));
    }
    if data.prompt_tokens.is_some() || data.output_tokens.is_some() || data.cost.is_some() || data.tool_calls.is_some() {
        ui.add_space(2.0);
        ui.separator();
        ui.add_space(2.0);
    }
    if let (Some(i), Some(o)) = (data.prompt_tokens, data.output_tokens) {
        context_tooltip_row(
            ui,
            pal,
            tr(lang, "Tokens", "Tokens", "Tokens"),
            format!("{} ↑ · {} ↓", crate::backend::format_compact(i), crate::backend::format_compact(o)),
            pal.text,
        );
    }
    if let Some(rate) = data.cache_rate {
        let color = if rate >= 50.0 { pal.green } else { pal.amber };
        context_tooltip_row(
            ui,
            pal,
            tr(lang, "Cache (last reply)", "缓存（上次回复）", "快取（上次回覆）"),
            format!("{rate:.0}%"),
            color,
        );
    }
    if let Some(cost) = data.cost {
        context_tooltip_row(
            ui,
            pal,
            tr(lang, "Cost", "费用", "費用"),
            crate::backend::format_cost(cost),
            pal.text,
        );
    }
    if let Some(calls) = data.tool_calls {
        context_tooltip_row(
            ui,
            pal,
            tr(lang, "Tool calls", "工具调用", "工具呼叫"),
            calls.to_string(),
            pal.text,
        );
    }
}

fn ellipsize_width(painter: &egui::Painter, text: &str, font: FontId, color: Color32, max_w: f32) -> String {
    if max_w <= 0.0 || text.is_empty() {
        return String::new();
    }
    if painter.layout_no_wrap(text.to_string(), font.clone(), color).size().x <= max_w {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    while lo < hi {
        let mid = (lo + hi + 1) / 2;
        let mut probe: String = chars[..mid].iter().collect();
        probe.push('…');
        if painter.layout_no_wrap(probe, font.clone(), color).size().x <= max_w {
            lo = mid;
        } else {
            hi = mid.saturating_sub(1);
        }
    }
    let mut out: String = chars[..lo].iter().collect();
    out.push('…');
    out
}

fn truncate_chars(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn blend(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_unmultiplied(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()), f(a.a(), b.a()))
}

pub fn key_group(key: &str) -> Option<String> {
    key.find('.').map(|i| key[..i].to_string())
}

pub fn tool_summary(_name: &str, args_text: &str) -> String {
    if let Ok(v) = serde_json::from_str::<Value>(args_text) {
        if let Some(o) = v.as_object() {
            for key in ["command", "file_path", "filePath", "path", "pattern", "query", "description", "prompt", "objective", "skill"] {
                if let Some(s) = o.get(key).and_then(Value::as_str) {
                    if !s.trim().is_empty() {
                        return truncate_chars(s.trim(), 84);
                    }
                }
            }
        }
    }
    let first = args_text.lines().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
    if first.is_empty() {
        String::new()
    } else {
        truncate_chars(&first.replace(['{', '}', '"'], "").trim().replace('\n', " "), 84)
    }
}

fn status_pill_color(ui: &mut Ui, pal: &Palette, label: &str, color: Color32) {
    let font = FontId::new(11.1, egui::FontFamily::Proportional);
    let g = ui.painter().layout_no_wrap(label.to_string(), font, pal.text2);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 26.0, 28.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(14), alpha(Color32::from_rgb(17, 16, 26), 235));
    ui.painter().rect_stroke(rect, CornerRadius::same(14), Stroke::new(1.0, alpha(color, 70)), egui::StrokeKind::Inside);
    ui.painter().galley(Pos2::new(rect.left() + 13.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
}

fn status_pill_kind(ui: &mut Ui, pal: &Palette, label: &str, kind: ToastKind) {
    let color = match kind {
        ToastKind::Success => pal.green,
        ToastKind::Warning => pal.amber,
        ToastKind::Error => pal.red,
        ToastKind::Info => pal.blue,
    };
    let font = FontId::new(11.1, egui::FontFamily::Proportional);
    let g = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal.text2);
    let w = g.size().x + 34.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 28.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(14), alpha(Color32::from_rgb(17, 16, 26), 235));
    ui.painter().rect_stroke(rect, CornerRadius::same(14), Stroke::new(1.0, pal.line), egui::StrokeKind::Inside);
    ui.painter().circle_filled(Pos2::new(rect.left() + 13.0, rect.center().y), 3.2, color);
    ui.painter().circle_filled(Pos2::new(rect.left() + 13.0, rect.center().y), 6.0, alpha(color, 25));
    ui.painter().galley(Pos2::new(rect.left() + 22.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
}

fn footer_row(ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, width: f32) -> Option<egui::Response> {
    let (rect, response) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(response.id.with("h"), response.hovered(), 0.12);
    if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(9), alpha(pal.surface3, (hover * 170.0) as u8));
    }
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 11.0, rect.center().y - 7.5), Vec2::splat(15.0));
    paint_icon(ui.painter(), ir, icon, if hover > 0.0 { pal.text } else { pal.text2 });
    let g = ui.painter().layout_no_wrap(label.into(), FontId::new(12.6, egui::FontFamily::Proportional), if hover > 0.0 { pal.text } else { pal.text2 });
    ui.painter().galley(Pos2::new(rect.left() + 37.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
    if icon == Icon::Command {
        let hg = ui.painter().layout_no_wrap(format!("{} K", crate::i18n::mod_symbol()), pal.mono(10.0), pal.dim);
        ui.painter().galley(Pos2::new(rect.right() - hg.size().x - 10.0, rect.center().y - hg.size().y / 2.0), hg, pal.dim);
    }
    if response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    Some(response)
}

fn sidebar_circle_button(ui: &mut Ui, pal: &Palette, icon: Icon, primary: bool, tooltip: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(40.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    if primary {
        ui.painter().rect_filled(rect, CornerRadius::same(12), blend(pal.accent, Color32::WHITE, hover * 0.08));
        paint_icon(ui.painter(), rect.shrink(11.0), icon, Color32::from_rgb(18, 9, 28));
    } else {
        ui.painter().rect_filled(rect, CornerRadius::same(12), alpha(pal.surface3, (hover * 190.0) as u8));
        paint_icon(ui.painter(), rect.shrink(11.0), icon, pal.text2);
    }
    resp.on_hover_text(tooltip)
}

fn suggestion_card(ui: &mut Ui, pal: &Palette, width: f32, icon: Icon, label: &str) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 60.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.14);
    let fill = blend(Color32::from_rgba_unmultiplied(20, 18, 32, 210), Color32::from_rgba_unmultiplied(31, 27, 50, 240), hover);
    let stroke = blend(pal.line, alpha(pal.accent, 130), hover);
    ui.painter().rect_filled(rect, CornerRadius::same(14), fill);
    ui.painter().rect_stroke(rect, CornerRadius::same(14), Stroke::new(1.0, stroke), egui::StrokeKind::Inside);
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 16.0, rect.center().y - 15.0), Vec2::splat(30.0));
    ui.painter().rect_filled(ir, CornerRadius::same(9), alpha(pal.accent, 30));
    paint_icon(ui.painter(), ir.shrink(8.0), icon, pal.accent2);
    let label_w = (rect.right() - 34.0 - (ir.right() + 13.0)).max(40.0);
    let fitted = ellipsize_width(
        ui.painter(),
        label,
        FontId::new(13.5, egui::FontFamily::Proportional),
        pal.text,
        label_w,
    );
    let g = ui.painter().layout_no_wrap(fitted, FontId::new(13.5, egui::FontFamily::Proportional), pal.text);
    ui.painter().galley(Pos2::new(ir.right() + 13.0, rect.center().y - g.size().y / 2.0), g, pal.text);
    paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.right() - 26.0, rect.center().y - 6.0), Vec2::splat(12.0)), Icon::ArrowRight, if resp.hovered() { pal.accent2 } else { pal.dim });
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn hero_chip(ui: &mut Ui, pal: &Palette, icon: Icon, label: &str, color: Color32) {
    let font = FontId::new(11.3, egui::FontFamily::Proportional);
    let g = ui.painter().layout_no_wrap(label.to_string(), font, pal.text2);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(g.size().x + 36.0, 26.0), Sense::hover());
    ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(color, 18));
    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, alpha(color, 65)), egui::StrokeKind::Inside);
    paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.left() + 9.0, rect.center().y - 6.0), Vec2::splat(12.0)), icon, color);
    ui.painter().galley(Pos2::new(rect.left() + 26.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
}

fn queued_chip(ui: &mut Ui, pal: &Palette, text: &str, color: Color32) -> egui::Response {
    let label = format!("{}  ×", truncate_chars(text, 34));
    let g = ui.painter().layout_no_wrap(label.clone(), FontId::new(10.8, egui::FontFamily::Proportional), pal.text2);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 16.0, 24.0), Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(color, 16));
    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, alpha(color, 70)), egui::StrokeKind::Inside);
    ui.painter().galley(Pos2::new(rect.left() + 8.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(tr(ui.ctx().data(|d| d.get_temp::<Lang>(Id::unique("nyx-lang")).unwrap_or(Lang::En)), "Click to remove · right-click to send first", "点击移除 · 右键优先发送", "點擊移除 · 右鍵優先傳送"))
}

fn attachment_chip(ui: &mut Ui, pal: &Palette, name: &str) -> egui::Response {
    let label = format!("{}  ×", truncate_chars(name, 28));
    let g = ui.painter().layout_no_wrap(label.clone(), FontId::new(11.0, egui::FontFamily::Proportional), pal.text2);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(g.size().x + 34.0, 26.0), Sense::click());
    ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.surface2, 220));
    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, pal.line), egui::StrokeKind::Inside);
    paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 6.0), Vec2::splat(12.0)), Icon::File, pal.accent2);
    ui.painter().galley(Pos2::new(rect.left() + 25.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn slash_row(ui: &mut Ui, pal: &Palette, name: &str, desc: &str, source: &str, selected: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 34.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.accent, 30));
        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, alpha(pal.accent, 75)), egui::StrokeKind::Inside);
    } else if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.surface3, (hover * 170.0) as u8));
    }
    paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.left() + 9.0, rect.center().y - 6.0), Vec2::splat(12.0)), Icon::Command, pal.accent2);
    let ng = ui.painter().layout_no_wrap(format!("/{name}"), pal.mono(12.2), if selected { pal.text } else { pal.text2 });
    ui.painter().galley(Pos2::new(rect.left() + 28.0, rect.center().y - ng.size().y / 2.0), ng, pal.text2);
    let name_w = ui.painter().layout_no_wrap(name.into(), pal.mono(12.2), pal.text).size().x;
    let dx = rect.left() + 40.0 + name_w;
    let desc_w = (rect.right() - 64.0 - dx).max(0.0);
    if desc_w > 48.0 {
        let dg = ui.painter().layout_no_wrap(ellipsize_width(ui.painter(), desc, FontId::new(11.2, egui::FontFamily::Proportional), pal.muted, desc_w), FontId::new(11.2, egui::FontFamily::Proportional), pal.muted);
        ui.painter().galley(Pos2::new(dx, rect.center().y - dg.size().y / 2.0), dg, pal.muted);
    }
    if !source.is_empty() {
        let sg = ui.painter().layout_no_wrap(source.to_string(), FontId::new(9.8, egui::FontFamily::Proportional), pal.dim);
        ui.painter().galley(Pos2::new(rect.right() - sg.size().x - 10.0, rect.center().y - sg.size().y / 2.0), sg, pal.dim);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn circle_send(ui: &mut Ui, pal: &Palette, enabled: bool, ctx: &egui::Context) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), if enabled { Sense::click() } else { Sense::hover() });
    let hover = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered() && enabled, 0.12);
    let fill = if enabled {
        blend(pal.accent, Color32::WHITE, hover * 0.16)
    } else {
        pal.surface3
    };
    ui.painter().circle_filled(rect.center(), 16.0, fill);
    paint_icon(ui.painter(), rect.shrink(10.0), Icon::ArrowUp, if enabled { Color32::from_rgb(18, 9, 28) } else { pal.dim });
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn circle_stop(ui: &mut Ui, pal: &Palette, ctx: &egui::Context) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::click());
    let hover = ctx.animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    ui.painter().circle_filled(rect.center(), 16.0, alpha(pal.red, (24.0 + hover * 34.0) as u8));
    ui.painter().circle_stroke(rect.center(), 16.0, Stroke::new(1.0, alpha(pal.red, 100)));
    paint_icon(ui.painter(), rect.shrink(11.0), Icon::Stop, pal.red);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

impl Drop for NyxApp {
    fn drop(&mut self) {
        self.stop_stream();
        if self.cfg.auto_update && !self.update.install_started {
            if let Some(staged) = self.update.staged.clone() {
                let newer = self
                    .update
                    .latest
                    .as_ref()
                    .map(|r| crate::update::is_newer(&r.version, &self.update.current))
                    .unwrap_or(false);
                if newer {
                    if let Err(e) = crate::update::launch_install(&staged) {
                        eprintln!("nyx: auto-update install failed: {e}");
                    }
                }
            }
        }
    }
}

// ----------------------------------------------------------------------
// eframe App
// ----------------------------------------------------------------------
impl eframe::App for NyxApp {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.last_ctx = Some(ctx.clone());
        self.frame_no += 1;
        if crate::single_instance::take_show_request() {
            self.show_main_window(&ctx);
        }
        // Defer tray creation to the first rendered frame: on macOS the NSStatusItem must be
        // created after the application/event loop is fully live on the main thread.
        if self.tray_init_pending && self.frame_no >= 2 {
            self.tray_init_pending = false;
            self.init_tray(&ctx);
        }
        // Close-to-tray: hide the window instead of exiting while the tray icon is alive.
        if ctx.input(|i| i.viewport().close_requested()) {
            if self.cfg.tray && self.tray.is_some() && !self.quitting {
                ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
                ctx.send_viewport_cmd(egui::ViewportCommand::Visible(false));
            }
        }
        self.process_tray(&ctx);
        self.now = ctx.input(|i| i.time);
        ctx.data_mut(|d| {
            d.insert_temp(Id::unique("nyx-palette"), self.pal);
            d.insert_temp(Id::unique("nyx-lang"), self.lang);
        });
        self.refresh_theme_if_changed(&ctx);
        self.handle_global_shortcuts(&ctx);
        if self.recording.has_overlay() && ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.recording.dismiss_top_overlay();
            ctx.input_mut(|i| {
                i.events.retain(|ev| {
                    !matches!(
                        ev,
                        egui::Event::Key {
                            key: Key::Escape,
                            ..
                        }
                    )
                })
            });
        }
        self.tick_modal(&ctx);
        self.handle_modal_key(&ctx);
        self.process_bg(&ctx);
        self.check_timeouts(&ctx);
        self.tick_modal(&ctx);
        self.recording.tick(&ctx);
        if self.startup_view_pending {
            self.startup_view_pending = false;
            self.on_view_enter(&ctx);
        }
        // Picker debounce.
        if self.popover.as_ref().map(|p| p.kind) == Some(PopoverKind::Model) {
            if let Some(t) = self.picker.changed_at {
                if t.elapsed() >= Duration::from_millis(170) {
                    let q = self.picker.query.clone();
                    self.request_model_picker(&ctx, q);
                }
            }
        }
        // Expire toasts.
        let now = self.now;
        self.toasts.retain(|t| t.until > now);

        // Background
        let max_rect = ui.max_rect();
        let pal = self.pal;
        let bg_mode = self.cfg.background.clone();
        let motion = self.cfg.bg_motion;
        let reduce = self.cfg.reduce_motion;
        theme::paint_background(ui.painter(), max_rect, &pal, &bg_mode, motion, reduce, self.now as f32);

        let sidebar_open = ctx.animate_bool_with_time_and_easing(
            egui::Id::unique("nyx-sidebar-open"),
            !self.sidebar_collapsed,
            0.24,
            egui::emath::easing::cubic_out,
        );
        let sidebar_w = 66.0 + (252.0 - 66.0) * sidebar_open;

        // Frameless window chrome: custom title bar + platform-native window controls.
        egui::Panel::top("nyx-titlebar")
            .exact_size(crate::window_chrome::TITLEBAR_H)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE)
            .show(ui, |ui| {
                crate::window_chrome::titlebar(ui, &ctx, &pal, self.logo.as_ref(), "Nyx");
            });

        // Root-level background needs to be painted before adding panels; translucent panel fills.
        egui::Panel::left("nyx-sidebar")
            .exact_size(sidebar_w)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(Color32::from_rgba_unmultiplied(8, 7, 13, 242)))
            .show(ui, |ui| {
                // right divider
                let r = ui.max_rect();
                ui.painter().line_segment([Pos2::new(r.right() - 0.5, r.top()), Pos2::new(r.right() - 0.5, r.bottom())], Stroke::new(1.0, alpha(pal.line, 170)));
                self.render_sidebar(ui, &ctx, sidebar_open);
            });
        egui::Panel::top("nyx-topbar")
            .exact_size(56.0)
            .resizable(false)
            .show_separator_line(false)
            .frame(egui::Frame::NONE.fill(Color32::from_rgba_unmultiplied(8, 8, 14, 170)))
            .show(ui, |ui| {
                self.render_topbar(ui, &ctx);
            });
        if self.view == View::Chat {
            egui::Panel::bottom("nyx-composer")
                .resizable(false)
                .show_separator_line(false)
                .frame(egui::Frame::NONE.fill(Color32::from_rgba_unmultiplied(7, 7, 12, 200)).inner_margin(Margin::symmetric(16, 6)))
                .show(ui, |ui| {
                    self.render_composer(ui, &ctx);
                });
        }
        egui::CentralPanel::no_frame().show(ui, |ui| match self.view {
            View::Chat => self.render_chat_page(ui),
            View::Sessions => self.render_sessions_page(ui, &ctx),
            View::Models => self.render_models_page(ui, &ctx),
            View::Usage => self.render_usage_page(ui, &ctx),
            View::Agents => self.render_agents_page(ui, &ctx),
            View::Workers => self.render_workers_page(ui, &ctx),
            View::Integrations => self.render_integrations_page(ui, &ctx),
            View::Settings => self.render_settings_page(ui, &ctx),
        });
        if self.tree.open {
            self.render_tree_modal(&ctx);
        }

        // Overlays
        self.render_popovers(&ctx);
        self.render_modal(&ctx);
        let recording_event = self.recording.render(&ctx, &self.pal, self.lang);
        self.handle_recording_event(&ctx, recording_event);
        self.render_toasts(&ctx);
        crate::window_chrome::window_border(&ctx, &pal);
        crate::window_chrome::resize_handles(&ctx);

        self.tick_screenshot(&ctx);

        // Keep painting while anything is alive.
        if self.recording.is_active() {
            ctx.request_repaint_after(Duration::from_millis(16));
        } else if motion && !reduce {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else if self.chat.streaming || self.starting || !self.pending.is_empty() || self.usage.loading || self.models.loading || self.sessions.loading || self.settings.omp_loading {
            ctx.request_repaint_after(Duration::from_millis(33));
        } else {
            ctx.request_repaint_after(Duration::from_millis(80));
        }
    }
}

impl UiPalette for NyxApp {
    fn palette(&self) -> Palette {
        self.pal
    }
}
