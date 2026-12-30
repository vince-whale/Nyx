//! Interactive surfaces for the boundaries Nyx used to skip: the session tree with
//! fork/branch/navigate pickers, live subagent + background job + collab panels, live voice
//! and dictation, the client-side host tool/URI bridge, and session toggles.
use crate::app::{NyxApp, RpcKind, ToastKind};
use crate::backend;
use crate::i18n::tr;
use crate::theme::{self, alpha, Palette};
use crate::widgets::{self, badge, button, button_icon, icon_button, ButtonKind, Icon};
use crate::smooth_text::SmoothTextEdit as TextEdit;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Key, Layout, Margin, Pos2, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, Vec2,
};
use serde_json::{json, Value};
use std::collections::{HashMap, VecDeque};
use std::io::{BufRead, BufReader, Write};
use std::process::{Child, ChildStdin, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Instant;

// ---------------------------------------------------------------------------
// Session tree
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum BranchMode {
    #[default]
    None,
    Fork,
    Branch,
}

#[derive(Default)]
pub struct TreeState {
    pub open: bool,
    pub loading: bool,
    pub error: Option<String>,
    pub nodes: Vec<Value>,
    pub leaf_id: Option<String>,
    pub selected: Option<String>,
    pub busy: bool,
    pub branch_mode: BranchMode,
    pub branch_messages: Vec<Value>,
    pub branch_loading: bool,
    pub branch_error: Option<String>,
}

#[derive(Default)]
pub struct LiveState {
    pub active: bool,
    pub starting: bool,
    pub phase: String,
    pub muted: bool,
    pub input: f32,
    pub output: f32,
    pub transcripts: Vec<(String, String, bool)>,
    pub error: Option<String>,
}

#[derive(Default)]
pub struct DictationState {
    pub active: bool,
    pub starting: bool,
    pub transcribing: bool,
    pub capture_id: Option<String>,
    pub transcript: String,
    /// True while Nyx is checking/downloading the speech model before opening the mic.
    pub model_setup_active: bool,
    /// Live percentage reported by `omp setup speech`, or `None` while checking/preparing.
    pub model_percent: Option<f32>,
    /// Model/stage label reported by omp while downloading.
    pub model_label: String,
    /// Human-readable location where the model files are stored.
    pub model_path: String,
}

#[derive(Default)]
pub struct HostState {
    pub registered_for: Option<String>,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum AgentsTab {
    #[default]
    Subagents,
    Jobs,
    Collab,
    Stream,
}

#[derive(Default)]
pub struct StreamState {
    pub title: String,
    pub chat: String,
    pub log: Arc<Mutex<VecDeque<String>>>,
    pub running: Arc<AtomicBool>,
    pub child: Arc<Mutex<Option<Child>>>,
    pub tracked: Option<crate::omp::TrackedChild>,
    pub stdin: Option<ChildStdin>,
    pub error: Option<String>,
    pub live_url: Option<String>,
}

#[derive(Default)]
pub struct AgentsState {
    pub tab: AgentsTab,
    pub subagents: Vec<Value>,
    pub loading: bool,
    pub error: Option<String>,
    pub transcript_id: Option<String>,
    pub transcript: Vec<Value>,
    pub transcript_loading: bool,
    pub transcript_error: Option<String>,
    pub steer_for: Option<String>,
    pub steer_text: String,
    pub jobs: Vec<Value>,
    pub jobs_loading: bool,
    pub jobs_error: Option<String>,
    pub job_log: Option<(String, String)>,
    pub job_log_loading: bool,
    pub collab_hosts: Vec<Value>,
    pub collab_loading: bool,
    pub collab_error: Option<String>,
    pub collab_link: Option<String>,
    pub loaded_jobs: bool,
    pub loaded_collab: bool,
    pub stream: StreamState,
}

impl NyxApp {
    pub fn open_session_tree(&mut self, ctx: &egui::Context) {
        if self.session.is_none() || self.chat.closed {
            self.toast(
                tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"),
                ToastKind::Warning,
            );
            return;
        }
        self.tree.open = true;
        self.tree.loading = true;
        self.tree.error = None;
        self.tree.selected = None;
        self.tree.branch_mode = BranchMode::None;
        self.tree.busy = false;
        self.send_rpc(ctx, json!({"type": "get_tree"}), RpcKind::Tree, 15000);
    }

    pub fn open_branch_picker(&mut self, ctx: &egui::Context, mode: BranchMode) {
        if self.session.is_none() || self.chat.closed {
            self.toast(
                tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"),
                ToastKind::Warning,
            );
            return;
        }
        self.tree.open = true;
        self.tree.branch_mode = mode;
        self.tree.branch_loading = true;
        self.tree.branch_error = None;
        self.send_rpc(ctx, json!({"type": "get_branch_messages"}), RpcKind::BranchMessages, 15000);
    }

    pub(crate) fn on_tree_response(&mut self, ctx: &egui::Context, data: &Value) {
        self.tree.loading = false;
        self.tree.nodes = data.get("tree").and_then(Value::as_array).cloned().unwrap_or_default();
        self.tree.leaf_id = data.get("leafId").and_then(Value::as_str).map(str::to_string);
        self.tree.error = None;
        if !self.tree.branch_messages.is_empty() && self.tree.branch_mode != BranchMode::None {
            self.tree.branch_mode = BranchMode::None;
        }
        let _ = ctx;
    }

    pub(crate) fn on_branch_messages(&mut self, data: &Value) {
        self.tree.branch_loading = false;
        self.tree.branch_messages = data.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
        self.tree.branch_error = None;
    }

    fn reload_conversation(&mut self, ctx: &egui::Context) {
        self.chat.messages.clear();
        self.chat.initialized = false;
        self.chat.history_loaded = false;
        self.history_raw.clear();
        self.send_rpc(ctx, json!({"type": "get_messages_page", "limit": 200}), RpcKind::MessagesPage, 30000);
        self.request_state(ctx);
    }

    pub(crate) fn on_fork_branch_result(&mut self, ctx: &egui::Context, _data: &Value, branch: bool) {
        self.tree.busy = false;
        self.tree.open = false;
        self.tree.branch_mode = BranchMode::None;
        self.toast(
            if branch {
                tr(self.lang, "Branched into a new session", "已分支到新会话", "已分支到新工作階段")
            } else {
                tr(self.lang, "Forked into a new session", "已派生到新会话", "已派生到新工作階段")
            },
            ToastKind::Success,
        );
        self.reload_conversation(ctx);
        self.spawn_sessions(ctx);
    }

    pub(crate) fn on_navigate_tree(&mut self, ctx: &egui::Context, data: &Value) {
        self.tree.busy = false;
        self.tree.open = false;
        if let Some(text) = data.get("editorText").and_then(Value::as_str) {
            self.composer = text.to_string();
            self.focus_composer = true;
            self.slash_dismissed = false;
        }
        self.toast(
            tr(self.lang, "Moved to the selected point", "已移动到所选位置", "已移動到所選位置"),
            ToastKind::Success,
        );
        self.reload_conversation(ctx);
    }

    pub(crate) fn on_export_html(&mut self, _ctx: &egui::Context, data: &Value) {
        if let Some(path) = data.get("path").and_then(Value::as_str) {
            self.toast(
                format!("{}: {path}", tr(self.lang, "Exported HTML", "已导出 HTML", "已匯出 HTML")),
                ToastKind::Success,
            );
        } else {
            self.toast(tr(self.lang, "Session exported", "会话已导出", "工作階段已匯出"), ToastKind::Success);
        }
    }

    pub(crate) fn on_handoff(&mut self, ctx: &egui::Context, data: &Value) {
        if data.is_null() {
            self.toast(
                tr(self.lang, "Nothing to hand off", "没有可交接的内容", "沒有可交接的內容"),
                ToastKind::Info,
            );
            return;
        }
        if let Some(path) = data.get("savedPath").and_then(Value::as_str) {
            self.toast(
                format!("{}: {path}", tr(self.lang, "Handoff saved", "交接文档已保存", "交接文件已儲存")),
                ToastKind::Success,
            );
        } else {
            self.toast(tr(self.lang, "Conversation handed off", "对话已交接", "對話已交接"), ToastKind::Success);
            self.reload_conversation(ctx);
            self.spawn_sessions(ctx);
        }
    }

    /// Render the session-tree / branch-picker modal. Called from `App::ui` after panels.
    pub fn render_tree_modal(&mut self, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        let screen = ctx.content_rect();
        let modal_w = (screen.width() - 80.0).clamp(360.0, 760.0);
        let modal_max_h = (screen.height() - 140.0).clamp(280.0, 640.0);
        let mut close = false;
        let mut action: Option<TreeAction> = None;

        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.tree.open = false;
            return;
        }
        // Dim background.
        egui::Area::new(egui::Id::unique("nyx-tree-dim"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(140));
                if resp.clicked() {
                    close = true;
                }
            });

        egui::Area::new(egui::Id::unique("nyx-tree-modal"))
            .order(egui::Order::Foreground)
            .anchor(egui::Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                theme::popup_frame(&pal).show(ui, |ui| {
                    ui.set_width(modal_w - 28.0);
                    let branch = self.tree.branch_mode;
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(
                            RichText::new(match branch {
                                BranchMode::Fork => tr(lang, "Fork session", "派生会话", "派生工作階段"),
                                BranchMode::Branch => tr(lang, "Branch session", "分支会话", "分支工作階段"),
                                BranchMode::None => tr(lang, "Session tree", "会话树", "工作階段樹"),
                            })
                            .font(pal.display(18.0))
                            .color(pal.text),
                        ));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::X, false, true, tr(lang, "Close", "关闭", "關閉")).clicked() {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(2.0);
                    widgets::paragraph(
                        ui,
                        match branch {
                            BranchMode::Fork => tr(
                                lang,
                                "Fork copies history through the chosen message into a new session file.",
                                "派生会把所选消息之前的历史复制到新的会话文件。",
                                "派生會把所選訊息之前的歷史複製到新的工作階段檔案。",
                            ),
                            BranchMode::Branch => tr(
                                lang,
                                "Branch creates a branch point at the chosen user message.",
                                "分支会在所选用户消息处创建分支点。",
                                "分支會在所選使用者訊息處建立分支點。",
                            ),
                            BranchMode::None => tr(
                                lang,
                                "Entries in this session file. Select an entry to navigate, fork or branch from it.",
                                "此会话文件中的条目。选中条目后可从该处移动、派生或分支。",
                                "此工作階段檔案中的條目。選取條目後可從該處移動、派生或分支。",
                            ),
                        },
                        11.8,
                        pal.muted,
                        modal_w - 40.0,
                    );
                    ui.add_space(8.0);

                    if branch != BranchMode::None {
                        if self.tree.branch_loading {
                            ui.horizontal(|ui| {
                                widgets::spinner(ui, 15.0);
                                ui.add(egui::Label::new(RichText::new(tr(lang, "Loading messages…", "正在加载消息…", "正在載入訊息…")).size(12.0).color(pal.muted)));
                            });
                        }
                        if let Some(err) = &self.tree.branch_error {
                            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
                        }
                        if branch == BranchMode::Fork {
                            ui.horizontal(|ui| {
                                if button(ui, tr(lang, "Fork whole session", "派生整个会话", "派生整個工作階段"), ButtonKind::Secondary, !self.tree.busy).clicked() {
                                    action = Some(TreeAction::Fork(None));
                                }
                            });
                            ui.add_space(6.0);
                        }
                        ScrollArea::vertical().id_salt("nyx-tree-branch-list").max_height(modal_max_h - 180.0).auto_shrink([false, false]).show(ui, |ui| {
                            for (idx, m) in self.tree.branch_messages.iter().enumerate() {
                                let text = m.get("text").and_then(Value::as_str).unwrap_or("");
                                let entry_id = m.get("entryId").and_then(Value::as_str).unwrap_or("").to_string();
                                egui::Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 220))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(12, 9))
                                    .show(ui, |ui| {
                                        ui.set_width((modal_w - 58.0).max(220.0));
                                        ui.horizontal(|ui| {
                                            ui.vertical(|ui| {
                                                ui.add(egui::Label::new(RichText::new(format!("#{}", idx + 1)).font(pal.mono(10.5)).color(pal.dim)));
                                                let short: String = text.chars().take(160).collect();
                                                ui.add(egui::Label::new(RichText::new(short).size(12.4).color(pal.text2)).truncate());
                                            });
                                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                                let label = if branch == BranchMode::Fork {
                                                    tr(lang, "Fork here", "在此派生", "在此派生")
                                                } else {
                                                    tr(lang, "Branch here", "在此分支", "在此分支")
                                                };
                                                if button(ui, label, ButtonKind::Primary, !self.tree.busy && !entry_id.is_empty()).clicked() {
                                                    action = Some(if branch == BranchMode::Fork {
                                                        TreeAction::Fork(Some(entry_id.clone()))
                                                    } else {
                                                        TreeAction::Branch(entry_id.clone())
                                                    });
                                                }
                                            });
                                        });
                                    });
                                ui.add_space(6.0);
                            }
                        });
                        ui.add_space(6.0);
                        if button(ui, tr(lang, "Back to session tree", "返回会话树", "返回工作階段樹"), ButtonKind::Ghost, true).clicked() {
                            self.tree.branch_mode = BranchMode::None;
                        }
                    } else {
                        if self.tree.loading {
                            ui.horizontal(|ui| {
                                widgets::spinner(ui, 15.0);
                                ui.add(egui::Label::new(RichText::new(tr(lang, "Reading session tree…", "正在读取会话树…", "正在讀取工作階段樹…")).size(12.0).color(pal.muted)));
                            });
                        }
                        if let Some(err) = &self.tree.error {
                            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
                        }
                        let mut rows: Vec<TreeRow> = Vec::new();
                        flatten_tree(&self.tree.nodes, 0, &self.tree.leaf_id, &mut rows);
                        ScrollArea::vertical().id_salt("nyx-tree-list").max_height(modal_max_h - 170.0).auto_shrink([false, false]).show(ui, |ui| {
                            for row in &rows {
                                let selected = self.tree.selected.as_deref() == Some(row.id.as_str());
                                let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 34.0), Sense::click());
                                if selected {
                                    ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.accent, 36));
                                    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, alpha(pal.accent, 120)), StrokeKind::Inside);
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.surface3, 160));
                                }
                                let indent = 8.0 + row.depth as f32 * 18.0;
                                let color = match row.kind.as_str() {
                                    "user" => pal.accent2,
                                    "assistant" => pal.text,
                                    "leaf" => pal.green,
                                    _ => pal.muted,
                                };
                                let badge_color = if row.is_leaf { pal.green } else { pal.dim };
                                if row.is_leaf {
                                    ui.painter().circle_filled(Pos2::new(rect.left() + indent + 4.0, rect.center().y), 3.5, badge_color);
                                } else {
                                    ui.painter().circle_stroke(Pos2::new(rect.left() + indent + 4.0, rect.center().y), 3.0, Stroke::new(1.0, badge_color));
                                }
                                let tag = ui.painter().layout_no_wrap(row.kind.clone(), pal.mono(10.5), color);
                                ui.painter().galley(Pos2::new(rect.left() + indent + 14.0, rect.center().y - tag.size().y / 2.0), tag, color);
                                let text_x = rect.left() + indent + 24.0 + 64.0_f32.min(rect.width() * 0.2);
                                let max_w = (rect.right() - 12.0 - text_x).max(40.0);
                                let fitted = fit_text(ui, &row.text, FontId::new(12.2, egui::FontFamily::Proportional), max_w);
                                let g = ui.painter().layout_no_wrap(fitted, FontId::new(12.2, egui::FontFamily::Proportional), pal.text2);
                                ui.painter().galley(Pos2::new(text_x, rect.center().y - g.size().y / 2.0), g, pal.text2);
                                if resp.clicked() {
                                    self.tree.selected = Some(row.id.clone());
                                }
                                if resp.hovered() {
                                    ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                            }
                        });
                        ui.add_space(8.0);
                        ui.horizontal_wrapped(|ui| {
                            let has_sel = self.tree.selected.is_some();
                            if button_icon(ui, Some(Icon::ArrowRight), tr(lang, "Navigate here", "移动到这里", "移動到這裡"), ButtonKind::Primary, has_sel && !self.tree.busy).clicked() {
                                if let Some(id) = self.tree.selected.clone() {
                                    action = Some(TreeAction::Navigate(id));
                                }
                            }
                            if button_icon(ui, Some(Icon::Sessions), tr(lang, "Fork here", "在此派生", "在此派生"), ButtonKind::Secondary, has_sel && !self.tree.busy).clicked() {
                                if let Some(id) = self.tree.selected.clone() {
                                    action = Some(TreeAction::Fork(Some(id)));
                                }
                            }
                            if button_icon(ui, Some(Icon::Edit), tr(lang, "Branch here", "在此分支", "在此分支"), ButtonKind::Secondary, has_sel && !self.tree.busy).clicked() {
                                if let Some(id) = self.tree.selected.clone() {
                                    action = Some(TreeAction::Branch(id));
                                }
                            }
                            if button_icon(ui, Some(Icon::Refresh), tr(lang, "Reload tree", "重新加载会话树", "重新載入工作階段樹"), ButtonKind::Ghost, !self.tree.busy && !self.tree.loading).clicked() {
                                self.tree.loading = true;
                                self.tree.error = None;
                                self.send_rpc(ctx, json!({"type": "get_tree"}), RpcKind::Tree, 15000);
                            }
                            if button(ui, tr(lang, "Fork message picker…", "选择消息派生…", "選擇訊息派生…"), ButtonKind::Ghost, true).clicked() {
                                self.open_branch_picker(ctx, BranchMode::Fork);
                            }
                            if button(ui, tr(lang, "Branch message picker…", "选择消息分支…", "選擇訊息分支…"), ButtonKind::Ghost, true).clicked() {
                                self.open_branch_picker(ctx, BranchMode::Branch);
                            }
                        });
                    }
                });
            });

        if close {
            self.tree.open = false;
            self.tree.branch_mode = BranchMode::None;
            return;
        }
        if let Some(act) = action {
            if self.session.is_none() || self.chat.closed {
                self.toast(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
                return;
            }
            self.tree.busy = true;
            match act {
                TreeAction::Navigate(id) => {
                    self.send_rpc(ctx, json!({"type": "navigate_tree", "entryId": id}), RpcKind::NavigateTree, 0);
                }
                TreeAction::Fork(entry) => {
                    let cmd = match entry {
                        Some(id) => json!({"type": "fork", "entryId": id}),
                        None => json!({"type": "fork"}),
                    };
                    self.send_rpc(ctx, cmd, RpcKind::Fork, 30000);
                }
                TreeAction::Branch(id) => {
                    self.send_rpc(ctx, json!({"type": "branch", "entryId": id}), RpcKind::Branch, 30000);
                }
            }
        }
    }

    // -------------------------------------------------------------------------
    // Subagents, background jobs and collab hosts
    // -------------------------------------------------------------------------

    pub(crate) fn request_subagents(&mut self, ctx: &egui::Context) {
        if self.session.is_none() || self.chat.closed {
            return;
        }
        self.agents.loading = true;
        self.agents.error = None;
        self.send_rpc(ctx, json!({"type": "get_subagents"}), RpcKind::Subagents, 15000);
    }

    pub(crate) fn on_subagents(&mut self, data: &Value) {
        self.agents.loading = false;
        // `set_subagent_subscription` shares this response kind but only returns `{level}`.
        if let Some(arr) = data
            .get("subagents")
            .and_then(Value::as_array)
            .cloned()
            .or_else(|| data.as_array().cloned())
        {
            self.agents.subagents = arr;
            self.agents.error = None;
        }
    }

    pub(crate) fn on_subagent_messages(&mut self, id: &str, data: &Value) {
        if self.agents.transcript_id.as_deref() != Some(id) {
            return;
        }
        self.agents.transcript_loading = false;
        self.agents.transcript = data.get("messages").and_then(Value::as_array).cloned().unwrap_or_default();
        self.agents.transcript_error = None;
    }

    pub(crate) fn on_subagent_cancel(&mut self, id: &str) {
        self.agents.subagents.retain(|s| s.get("id").and_then(Value::as_str) != Some(id));
        self.toast(tr(self.lang, "Subagent cancelled", "已取消子智能体", "已取消子智慧體"), ToastKind::Info);
    }

    fn open_subagent_transcript(&mut self, ctx: &egui::Context, id: String) {
        self.agents.transcript_id = Some(id.clone());
        self.agents.transcript.clear();
        self.agents.transcript_loading = true;
        self.agents.transcript_error = None;
        self.send_rpc(
            ctx,
            json!({"type": "get_subagent_messages", "subagentId": id.clone()}),
            RpcKind::SubagentMessages { id },
            20000,
        );
    }

    pub(crate) fn load_agents_cli(&mut self, ctx: &egui::Context) {
        if !self.agents.loaded_jobs && !self.agents.jobs_loading {
            self.agents.jobs_loading = true;
            self.spawn_cli_value(ctx, "agents_jobs", vec!["ps".into(), "list".into(), "--json".into(), "--all".into()], 20);
        }
        if !self.agents.loaded_collab && !self.agents.collab_loading {
            self.agents.collab_loading = true;
            self.spawn_cli_value(ctx, "collab_list", vec!["collab".into(), "list".into(), "--json".into()], 15);
        }
        if !self.chat.closed && self.session.is_some() && self.agents.subagents.is_empty() && !self.agents.loading {
            self.request_subagents(ctx);
        }
    }

    pub fn render_workers_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;

        enum WorkerAction {
            Switch(u64),
            NewSession(u64),
            Close(u64),
            OpenSession { cwd: String, path: String },
        }
        let mut action: Option<WorkerAction> = None;
        let mut new_worker = false;

        struct Card {
            id: u64,
            name: String,
            cwd: String,
            branch: String,
            approval: String,
            active: bool,
            starting: bool,
            state: String,
            state_color: Color32,
            error: Option<String>,
            session_name: String,
            sessions: Vec<(String, String, String, bool)>,
            git: Option<crate::gitinfo::GitInfo>,
            git_loading: bool,
            git_error: Option<String>,
        }

        // Only inspect repositories whose workspace has passed the worker-start access
        // preflight. Probing restored or unstarted folders here would trigger macOS TCC
        // prompts for every worker card before the user has allowed anything.
        let git_requests: Vec<(u64, std::path::PathBuf)> = self
            .workers
            .iter()
            .filter_map(|w| {
                let permitted = if w.id == self.active_worker {
                    self.session.is_some() && !self.starting
                } else {
                    w.runtime.session.is_some()
                };
                permitted.then(|| (w.id, w.cwd.clone()))
            })
            .collect();
        for (id, cwd) in git_requests {
            self.ensure_git_info(ctx, id, &cwd);
        }

        let mut cards: Vec<Card> = Vec::new();
        for w in &self.workers {
            let active = w.id == self.active_worker;
            let current_file = if active {
                self.active_file()
            } else {
                w.runtime.active_resume.clone().or_else(|| w.runtime.chat.session_file.clone())
            };
            let (streaming, starting, closed, ready, has_session, last_error, session_name, branch, approval) = if active {
                (
                    self.chat.streaming,
                    self.starting,
                    self.chat.closed,
                    self.chat.ready,
                    self.session.is_some(),
                    self.last_error.clone(),
                    self.chat.session_name.clone().unwrap_or_default(),
                    self.branch.clone().unwrap_or_default(),
                    self.approval_mode.clone(),
                )
            } else {
                let rt = &w.runtime;
                (
                    rt.chat.streaming,
                    rt.starting,
                    rt.chat.closed,
                    rt.chat.ready,
                    rt.session.is_some(),
                    rt.last_error.clone(),
                    rt.chat.session_name.clone().unwrap_or_default(),
                    rt.branch.clone().unwrap_or_default(),
                    rt.approval_mode.clone(),
                )
            };
            let (state, state_color) = if starting {
                (tr(lang, "Starting omp…", "正在启动 omp…", "正在啟動 omp…").to_string(), pal.amber)
            } else if !has_session || closed {
                (tr(lang, "Offline", "未运行", "未執行").to_string(), pal.red)
            } else if streaming {
                (tr(lang, "Working", "工作中", "工作中").to_string(), pal.accent2)
            } else if ready {
                (tr(lang, "Ready", "就绪", "就緒").to_string(), pal.green)
            } else {
                (tr(lang, "Connecting…", "连接中…", "連線中…").to_string(), pal.muted)
            };
            let cwd_str = w.cwd.to_string_lossy().to_string();
            let sessions: Vec<(String, String, String, bool)> = self
                .sessions
                .items
                .iter()
                .filter(|s| !s.cwd.is_empty() && crate::app::same_workspace(std::path::Path::new(&s.cwd), &w.cwd))
                .take(8)
                .map(|s| {
                    let current = current_file.as_deref() == Some(s.path.as_str());
                    (s.path.clone(), s.title.clone(), s.model.clone(), current)
                })
                .collect();
            cards.push(Card {
                id: w.id,
                name: w.name.clone(),
                cwd: cwd_str,
                branch,
                approval,
                active,
                starting,
                state,
                state_color,
                error: last_error,
                session_name,
                sessions,
                git: self.git_cache.get(&w.id).and_then(|g| g.clone()),
                git_loading: self.git_loading.contains(&w.id),
                git_error: self.git_errors.get(&w.id).cloned(),
            });
        }

        ScrollArea::vertical().id_salt("workers-page").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(26.0);
            crate::pages::page_column(ui, 1140.0, |ui| {
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((header_w - 190.0).max(240.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Workers", "工作进程", "工作程序")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(
                            ui,
                            tr(
                                lang,
                                "Each worker is one omp process bound to a workspace folder. Create separate workers for separate folders, and open as many sessions as you need inside each worker.",
                                "每个工作进程都是绑定到一个工作区文件夹的 omp 进程。不同文件夹创建不同工作进程，每个工作进程内可以打开多个会话。",
                                "每個工作程序都是綁定到一個工作區資料夾的 omp 程序。不同資料夾建立不同工作程序，每個工作程序內可以開啟多個工作階段。",
                            ),
                            13.2,
                            pal.muted,
                            860.0,
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(ui, Some(Icon::Plus), tr(lang, "New worker", "新建工作进程", "新增工作程序"), ButtonKind::Primary, true).clicked() {
                            new_worker = true;
                        }
                    });
                });
                ui.add_space(16.0);

                if cards.is_empty() {
                    widgets::empty_state(
                        ui,
                        Icon::Workers,
                        tr(lang, "No workers", "没有工作进程", "沒有工作程序"),
                        tr(lang, "Create a worker and pick its workspace folder.", "创建工作进程并选择其工作区文件夹。", "建立工作程序並選擇其工作區資料夾。"),
                    );
                }

                for card in &cards {
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                        .stroke(Stroke::new(1.0, if card.active { alpha(pal.accent, 95) } else { pal.line }))
                        .corner_radius(CornerRadius::same(13))
                        .inner_margin(Margin::symmetric(15, 12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                let card_w = ui.available_width();
                                ui.vertical(|ui| {
                                    ui.set_max_width((card_w - 290.0).max(160.0));
                                    ui.horizontal_wrapped(|ui| {
                                        ui.add(egui::Label::new(RichText::new(&card.name).size(15.0).color(pal.text)));
                                        if card.active {
                                            badge(ui, tr(lang, "ACTIVE", "当前", "目前"), pal.accent2);
                                        }
                                        badge(ui, &card.state, card.state_color);
                                        if !card.branch.is_empty() {
                                            badge(ui, &card.branch, pal.dim);
                                        }
                                        badge(ui, &card.approval, pal.dim);
                                    });
                                    ui.add(egui::Label::new(RichText::new(&card.cwd).font(pal.mono(10.4)).color(pal.muted)).truncate());
                                    if !card.session_name.is_empty() {
                                        ui.add(egui::Label::new(RichText::new(format!("{} · {}", tr(lang, "Session", "当前会话", "目前工作階段"), card.session_name)).size(11.2).color(pal.text2)).truncate());
                                    }
                                    if let Some(err) = &card.error {
                                        ui.add(egui::Label::new(RichText::new(err).size(11.2).color(pal.red)).truncate());
                                    }
                                    if let Some(git) = &card.git {
                                        ui.add_space(5.0);
                                        ui.horizontal_wrapped(|ui| {
                                            let dirty = git.staged + git.modified + git.untracked + git.conflicts;
                                            if dirty == 0 {
                                                badge(ui, tr(lang, "Working tree clean", "工作区干净", "工作區乾淨"), pal.green);
                                            } else {
                                                if git.staged > 0 {
                                                    badge(ui, &format!("{} {}", tr(lang, "Staged", "已暂存", "已暫存"), git.staged), pal.green);
                                                }
                                                if git.modified > 0 {
                                                    badge(ui, &format!("{} {}", tr(lang, "Modified", "已修改", "已修改"), git.modified), pal.amber);
                                                }
                                                if git.untracked > 0 {
                                                    badge(ui, &format!("{} {}", tr(lang, "Untracked", "未跟踪", "未追蹤"), git.untracked), pal.muted);
                                                }
                                                if git.conflicts > 0 {
                                                    badge(ui, &format!("{} {}", tr(lang, "Conflicts", "冲突", "衝突"), git.conflicts), pal.red);
                                                }
                                            }
                                            if git.ahead > 0 {
                                                badge(ui, &format!("↑{}", git.ahead), pal.green);
                                            }
                                            if git.behind > 0 {
                                                badge(ui, &format!("↓{}", git.behind), pal.amber);
                                            }
                                        });
                                        for commit in git.commits.iter().take(3) {
                                            ui.horizontal(|ui| {
                                                ui.add(egui::Label::new(
                                                    RichText::new(&commit.short)
                                                        .font(pal.mono(10.2))
                                                        .color(pal.accent2),
                                                ));
                                                ui.add(
                                                    egui::Label::new(
                                                        RichText::new(&commit.subject).size(11.0).color(pal.text2),
                                                    )
                                                    .truncate(),
                                                );
                                            });
                                        }
                                        if git.commits.len() > 3 {
                                            ui.add(egui::Label::new(
                                                RichText::new(tr(lang, "Click the branch chip for full recent history", "点击顶部分支可查看完整最近提交", "點擊頂部分支可查看完整最近提交"))
                                                    .size(10.0)
                                                    .color(pal.dim),
                                            ));
                                        }
                                    } else if card.git_loading {
                                        ui.add_space(4.0);
                                        ui.horizontal(|ui| {
                                            widgets::spinner(ui, 12.0);
                                            ui.add(egui::Label::new(
                                                RichText::new(tr(lang, "Reading Git…", "正在读取 Git…", "正在讀取 Git…"))
                                                    .size(10.8)
                                                    .color(pal.muted),
                                            ));
                                        });
                                    } else if let Some(err) = &card.git_error {
                                        ui.add_space(4.0);
                                        ui.add(egui::Label::new(RichText::new(err).size(10.6).color(pal.red)).truncate());
                                    }
                                });
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    if button(ui, tr(lang, "Close", "关闭", "關閉"), ButtonKind::Danger, true).clicked() {
                                        action = Some(WorkerAction::Close(card.id));
                                    }
                                    if button(ui, tr(lang, "New session", "新建会话", "新增工作階段"), ButtonKind::Secondary, !card.starting).clicked() {
                                        action = Some(WorkerAction::NewSession(card.id));
                                    }
                                    if !card.active
                                        && button(ui, tr(lang, "Switch", "切换", "切換"), ButtonKind::Primary, true).clicked() {
                                            action = Some(WorkerAction::Switch(card.id));
                                        }
                                });
                            });
                            if !card.sessions.is_empty() {
                                ui.add_space(8.0);
                                ui.separator();
                                ui.add_space(6.0);
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(RichText::new(format!("{} ({})", tr(lang, "Sessions in this worker", "此工作进程中的会话", "此工作程序中的工作階段"), card.sessions.len())).size(10.8).color(pal.dim)));
                                });
                                for (path, title, model, current) in &card.sessions {
                                    let (rect, resp) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::click());
                                    let hover = ctx.animate_bool_with_time(resp.id.with("wh"), resp.hovered(), 0.1);
                                    if *current {
                                        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.accent, 20));
                                    } else if hover > 0.0 {
                                        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.surface3, (hover * 170.0) as u8));
                                    }
                                    let label = if title.trim().is_empty() { path.rsplit(['/', '\\']).next().unwrap_or(path) } else { title.as_str() };
                                    let mut sub = label.to_string();
                                    if !model.is_empty() {
                                        sub.push_str(&format!(" · {model}"));
                                    }
                                    let g = ui.painter().layout_no_wrap(sub, FontId::new(11.8, egui::FontFamily::Proportional), if *current { pal.text } else { pal.text2 });
                                    ui.painter().with_clip_rect(rect).galley(Pos2::new(rect.left() + 9.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
                                    if resp.clicked() {
                                        action = Some(WorkerAction::OpenSession { cwd: card.cwd.clone(), path: path.clone() });
                                    }
                                    if resp.hovered() {
                                        ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                }
                            }
                        });
                    ui.add_space(10.0);
                }

                ui.add_space(6.0);
                ui.add(egui::Label::new(RichText::new(tr(
                    lang,
                    "Tip: switching workers keeps background turns running. The sidebar session list opens or switches to the worker bound to that session's folder.",
                    "提示：切换工作进程时后台回合仍在运行；侧栏会话列表会自动打开或切换到该会话所在文件夹的工作进程。",
                    "提示：切換工作程序時背景回合仍在執行；側邊欄工作階段清單會自動開啟或切換到該工作階段所在資料夾的工作程序。",
                )).size(11.4).color(pal.dim)));
                ui.add_space(20.0);
            });
        });

        if new_worker {
            self.open_file_picker(ctx, crate::app::PickerMode::NewWorker, self.home.clone());
        }
        if let Some(act) = action {
            match act {
                WorkerAction::Switch(id) => self.switch_worker(ctx, id),
                WorkerAction::NewSession(id) => {
                    if id != self.active_worker {
                        self.switch_worker(ctx, id);
                    }
                    self.view = crate::app::View::Chat;
                    self.new_session(ctx);
                }
                WorkerAction::Close(id) => {
                    let was_active = id == self.active_worker;
                    self.close_worker(ctx, id);
                    if was_active {
                        self.view = crate::app::View::Workers;
                    }
                }
                WorkerAction::OpenSession { cwd, path } => self.resume_session(ctx, path, cwd),
            }
        }
    }

    pub fn render_agents_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        ScrollArea::vertical().id_salt("agents-page").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(26.0);
            crate::pages::page_column(ui, 1140.0, |ui| {
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((header_w - 150.0).max(240.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Agents", "智能体", "智慧體")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(
                            ui,
                            tr(
                                lang,
                                "Live subagents, daemon-managed background jobs, active collab hosts and omp stream.",
                                "实时子智能体、守护进程管理的后台作业、活动的协作宿主与 omp stream。",
                                "即時子智慧體、守護程序管理的背景作業、活動的協作主機與 omp stream。",
                            ),
                            13.2,
                            pal.muted,
                            820.0,
                        );
                    });
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(ui, Some(Icon::Refresh), tr(lang, "Refresh", "刷新", "重新整理"), ButtonKind::Secondary, true).clicked() {
                            self.agents.loaded_jobs = false;
                            self.agents.loaded_collab = false;
                            self.load_agents_cli(ctx);
                            self.request_subagents(ctx);
                        }
                    });
                });
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    for (tab, en, cn, tw) in [
                        (AgentsTab::Subagents, "Subagents", "子智能体", "子智慧體"),
                        (AgentsTab::Jobs, "Background jobs", "后台作业", "背景作業"),
                        (AgentsTab::Collab, "Collab", "协作", "協作"),
                        (AgentsTab::Stream, "Stream", "直播", "直播"),
                    ] {
                        let active = self.agents.tab == tab;
                        if crate::settings::segment_button_pub(ui, &pal, tr(lang, en, cn, tw), active).clicked() {
                            self.agents.tab = tab;
                            if tab == AgentsTab::Jobs && !self.agents.loaded_jobs && !self.agents.jobs_loading {
                                self.agents.jobs_loading = true;
                                self.spawn_cli_value(ctx, "agents_jobs", vec!["ps".into(), "list".into(), "--json".into(), "--all".into()], 20);
                            }
                            if tab == AgentsTab::Collab && !self.agents.loaded_collab && !self.agents.collab_loading {
                                self.agents.collab_loading = true;
                                self.spawn_cli_value(ctx, "collab_list", vec!["collab".into(), "list".into(), "--json".into()], 15);
                            }
                        }
                    }
                });
                ui.add_space(14.0);
                match self.agents.tab {
                    AgentsTab::Subagents => self.render_subagents_tab(ui, ctx),
                    AgentsTab::Jobs => self.render_jobs_tab(ui, ctx),
                    AgentsTab::Collab => self.render_collab_tab(ui, ctx),
                    AgentsTab::Stream => self.render_stream_tab(ui, ctx),
                }
                ui.add_space(24.0);
            });
        });
    }

    fn render_subagents_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if let Some(err) = self.agents.error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(12.2).color(pal.red)));
            ui.add_space(8.0);
        }
        if let Some(id) = self.agents.transcript_id.clone() {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 230))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(13))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(format!("{} · {id}", tr(lang, "Subagent transcript", "子智能体对话记录", "子智慧體對話記錄"))).size(13.0).color(pal.text)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::X, false, true, tr(lang, "Close transcript", "关闭对话记录", "關閉對話記錄")).clicked() {
                                self.agents.transcript_id = None;
                            }
                        });
                    });
                    ui.add_space(6.0);
                    if self.agents.transcript_loading {
                        ui.horizontal(|ui| {
                            widgets::spinner(ui, 14.0);
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Loading transcript…", "正在加载对话记录…", "正在載入對話記錄…")).size(11.6).color(pal.muted)));
                        });
                    }
                    if let Some(err) = &self.agents.transcript_error {
                        ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
                    }
                    ScrollArea::vertical().id_salt("subagent-transcript").max_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                        for m in &self.agents.transcript {
                            let role = m.get("role").and_then(Value::as_str).unwrap_or("message");
                            let text = message_text(m);
                            if text.trim().is_empty() {
                                continue;
                            }
                            ui.add(egui::Label::new(RichText::new(role.to_uppercase()).font(pal.mono(10.2)).color(pal.dim)));
                            ui.add(egui::Label::new(RichText::new(truncate_chars(&text, 1200)).size(12.2).color(pal.text2)));
                            ui.add_space(6.0);
                        }
                    });
                });
            ui.add_space(12.0);
        }
        if self.agents.subagents.is_empty() {
            crate::widgets::empty_state(
                ui,
                Icon::Agents,
                tr(lang, "No running subagents", "没有运行中的子智能体", "沒有執行中的子智慧體"),
                tr(lang, "Subagents spawned by task calls appear here while they run.", "由 task 调用生成的子智能体会在运行期间显示在这里。", "由 task 呼叫生成的子智慧體會在執行期間顯示在這裡。"),
            );
            return;
        }
        let items = self.agents.subagents.clone();
        for s in &items {
            let id = s.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let agent = s.get("agent").and_then(Value::as_str).unwrap_or("agent");
            let status = s.get("status").and_then(Value::as_str).unwrap_or("running");
            let desc = s
                .get("description")
                .or_else(|| s.get("task"))
                .or_else(|| s.get("assignment"))
                .and_then(Value::as_str)
                .unwrap_or("");
            let color = match status {
                "running" => pal.blue,
                "completed" | "done" => pal.green,
                "error" | "failed" => pal.red,
                _ => pal.amber,
            };
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(13))
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(agent).size(13.6).color(pal.text)));
                                badge(ui, status, color);
                                ui.add(egui::Label::new(RichText::new(&id).font(pal.mono(10.4)).color(pal.dim)));
                            });
                            if !desc.is_empty() {
                                ui.add_space(2.0);
                                ui.add(egui::Label::new(RichText::new(truncate_chars(desc, 220)).size(11.8).color(pal.muted)).truncate());
                            }
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Danger, true).clicked() {
                                self.send_rpc(
                                    ctx,
                                    json!({"type": "cancel_subagent", "subagentId": id}),
                                    RpcKind::SubagentCancel { id: id.clone() },
                                    15000,
                                );
                            }
                            if button(ui, tr(lang, "Steer", "引导", "引導"), ButtonKind::Secondary, true).clicked() {
                                self.agents.steer_for = if self.agents.steer_for.as_deref() == Some(id.as_str()) {
                                    None
                                } else {
                                    Some(id.clone())
                                };
                                self.agents.steer_text.clear();
                            }
                            if button(ui, tr(lang, "Transcript", "对话记录", "對話記錄"), ButtonKind::Secondary, true).clicked() {
                                self.open_subagent_transcript(ctx, id.clone());
                            }
                        });
                    });
                });
            if self.agents.steer_for.as_deref() == Some(id.as_str()) {
                ui.add_space(6.0);
                let mut text = std::mem::take(&mut self.agents.steer_text);
                let mut send = false;
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    let w = (ui.available_width() - 110.0).max(160.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(11, 10, 18))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 6))
                        .show(ui, |ui| {
                            ui.set_width(w);
                            ui.add(
                                TextEdit::singleline(&mut text)
                                    .frame(egui::Frame::NONE)
                                    .desired_width((w - 20.0).max(120.0))
                                    .font(pal.body(13.0))
                                    .hint_text(RichText::new(tr(lang, "Message to this subagent…", "给此子智能体的消息…", "給此子智慧體的訊息…")).size(12.6).color(pal.dim))
                                    .text_color(pal.text),
                            );
                        });
                    if button(ui, tr(lang, "Send", "发送", "傳送"), ButtonKind::Primary, !text.trim().is_empty()).clicked() {
                        send = true;
                    }
                });
                if send {
                    self.send_rpc(
                        ctx,
                        json!({"type": "steer_subagent", "subagentId": id, "message": text.trim()}),
                        RpcKind::SubagentSteer,
                        15000,
                    );
                    self.agents.steer_for = None;
                } else {
                    self.agents.steer_text = text;
                }
            }
            ui.add_space(8.0);
        }
    }

    fn render_jobs_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if self.agents.jobs_loading {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 15.0);
                ui.add(egui::Label::new(RichText::new(tr(lang, "Reading daemon jobs…", "正在读取守护进程作业…", "正在讀取守護程序作業…")).size(12.0).color(pal.muted)));
            });
        }
        if let Some(err) = self.agents.jobs_error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
        }
        if self.agents.jobs.is_empty() && !self.agents.jobs_loading {
            crate::widgets::empty_state(
                ui,
                Icon::Bolt,
                tr(lang, "No background jobs", "没有后台作业", "沒有背景作業"),
                tr(lang, "Services and processes supervised by the omp daemon appear here.", "由 omp 守护进程监管的服务与进程会显示在这里。", "由 omp 守護程序監管的服務與程序會顯示在這裡。"),
            );
        }
        let jobs = self.agents.jobs.clone();
        for job in &jobs {
            let id = job.get("id").and_then(Value::as_str).unwrap_or("").to_string();
            let label = job
                .get("label")
                .or_else(|| job.get("key"))
                .and_then(Value::as_str)
                .unwrap_or("unit");
            let kind = job.get("kind").and_then(Value::as_str).unwrap_or("");
            let state = job.get("state").and_then(Value::as_str).unwrap_or("");
            let pids: Vec<String> = job
                .get("pids")
                .and_then(Value::as_array)
                .map(|a| a.iter().filter_map(|v| v.as_u64().map(|n| n.to_string())).collect())
                .unwrap_or_default();
            let color = match state {
                "ready" | "running" => pal.green,
                "failed" | "error" => pal.red,
                "stopped" => pal.dim,
                _ => pal.amber,
            };
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(13))
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(label).size(13.6).color(pal.text)));
                                badge(ui, state, color);
                                if !kind.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(kind).font(pal.mono(10.4)).color(pal.dim)));
                                }
                            });
                            let meta = if pids.is_empty() {
                                format!("id {id}")
                            } else {
                                format!("id {id} · pid {}", pids.join(", "))
                            };
                            ui.add(egui::Label::new(RichText::new(meta).font(pal.mono(10.4)).color(pal.dim)).truncate());
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Kill", "强杀", "強制終止"), ButtonKind::Danger, true).clicked() {
                                self.spawn_cli_action(ctx, "job_action", vec!["ps".into(), "kill".into(), id.clone()]);
                            }
                            if button(ui, tr(lang, "Stop", "停止", "停止"), ButtonKind::Secondary, true).clicked() {
                                self.spawn_cli_action(ctx, "job_action", vec!["ps".into(), "stop".into(), id.clone()]);
                            }
                            if button(ui, tr(lang, "Restart", "重启", "重新啟動"), ButtonKind::Secondary, true).clicked() {
                                self.spawn_cli_action(ctx, "job_action", vec!["ps".into(), "restart".into(), id.clone()]);
                            }
                            if button(ui, tr(lang, "Logs", "日志", "記錄"), ButtonKind::Secondary, true).clicked() {
                                self.agents.job_log_loading = true;
                                self.spawn_cli_text(
                                    ctx,
                                    &format!("job_log:{id}"),
                                    vec!["ps".into(), "logs".into(), id.clone(), "-n".into(), "200".into()],
                                    20,
                                );
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }
        if let Some((id, text)) = self.agents.job_log.clone() {
            ui.add_space(4.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(10, 9, 16))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(format!("{} · {id}", tr(lang, "Job log", "作业日志", "作業記錄"))).size(12.4).color(pal.text2)));
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(ui, Icon::X, false, true, tr(lang, "Close log", "关闭日志", "關閉記錄")).clicked() {
                                self.agents.job_log = None;
                            }
                        });
                    });
                    ui.add_space(4.0);
                    if self.agents.job_log_loading {
                        widgets::spinner(ui, 14.0);
                    } else {
                        ScrollArea::vertical().id_salt("job-log").max_height(260.0).auto_shrink([false, false]).show(ui, |ui| {
                            ui.add(egui::Label::new(RichText::new(text).font(pal.mono(11.2)).color(pal.text2)).selectable(true));
                        });
                    }
                });
        }
    }

    fn render_collab_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        ui.horizontal_wrapped(|ui| {
            if button(ui, tr(lang, "Refresh hosts", "刷新宿主", "重新整理主機"), ButtonKind::Secondary, true).clicked() {
                self.agents.collab_loading = true;
                self.spawn_cli_value(ctx, "collab_list", vec!["collab".into(), "list".into(), "--json".into()], 15);
            }
            if button(ui, tr(lang, "Start collab host", "启动协作宿主", "啟動協作主機"), ButtonKind::Primary, self.session.is_some() && !self.chat.closed).clicked() {
                self.run_slash(ctx, "/collab");
            }
            if button(ui, tr(lang, "Join with link…", "通过链接加入…", "透過連結加入…"), ButtonKind::Secondary, self.session.is_some() && !self.chat.closed).clicked() {
                self.composer = "/join ".into();
                self.composer_cursor = self.composer.chars().count();
                self.focus_composer = true;
                self.slash_dismissed = false;
                self.view = crate::app::View::Chat;
            }
        });
        ui.add_space(10.0);
        if self.agents.collab_loading {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 15.0);
                ui.add(egui::Label::new(RichText::new(tr(lang, "Reading collab hosts…", "正在读取协作宿主…", "正在讀取協作主機…")).size(12.0).color(pal.muted)));
            });
        }
        if let Some(err) = self.agents.collab_error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
        }
        if let Some(link) = self.agents.collab_link.clone() {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(17, 16, 27, 220))
                .stroke(Stroke::new(1.0, alpha(pal.accent, 90)))
                .corner_radius(CornerRadius::same(11))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Collab link", "协作链接", "協作連結")).size(11.6).color(pal.muted)));
                        if button(ui, tr(lang, "Open", "打开", "開啟"), ButtonKind::Ghost, true).clicked() {
                            let _ = webbrowser::open(&link);
                        }
                        if button(ui, tr(lang, "Copy", "复制", "複製"), ButtonKind::Ghost, true).clicked() {
                            ui.ctx().copy_text(link.clone());
                            self.toast(tr(lang, "Link copied", "链接已复制", "連結已複製"), ToastKind::Success);
                        }
                    });
                    ui.add(egui::Label::new(RichText::new(link).font(pal.mono(10.8)).color(pal.text2)).selectable(true));
                });
            ui.add_space(8.0);
        }
        if self.agents.collab_hosts.is_empty() && !self.agents.collab_loading {
            crate::widgets::empty_state(
                ui,
                Icon::Globe,
                tr(lang, "No active collab hosts", "没有活动的协作宿主", "沒有活動的協作主機"),
                tr(lang, "Run /collab in the composer or enable collab.autoStart in omp settings.", "在输入框运行 /collab，或在 omp 设置中启用 collab.autoStart。", "在輸入框執行 /collab，或在 omp 設定中啟用 collab.autoStart。"),
            );
            return;
        }
        let hosts = self.agents.collab_hosts.clone();
        for h in &hosts {
            let id = h
                .get("instanceId")
                .or_else(|| h.get("id"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            let pid = h.get("pid").and_then(Value::as_u64).unwrap_or(0);
            let name = h
                .get("displayName")
                .or_else(|| h.get("name"))
                .or_else(|| h.get("cwd"))
                .and_then(Value::as_str)
                .unwrap_or("collab host");
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(13))
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(name).size(13.4).color(pal.text)));
                            ui.add(egui::Label::new(RichText::new(format!("pid {pid} · {id}")).font(pal.mono(10.4)).color(pal.dim)));
                        });
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Control link", "控制链接", "控制連結"), ButtonKind::Secondary, !id.is_empty()).clicked() {
                                self.spawn_cli_text(ctx, "collab_link", vec!["collab".into(), "link".into(), id.clone()], 15);
                            }
                            if button(ui, tr(lang, "View link", "只读链接", "唯讀連結"), ButtonKind::Secondary, !id.is_empty()).clicked() {
                                self.spawn_cli_text(ctx, &format!("collab_link_view:{id}"), vec!["collab".into(), "link".into(), id.clone(), "--view".into()], 15);
                            }
                        });
                    });
                });
            ui.add_space(8.0);
        }
    }

    // -------------------------------------------------------------------------
    // omp stream console
    // -------------------------------------------------------------------------

    fn pump_stream_reader<R: std::io::Read + Send + 'static>(
        reader: R,
        log: Arc<Mutex<VecDeque<String>>>,
        running: Option<Arc<AtomicBool>>,
    ) {
        for line in BufReader::new(reader).lines().map_while(Result::ok) {
            let line = line.replace('\r', "");
            if let Ok(mut q) = log.lock() {
                q.push_back(line);
                while q.len() > 500 {
                    q.pop_front();
                }
            }
        }
        if let Some(running) = running {
            running.store(false, Ordering::SeqCst);
        }
    }

    fn stream_log_snapshot(&self) -> Vec<String> {
        self.agents
            .stream
            .log
            .lock()
            .map(|q| q.iter().cloned().collect())
            .unwrap_or_default()
    }

    pub(crate) fn start_stream(&mut self, ctx: &egui::Context) {
        self.stop_stream();
        self.agents.stream.error = None;
        self.agents.stream.live_url = None;
        if let Ok(mut q) = self.agents.stream.log.lock() {
            q.clear();
        }
        let title = if self.agents.stream.title.trim().is_empty() {
            crate::app::worker_name(&self.session_cwd)
        } else {
            self.agents.stream.title.trim().to_string()
        };
        if title.chars().count() > crate::ompcast::TITLE_MAX {
            self.agents.stream.error = Some(format!(
                "title must be at most {} characters",
                crate::ompcast::TITLE_MAX
            ));
            return;
        }
        let mut cmd = Command::new(&self.omp);
        cmd.arg("stream")
            .arg("--no-tui")
            .arg("--title")
            .arg(&title)
            .current_dir(&self.session_cwd)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        crate::omp::prepare_child(&mut cmd);
        match cmd.spawn() {
            Ok(mut child) => {
                let tracked = match crate::omp::track_child(&child) {
                    Ok(guard) => guard,
                    Err(e) => {
                        let _ = child.kill();
                        let _ = child.wait();
                        self.agents.stream.error = Some(format!("could not start `omp stream`: {e}"));
                        return;
                    }
                };
                let stdin = child.stdin.take();
                let stdout = child.stdout.take();
                let stderr = child.stderr.take();
                let log = self.agents.stream.log.clone();
                let running = self.agents.stream.running.clone();
                running.store(true, Ordering::SeqCst);
                if let Some(out) = stdout {
                    let log = log.clone();
                    let running = running.clone();
                    std::thread::spawn(move || Self::pump_stream_reader(out, log, Some(running)));
                }
                if let Some(err) = stderr {
                    let log = log.clone();
                    std::thread::spawn(move || Self::pump_stream_reader(err, log, None));
                }
                self.agents.stream.stdin = stdin;
                self.agents.stream.tracked = Some(tracked);
                if let Ok(mut slot) = self.agents.stream.child.lock() {
                    *slot = Some(child);
                }
                ctx.request_repaint();
            }
            Err(e) => {
                self.agents.stream.error = Some(format!("could not start `omp stream`: {e}"));
            }
        }
    }

    pub(crate) fn stop_stream(&mut self) {
        self.stop_stream_inner(false);
    }

    pub(crate) fn stop_stream_blocking(&mut self) {
        self.stop_stream_inner(true);
    }

    fn stop_stream_inner(&mut self, blocking: bool) {
        self.agents.stream.stdin.take();
        let tracked = self.agents.stream.tracked.take();
        self.agents.stream.running.store(false, Ordering::SeqCst);
        let Some(mut child) = self
            .agents
            .stream
            .child
            .lock()
            .ok()
            .and_then(|mut slot| slot.take())
        else {
            return;
        };
        if blocking {
            if let Some(guard) = tracked.as_ref() {
                guard.terminate();
            }
            let _ = child.kill();
            let _ = child.wait();
        } else {
            // Kill/wait off the UI thread so a stuck `omp stream` can never freeze Nyx.
            std::thread::spawn(move || {
                if let Some(guard) = tracked.as_ref() {
                    guard.terminate();
                }
                let _ = child.kill();
                let _ = child.wait();
            });
        }
    }

    fn poll_stream(&mut self) {
        let lines = self.stream_log_snapshot();
        if let Some(url) = lines
            .iter()
            .rev()
            .find_map(|line| line.trim().strip_prefix("live: ").map(str::to_string))
        {
            self.agents.stream.live_url = Some(url);
        }
    }

    fn render_stream_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        self.poll_stream();
        let running = self.agents.stream.running.load(Ordering::SeqCst);
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(13))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(tr(lang, "Public stream", "公开直播", "公開直播")).font(pal.display(16.0)).color(pal.text)));
                    if running {
                        badge(ui, tr(lang, "LIVE", "直播中", "直播中"), pal.red);
                    }
                });
                ui.add_space(4.0);
                widgets::paragraph(
                    ui,
                    tr(
                        lang,
                        "Runs `omp stream --no-tui` for the current workspace. It broadcasts this stream console and chat to your live.omp.sh channel using your Stencil login; start/stop it here and type chat lines below.",
                        "在当前工作区运行 `omp stream --no-tui`。它使用你的 Stencil 登录把直播控制台与聊天广播到 live.omp.sh 频道；可在此启动/停止，并在下方输入聊天内容。",
                        "在目前工作區執行 `omp stream --no-tui`。它使用你的 Stencil 登入把直播控制台與聊天廣播到 live.omp.sh 頻道；可在此啟動/停止，並在下方輸入聊天內容。",
                    ),
                    11.8,
                    pal.muted,
                    ui.available_width(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let title_w = (ui.available_width() - 220.0).clamp(160.0, 420.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(10, 9, 16))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(9, 6))
                        .show(ui, |ui| {
                            ui.set_width(title_w);
                            ui.add_enabled(
                                !running,
                                TextEdit::singleline(&mut self.agents.stream.title)
                                    .id_salt("stream-title")
                                    .frame(egui::Frame::NONE)
                                    .desired_width(f32::INFINITY)
                                    .font(pal.mono(11.4))
                                    .hint_text(RichText::new(tr(lang, "Stream title", "直播标题", "直播標題")).color(pal.dim))
                                    .text_color(pal.text),
                            );
                        });
                    if running {
                        if button(ui, tr(lang, "Stop stream", "停止直播", "停止直播"), ButtonKind::Danger, true).clicked() {
                            self.stop_stream();
                        }
                    } else if button(ui, tr(lang, "Start stream", "开始直播", "開始直播"), ButtonKind::Primary, true).clicked() {
                        self.start_stream(ctx);
                    }
                    if running {
                        widgets::spinner(ui, 14.0);
                    }
                });
                if let Some(err) = self.agents.stream.error.clone() {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
                }
                if let Some(url) = self.agents.stream.live_url.clone() {
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(&url).font(pal.mono(11.2)).color(pal.accent2)).selectable(true));
                        if button(ui, tr(lang, "Copy", "复制", "複製"), ButtonKind::Ghost, true).clicked() {
                            ctx.copy_text(url.clone());
                        }
                        if button(ui, tr(lang, "Open", "打开", "開啟"), ButtonKind::Ghost, true).clicked() {
                            let _ = webbrowser::open(&url);
                        }
                    });
                }
                ui.add_space(8.0);
                let lines = self.stream_log_snapshot();
                egui::Frame::new()
                    .fill(Color32::from_rgb(8, 8, 13))
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(10))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ScrollArea::vertical()
                            .id_salt("stream-log")
                            .max_height(320.0)
                            .stick_to_bottom(true)
                            .show(ui, |ui| {
                                if lines.is_empty() {
                                    ui.add(egui::Label::new(
                                        RichText::new(if running {
                                            tr(lang, "Waiting for stream server…", "正在等待直播服务器…", "正在等待直播伺服器…")
                                        } else {
                                            tr(lang, "Stream output appears here.", "直播输出会显示在这里。", "直播輸出會顯示在這裡。")
                                        })
                                        .size(11.6)
                                        .color(pal.muted),
                                    ));
                                } else {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(lines.join("\n"))
                                                .font(pal.mono(11.0))
                                                .color(pal.text2),
                                        )
                                        .selectable(true),
                                    );
                                }
                            });
                    });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let send_w = (ui.available_width() - 110.0).clamp(160.0, 560.0);
                    let resp = ui.add_enabled(
                        running,
                        TextEdit::singleline(&mut self.agents.stream.chat)
                            .id_salt("stream-chat")
                            .desired_width(send_w)
                            .font(pal.body(12.4))
                            .hint_text(RichText::new(tr(lang, "Chat as the stream user…", "以直播用户身份发送聊天…", "以直播使用者身分傳送聊天…")).color(pal.dim))
                            .text_color(pal.text),
                    );
                    if resp.lost_focus() && ctx.input(|i| i.key_pressed(Key::Enter)) {
                        if let Some(stdin) = self.agents.stream.stdin.as_mut() {
                            let line = self.agents.stream.chat.trim().to_string();
                            if !line.is_empty() {
                                let _ = writeln!(stdin, "{line}");
                                let _ = stdin.flush();
                                self.agents.stream.chat.clear();
                            }
                        }
                    }
                    if button(ui, tr(lang, "Send", "发送", "傳送"), ButtonKind::Primary, running && !self.agents.stream.chat.trim().is_empty()).clicked() {
                        if let Some(stdin) = self.agents.stream.stdin.as_mut() {
                            let line = self.agents.stream.chat.trim().to_string();
                            let _ = writeln!(stdin, "{line}");
                            let _ = stdin.flush();
                            self.agents.stream.chat.clear();
                        }
                    }
                });
            });
        if running {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    // -------------------------------------------------------------------------
    // Live voice + dictation
    // -------------------------------------------------------------------------

    pub(crate) fn stt_enabled(&self) -> bool {
        if !self.omp_supports_config("stt.enabled") {
            return false;
        }
        self.settings
            .omp_all
            .get("stt.enabled")
            .and_then(|v| v.get("value"))
            .and_then(Value::as_bool)
            .unwrap_or(self.chat.dictation_available)
    }

    pub(crate) fn start_voice_input(&mut self, ctx: &egui::Context) {
        if !self.omp_supports_config("stt.enabled") {
            self.toast(
                tr(
                    self.lang,
                    "This omp version does not expose speech-to-text settings",
                    "当前 omp 版本不提供语音输入设置",
                    "目前 omp 版本不提供語音輸入設定",
                ),
                ToastKind::Warning,
            );
            return;
        }
        if self.dictation.transcribing || self.pending_voice_start {
            return;
        }
        if self.dictation.active || self.dictation.starting {
            self.toggle_dictation(ctx);
            return;
        }
        if self.stt_enabled() {
            self.toggle_dictation(ctx);
            return;
        }
        if self.settings.omp_saving.contains("stt.enabled") {
            return;
        }
        // omp reads stt.enabled from its config when a dictation controller starts, so save
        // the setting and begin dictation on the same worker without restarting the session.
        self.pending_voice_start = true;
        self.pending_voice_after = None;
        self.voice_enable_retries = 0;
        self.toast(
            tr(self.lang, "Enabling speech-to-text…", "正在启用语音输入…", "正在啟用語音輸入…"),
            ToastKind::Info,
        );
        self.spawn_set_setting(ctx, "stt.enabled".into(), Some("true".into()));
    }

    /// Start the queued dictation once the worker/session is ready and stt.enabled is on.
    pub(crate) fn maybe_start_pending_voice(&mut self, ctx: &egui::Context) {
        if !self.pending_voice_start {
            return;
        }
        if let Some(at) = self.pending_voice_after {
            let now = Instant::now();
            if now < at {
                ctx.request_repaint_after(at - now);
                return;
            }
            self.pending_voice_after = None;
        }
        if self.session.is_none()
            || self.starting
            || !self.chat.ready
            || !self.bootstrap_started
            || self.chat.closed
            || self.dictation.starting
            || self.dictation.active
            || self.dictation.transcribing
        {
            return;
        }
        if !self.stt_enabled() {
            if !self.settings.omp_saving.contains("stt.enabled") {
                self.pending_voice_start = false;
                self.pending_voice_after = None;
                self.voice_enable_retries = 0;
                self.toast(
                    tr(self.lang, "Speech-to-text is still disabled in omp settings", "omp 设置中的语音输入仍未启用", "omp 設定中的語音輸入仍未啟用"),
                    ToastKind::Warning,
                );
            }
            return;
        }
        self.pending_voice_start = false;
        self.toggle_dictation(ctx);
    }

    pub(crate) fn toggle_dictation(&mut self, ctx: &egui::Context) {
        if self.dictation.transcribing {
            return;
        }
        if self.dictation.model_setup_active {
            self.cancel_speech_setup();
            return;
        }
        if self.dictation.active || self.dictation.starting {
            self.send_rpc(ctx, json!({"type": "dictation_stop"}), RpcKind::DictationStop, 0);
        } else {
            self.prepare_speech_then_dictate(ctx);
        }
    }

    /// Ensure the speech model is present before asking omp to open the microphone.
    /// Running `omp setup speech` ourselves gives us a real download percentage and
    /// lets the model/runtime live in Nyx's configurable model directory.
    fn prepare_speech_then_dictate(&mut self, ctx: &egui::Context) {
        if self.session.is_none() || self.chat.closed {
            self.toast(
                tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"),
                ToastKind::Warning,
            );
            return;
        }
        let model_dir = crate::model_store::resolve_model_dir(&self.cfg.model_dir);
        if let Err(e) = crate::model_store::ensure_links(&self.agent_dir, &model_dir) {
            self.toast(
                format!("{}: {e}", tr(self.lang, "Speech model directory", "语音模型目录", "語音模型目錄")),
                ToastKind::Error,
            );
            return;
        }
        self.speech_setup_id = self.speech_setup_id.wrapping_add(1);
        let id = self.speech_setup_id;
        let cancel = Arc::new(AtomicBool::new(false));
        self.speech_setup_cancel = Some(cancel.clone());
        self.dictation = DictationState {
            starting: true,
            model_setup_active: true,
            model_path: crate::model_store::display_path(&model_dir),
            model_label: tr(
                self.lang,
                "Checking speech model…",
                "正在检查语音模型…",
                "正在檢查語音模型…",
            )
            .into(),
            ..DictationState::default()
        };
        let omp = self.omp.clone();
        let cwd = self.session_cwd.clone();
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let result = match crate::speech::check_ready(&omp, &cwd) {
                Ok(true) if cancel.load(Ordering::SeqCst) => Err("cancelled".into()),
                Ok(true) => Ok(()),
                Ok(false) if cancel.load(Ordering::SeqCst) => Err("cancelled".into()),
                Ok(false) => {
                    let tx_progress = tx.clone();
                    let repaint_progress = repaint.clone();
                    crate::speech::download_model(&omp, &cwd, cancel, move |progress| {
                        let _ = tx_progress.send(crate::app::BgEvent::SpeechProgress { id, progress });
                        repaint_progress.request_repaint();
                    })
                }
                Err(e) => Err(e),
            };
            let _ = tx.send(crate::app::BgEvent::SpeechPrepared { id, result });
            repaint.request_repaint();
        });
    }

    pub(crate) fn cancel_speech_setup(&mut self) {
        if let Some(cancel) = self.speech_setup_cancel.take() {
            cancel.store(true, Ordering::SeqCst);
        }
        self.speech_setup_id = self.speech_setup_id.wrapping_add(1);
        if self.dictation.model_setup_active {
            self.dictation = DictationState::default();
        }
    }

    pub(crate) fn begin_dictation_capture(&mut self, ctx: &egui::Context) {
        let capture = format!("nyx-{}", now_stamp());
        self.dictation.starting = true;
        self.dictation.active = false;
        self.dictation.transcribing = false;
        self.dictation.model_setup_active = false;
        self.dictation.model_percent = None;
        self.dictation.model_label.clear();
        self.dictation.transcript.clear();
        self.dictation.capture_id = Some(capture.clone());
        self.send_rpc(
            ctx,
            json!({"type": "dictation_start", "captureId": capture}),
            RpcKind::DictationStart,
            0,
        );
    }

    pub(crate) fn toggle_live(&mut self, ctx: &egui::Context) {
        if self.live.active || self.live.starting {
            self.send_rpc(ctx, json!({"type": "live_stop"}), RpcKind::LiveStop, 20000);
        } else {
            self.live.starting = true;
            self.live.error = None;
            self.live.phase = "connecting".into();
            self.live.transcripts.clear();
            self.send_rpc(ctx, json!({"type": "live_start"}), RpcKind::LiveStart, 0);
        }
    }

    pub(crate) fn on_dictation_start(&mut self) {
        self.dictation.starting = false;
        self.dictation.active = true;
        self.dictation.transcribing = false;
        self.dictation.model_setup_active = false;
        self.dictation.model_percent = None;
        self.dictation.model_label.clear();
        self.pending_voice_after = None;
        self.voice_enable_retries = 0;
    }

    pub(crate) fn on_dictation_stop(&mut self, data: &Value) {
        self.dictation.starting = false;
        self.dictation.active = false;
        self.dictation.transcribing = false;
        self.dictation.capture_id = None;
        self.dictation.model_setup_active = false;
        self.dictation.model_percent = None;
        self.dictation.model_label.clear();
        if let Some(text) = data.get("text").and_then(Value::as_str) {
            self.append_dictation_text(text);
        }
        self.dictation.transcript.clear();
    }

    fn append_dictation_text(&mut self, text: &str) {
        let text = text.trim();
        if text.is_empty() || self.composer.ends_with(text) {
            return;
        }
        if !self.composer.is_empty() && !self.composer.ends_with(' ') && !self.composer.ends_with('\n') {
            self.composer.push(' ');
        }
        self.composer.push_str(text);
        self.focus_composer = true;
    }

    /// Compact status strip while a draft-only dictation capture is active.
    pub(crate) fn render_dictation_strip(&mut self, ui: &mut Ui) {
        let model_setup = self.dictation.model_setup_active;
        if !self.dictation.active
            && !self.dictation.starting
            && !self.dictation.transcribing
            && !model_setup
            && self.dictation.transcript.is_empty()
        {
            return;
        }
        let pal = self.pal;
        let lang = self.lang;
        let percent = self.dictation.model_percent;
        let model_label = self.dictation.model_label.clone();
        let model_path = self.dictation.model_path.clone();
        let preview = if !self.dictation.transcript.trim().is_empty() {
            truncate_chars(&self.dictation.transcript, 160)
        } else if self.dictation.transcribing || model_setup {
            String::new()
        } else {
            tr(lang, "Speak now…", "请开始说话…", "請開始說話…").to_string()
        };
        let label = if model_setup {
            if let Some(pct) = percent {
                format!(
                    "{} · {:.0}%",
                    tr(lang, "Speech model · downloading", "语音模型 · 正在下载", "語音模型 · 正在下載"),
                    pct
                )
            } else {
                tr(lang, "Speech model · preparing…", "语音模型 · 正在准备…", "語音模型 · 正在準備…").to_string()
            }
        } else if self.dictation.transcribing {
            tr(lang, "Dictation · transcribing…", "听写 · 正在转写…", "聽寫 · 正在轉寫…").to_string()
        } else if self.dictation.starting {
            tr(lang, "Dictation · preparing microphone…", "听写 · 正在准备麦克风…", "聽寫 · 正在準備麥克風…").to_string()
        } else {
            tr(lang, "Dictation · listening", "听写 · 正在收音", "聽寫 · 正在收音").to_string()
        };
        let recording = self.dictation.active;
        let transcribing = self.dictation.transcribing;
        let animate = !self.cfg.reduce_motion;
        egui::Frame::new()
            .fill(alpha(pal.surface, 235))
            .stroke(Stroke::new(1.0, alpha(pal.accent, 80)))
            .corner_radius(CornerRadius::same(10))
            .inner_margin(Margin::symmetric(10, 7))
            .show(ui, |ui| {
                let width = (ui.available_width() - 20.0).max(160.0);
                ui.set_width(width);
                ui.horizontal_wrapped(|ui| {
                    ui.add(egui::Label::new(RichText::new(label).size(11.4).color(pal.accent2)));
                    if !preview.is_empty() {
                        ui.add(egui::Label::new(RichText::new(preview).size(11.4).color(pal.muted)).truncate());
                    }
                });
                if model_setup {
                    ui.add_space(5.0);
                    if let Some(pct) = percent {
                        widgets::progress_bar(ui, width.max(120.0), (pct / 100.0).clamp(0.0, 1.0), pal.accent);
                        ui.add_space(4.0);
                    }
                    if !model_label.is_empty() {
                        ui.add(
                            egui::Label::new(RichText::new(model_label).size(10.7).color(pal.text2))
                                .wrap(),
                        );
                        ui.add_space(2.0);
                    }
                    ui.horizontal_wrapped(|ui| {
                        ui.add(egui::Label::new(
                            RichText::new(tr(lang, "Download folder:", "下载路径：", "下載路徑："))
                                .size(10.6)
                                .color(pal.muted),
                        ));
                        ui.add(
                            egui::Label::new(RichText::new(model_path).font(pal.mono(10.4)).color(pal.text2))
                                .selectable(true)
                                .wrap(),
                        );
                    });
                    ui.add_space(2.0);
                    ui.add(
                        egui::Label::new(
                            RichText::new(tr(
                                lang,
                                "The first use downloads the selected speech model. Click the microphone again to cancel.",
                                "首次使用会下载所选语音模型。再次点击麦克风可取消。",
                                "首次使用會下載所選語音模型。再次點擊麥克風可取消。",
                            ))
                            .size(10.4)
                            .color(pal.dim),
                        )
                        .wrap(),
                    );
                } else if recording || self.dictation.starting || transcribing {
                    ui.add_space(3.0);
                    draw_voice_waveform(ui, &pal, width, recording, transcribing, animate);
                }
            });
        ui.add_space(6.0);
    }

    pub(crate) fn on_live_start(&mut self, _data: &Value) {
        self.live.starting = false;
        self.live.active = true;
        if self.live.phase.is_empty() {
            self.live.phase = "active".into();
        }
    }

    pub(crate) fn on_live_stop(&mut self) {
        self.live.starting = false;
        self.live.active = false;
        self.live.phase.clear();
        self.live.input = 0.0;
        self.live.output = 0.0;
    }

    pub(crate) fn on_live_mute(&mut self, data: &Value) {
        if let Some(m) = data.get("muted").and_then(Value::as_bool) {
            self.live.muted = m;
        } else {
            self.live.muted = !self.live.muted;
        }
    }

    /// Compact live-voice strip rendered above the composer.
    pub fn render_live_strip(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        if !self.live.active && !self.live.starting && self.live.error.is_none() && self.live.transcripts.is_empty() {
            return;
        }
        let pal = self.pal;
        let lang = self.lang;
        let w = ui.available_width();
        let mut mute = false;
        let mut stop = false;
        let mut dismiss = false;
        egui::Frame::new()
            .fill(alpha(pal.surface, 235))
            .stroke(Stroke::new(1.0, alpha(pal.accent, 90)))
            .corner_radius(CornerRadius::same(12))
            .inner_margin(Margin::symmetric(12, 8))
            .show(ui, |ui| {
                ui.set_width((w - 24.0).max(200.0));
                ui.horizontal(|ui| {
                    let phase = if self.live.starting {
                        tr(lang, "connecting", "连接中", "連線中").to_string()
                    } else if self.live.phase.is_empty() {
                        if self.live.active { "active".to_string() } else { "ended".to_string() }
                    } else {
                        self.live.phase.clone()
                    };
                    let dot = if self.live.muted { pal.amber } else { pal.accent2 };
                    ui.painter().circle_filled(Pos2::new(ui.cursor().min.x + 5.0, ui.cursor().min.y + 10.0), 4.0, dot);
                    ui.add_space(12.0);
                    ui.add(egui::Label::new(RichText::new(format!("{} · {phase}", tr(lang, "Live voice", "实时语音", "即時語音"))).size(12.0).color(pal.text2)));
                    // Mic level bars.
                    let (bars_rect, _) = ui.allocate_exact_size(Vec2::new(74.0, 16.0), Sense::hover());
                    let bars = 10;
                    for i in 0..bars {
                        let level = if i % 2 == 0 { self.live.input } else { self.live.output };
                        let h = (3.0 + level.clamp(0.0, 1.0) * 11.0).min(14.0);
                        let x = bars_rect.left() + i as f32 * 7.2 + 2.0;
                        ui.painter().rect_filled(
                            egui::Rect::from_center_size(Pos2::new(x, bars_rect.center().y), Vec2::new(3.0, h)),
                            CornerRadius::same(2),
                            alpha(pal.accent2, 190),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if button(ui, tr(lang, "Stop", "停止", "停止"), ButtonKind::Danger, true).clicked() {
                            stop = true;
                        }
                        if button(
                            ui,
                            if self.live.muted { tr(lang, "Unmute", "取消静音", "取消靜音") } else { tr(lang, "Mute", "静音", "靜音") },
                            ButtonKind::Secondary,
                            self.live.active,
                        )
                        .clicked()
                        {
                            mute = true;
                        }
                        if !self.live.active && self.live.error.is_some()
                            && icon_button(ui, Icon::X, false, true, tr(lang, "Dismiss", "关闭", "關閉")).clicked() {
                                dismiss = true;
                            }
                    });
                });
                if let Some(err) = &self.live.error {
                    ui.add(egui::Label::new(RichText::new(err).size(11.4).color(pal.red)));
                }
                for (role, text, _final) in self.live.transcripts.iter().rev().take(2).rev() {
                    let line = format!("{}: {}", role, truncate_chars(text, 180));
                    ui.add(egui::Label::new(RichText::new(line).size(11.4).color(pal.muted)).truncate());
                }
            });
        ui.add_space(6.0);
        if mute {
            self.send_rpc(ctx, json!({"type": "live_mute"}), RpcKind::LiveMute, 10000);
        }
        if stop {
            self.send_rpc(ctx, json!({"type": "live_stop"}), RpcKind::LiveStop, 20000);
        }
        if dismiss {
            self.live.error = None;
            self.live.transcripts.clear();
            self.live.phase.clear();
        }
    }

    // -------------------------------------------------------------------------
    // App-level frame handling (subagents, live, host bridge)
    // -------------------------------------------------------------------------

    pub(crate) fn handle_app_frame(&mut self, _ctx: &egui::Context, frame: &Value) -> bool {
        let kind = frame.get("type").and_then(Value::as_str).unwrap_or("");
        match kind {
            "subagent_lifecycle" => {
                if let Some(payload) = frame.get("payload") {
                    let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                    let status = payload.get("status").and_then(Value::as_str).unwrap_or("");
                    if matches!(status, "completed" | "error" | "failed" | "cancelled" | "aborted") {
                        self.agents.subagents.retain(|s| s.get("id").and_then(Value::as_str) != Some(id));
                    } else if !id.is_empty() {
                        let mut snap = json!({
                            "id": id,
                            "index": payload.get("index").cloned().unwrap_or(json!(0)),
                            "agent": payload.get("agent").cloned().unwrap_or(json!("agent")),
                            "agentSource": payload.get("agentSource").cloned().unwrap_or(Value::Null),
                            "description": payload.get("description").cloned().unwrap_or(Value::Null),
                            "status": if status == "started" { "running" } else { status },
                            "task": payload.get("task").cloned().unwrap_or(Value::Null),
                            "assignment": payload.get("assignment").cloned().unwrap_or(Value::Null),
                            "sessionFile": payload.get("sessionFile").cloned().unwrap_or(Value::Null),
                        });
                        if let Some(old) = self.agents.subagents.iter().find(|s| s.get("id").and_then(Value::as_str) == Some(id)) {
                            // Preserve fields that lifecycle frames omit (description, task, session file).
                            if let (Some(new_obj), Some(old_obj)) = (snap.as_object_mut(), old.as_object()) {
                                for (k, v) in old_obj {
                                    if new_obj.get(k).map(|x| x.is_null()).unwrap_or(true) {
                                        new_obj.insert(k.clone(), v.clone());
                                    }
                                }
                            }
                        }
                        upsert_subagent(&mut self.agents.subagents, snap);
                    }
                }
                true
            }
            "subagent_progress" => {
                if let Some(payload) = frame.get("payload") {
                    let id = payload.get("id").and_then(Value::as_str).unwrap_or("");
                    if !id.is_empty() {
                        let existing = self.agents.subagents.iter().find(|s| s.get("id").and_then(Value::as_str) == Some(id)).cloned();
                        let mut snap = existing.unwrap_or_else(|| json!({"id": id, "index": 0, "agent": "agent", "status": "running"}));
                        if let Some(obj) = snap.as_object_mut() {
                            for key in ["index", "agent", "agentSource", "description", "status", "task", "assignment", "sessionFile", "parentToolCallId", "progress"] {
                                if let Some(v) = payload.get(key) {
                                    obj.insert(key.to_string(), v.clone());
                                }
                            }
                        }
                        let status = snap.get("status").and_then(Value::as_str).unwrap_or("");
                        if matches!(status, "completed" | "error" | "failed" | "cancelled" | "aborted") {
                            self.agents.subagents.retain(|s| s.get("id").and_then(Value::as_str) != Some(id));
                        } else {
                            upsert_subagent(&mut self.agents.subagents, snap);
                        }
                    }
                }
                true
            }
            "subagent_event" => true,
            "live_phase" => {
                if let Some(phase) = frame.get("phase").and_then(Value::as_str) {
                    self.live.phase = phase.to_string();
                    if phase == "closed" || phase == "ended" {
                        self.live.active = false;
                    } else {
                        self.live.active = true;
                        self.live.starting = false;
                    }
                }
                true
            }
            "live_levels" => {
                self.live.input = frame.get("input").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                self.live.output = frame.get("output").and_then(Value::as_f64).unwrap_or(0.0) as f32;
                true
            }
            "live_transcript" => {
                let role = frame.get("role").and_then(Value::as_str).unwrap_or("assistant").to_string();
                let text = frame.get("text").and_then(Value::as_str).unwrap_or("").to_string();
                let is_final = frame.get("final").and_then(Value::as_bool).unwrap_or(false);
                if let Some(last) = self.live.transcripts.last_mut() {
                    if last.0 == role && !last.2 && !is_final {
                        last.1 = text;
                        last.2 = false;
                        return true;
                    }
                }
                self.live.transcripts.push((role, text, is_final));
                if self.live.transcripts.len() > 30 {
                    self.live.transcripts.remove(0);
                }
                true
            }
            "live_end" => {
                self.live.active = false;
                self.live.starting = false;
                self.live.input = 0.0;
                self.live.output = 0.0;
                if let Some(err) = frame.get("error").and_then(Value::as_str) {
                    self.live.error = Some(err.to_string());
                }
                true
            }
            "dictation_state" => {
                if let Some(state) = frame.get("state").and_then(Value::as_str) {
                    match state {
                        "starting" => {
                            self.dictation.starting = true;
                            self.dictation.active = false;
                            self.dictation.transcribing = false;
                        }
                        "recording" => {
                            self.dictation.starting = false;
                            self.dictation.active = true;
                            self.dictation.transcribing = false;
                            self.dictation.model_setup_active = false;
                            self.dictation.model_percent = None;
                            self.dictation.model_label.clear();
                            self.pending_voice_after = None;
                            self.voice_enable_retries = 0;
                        }
                        "transcribing" => {
                            self.dictation.starting = false;
                            self.dictation.active = false;
                            self.dictation.transcribing = true;
                        }
                        _ => {}
                    }
                }
                true
            }
            "dictation_transcript" => {
                if let Some(text) = frame.get("text").and_then(Value::as_str) {
                    self.dictation.transcript = text.to_string();
                }
                true
            }
            "dictation_end" => {
                let id = frame.get("captureId").and_then(Value::as_str).unwrap_or("");
                if self.dictation.capture_id.as_deref().map(|c| c == id).unwrap_or(true) {
                    self.dictation.starting = false;
                    self.dictation.active = false;
                    self.dictation.transcribing = false;
                    self.dictation.capture_id = None;
                    self.dictation.model_setup_active = false;
                    self.dictation.model_percent = None;
                    self.dictation.model_label.clear();
                    if let Some(text) = frame.get("text").and_then(Value::as_str) {
                        self.append_dictation_text(text);
                    }
                    self.dictation.transcript.clear();
                    if let Some(err) = frame.get("error").and_then(Value::as_str) {
                        self.toast(format!("Dictation: {err}"), ToastKind::Error);
                    }
                }
                true
            }
            "host_tool_call" => {
                self.handle_host_tool_call(frame);
                true
            }
            "host_tool_cancel" | "host_uri_cancel" => true,
            "host_uri_request" => {
                self.handle_host_uri_request(frame);
                true
            }
            _ => false,
        }
    }

    pub(crate) fn register_host(&mut self, ctx: &egui::Context) {
        let session_key = self.session_id.clone().unwrap_or_default();
        if session_key.is_empty() || self.host.registered_for.as_deref() == Some(session_key.as_str()) {
            return;
        }
        self.host.registered_for = Some(session_key);
        let tools = json!([
            {
                "name": "nyx_open_url",
                "label": "Open URL",
                "description": "Open an http(s) URL in the user's default browser and return whether it launched.",
                "parameters": {
                    "type": "object",
                    "properties": { "url": { "type": "string", "description": "http(s) URL to open" } },
                    "required": ["url"]
                }
            },
            {
                "name": "nyx_notify",
                "label": "Nyx toast",
                "description": "Show a short desktop notification (toast) inside the Nyx window for the user.",
                "parameters": {
                    "type": "object",
                    "properties": { "message": { "type": "string" } },
                    "required": ["message"]
                }
            }
        ]);
        self.send_rpc(ctx, json!({"type": "set_host_tools", "tools": tools}), RpcKind::Generic, 15000);
        let schemes = json!([
            {
                "scheme": "nyx",
                "description": "Nyx client files: nyx://config.json returns Nyx preferences",
                "writable": false,
                "immutable": true
            }
        ]);
        self.send_rpc(
            ctx,
            json!({"type": "set_host_uri_schemes", "schemes": schemes}),
            RpcKind::Generic,
            15000,
        );
    }

    fn reply(&self, frame: Value) {
        if let Some(session) = &self.session {
            let _ = session.send(&frame);
        }
    }

    fn handle_host_tool_call(&mut self, frame: &Value) {
        let req_id = frame.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let name = frame.get("toolName").and_then(Value::as_str).unwrap_or("");
        let args = frame.get("arguments").cloned().unwrap_or(Value::Null);
        let (text, is_error) = match name {
            "nyx_open_url" => {
                let url = args.get("url").and_then(Value::as_str).unwrap_or("");
                if !(url.starts_with("http://") || url.starts_with("https://")) {
                    ("nyx_open_url needs an http(s) URL".to_string(), true)
                } else {
                    match webbrowser::open(url) {
                        Ok(_) => (format!("Opened {url}"), false),
                        Err(e) => (format!("Could not open URL: {e}"), true),
                    }
                }
            }
            "nyx_notify" => {
                let msg = args.get("message").and_then(Value::as_str).unwrap_or("").trim().to_string();
                if msg.is_empty() {
                    ("nyx_notify needs a non-empty message".into(), true)
                } else {
                    self.toast(msg.clone(), ToastKind::Info);
                    (format!("Notified: {msg}"), false)
                }
            }
            other => (format!("Unknown Nyx host tool: {other}"), true),
        };
        let result = json!({
            "content": [{"type": "text", "text": text}],
        });
        self.reply(json!({
            "type": "host_tool_result",
            "id": req_id,
            "result": result,
            "isError": is_error
        }));
    }

    fn handle_host_uri_request(&mut self, frame: &Value) {
        let req_id = frame.get("id").and_then(Value::as_str).unwrap_or("").to_string();
        let op = frame.get("operation").and_then(Value::as_str).unwrap_or("read");
        let url = frame.get("url").and_then(Value::as_str).unwrap_or("");
        if op != "read" {
            self.reply(json!({
                "type": "host_uri_result",
                "id": req_id,
                "isError": true,
                "error": "nyx:// is read-only"
            }));
            return;
        }
        let path = url.strip_prefix("nyx://").unwrap_or("").trim_start_matches('/');
        let content = match path {
            "config.json" | "config" => serde_json::to_string_pretty(&self.cfg).unwrap_or_default(),
            "session.json" => json!({
                "sessionId": self.session_id,
                "sessionFile": self.chat.session_file,
                "cwd": self.session_cwd.to_string_lossy(),
                "model": self.chat.model.as_ref().map(|m| json!({"provider": m.provider, "id": m.id})),
                "sessionName": self.chat.session_name,
            })
            .to_string(),
            "state.json" => json!({
                "model": self.chat.model.as_ref().map(|m| json!({"provider": m.provider, "id": m.id})),
                "thinking": self.chat.configured_thinking,
                "approvalMode": self.approval_mode,
                "planMode": self.chat.plan_mode,
                "goal": self.chat.goal,
                "slowMode": self.chat.slow_mode_enabled,
                "autoCompaction": self.chat.auto_compaction,
                "steeringMode": self.chat.steering_mode,
                "followUpMode": self.chat.follow_up_mode,
                "interruptMode": self.chat.interrupt_mode,
                "cacheWarming": self.chat.cache_warming,
            })
            .to_string(),
            _ => {
                self.reply(json!({
                    "type": "host_uri_result",
                    "id": req_id,
                    "isError": true,
                    "error": format!("Unknown nyx:// resource: {path}")
                }));
                return;
            }
        };
        self.reply(json!({"type": "host_uri_result", "id": req_id, "content": content}));
    }

    // -------------------------------------------------------------------------
    // CLI helpers shared by Agents and Integrations
    // -------------------------------------------------------------------------

    /// Run an omp subcommand in the background and deliver its stdout as JSON (or raw text).
    pub fn spawn_cli_value(&mut self, ctx: &egui::Context, tag: &str, args: Vec<String>, timeout_secs: u64) {
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        let tag = tag.to_string();
        std::thread::spawn(move || {
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            let result = match backend::omp_capture(&omp, &argv, timeout_secs) {
                Ok(out) if out.success => {
                    let text = out.stdout.trim();
                    if text.is_empty() {
                        Ok(Value::Null)
                    } else {
                        Ok(serde_json::from_str::<Value>(text).unwrap_or_else(|_| Value::String(text.to_string())))
                    }
                }
                Ok(out) => Err(backend::first_error(&out.stdout, &out.stderr)),
                Err(e) => Err(e),
            };
            let _ = tx.send(crate::app::BgEvent::CliValue { tag, result });
            repaint.request_repaint();
        });
    }

    /// Run an omp subcommand with piped stdin and plain-text stdout.
    pub fn spawn_cli_text_stdin(
        &mut self,
        ctx: &egui::Context,
        tag: &str,
        args: Vec<String>,
        timeout_secs: u64,
        stdin_data: String,
    ) {
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        let tag = tag.to_string();
        std::thread::spawn(move || {
            let argv: Vec<String> = args;
            let result = match crate::omp::run_command(
                &omp,
                &argv,
                std::time::Duration::from_secs(timeout_secs),
                Some(&stdin_data),
            ) {
                Ok(out) if out.success => Ok(out.stdout.trim().to_string()),
                Ok(out) => Err(backend::first_error(&out.stdout, &out.stderr)),
                Err(e) => Err(e),
            };
            let _ = tx.send(crate::app::BgEvent::CliText { tag, result });
            repaint.request_repaint();
        });
    }

    /// Run an omp subcommand whose stdout is plain text.
    pub fn spawn_cli_text(&mut self, ctx: &egui::Context, tag: &str, args: Vec<String>, timeout_secs: u64) {
        let omp = self.omp.clone();
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        let tag = tag.to_string();
        std::thread::spawn(move || {
            let argv: Vec<&str> = args.iter().map(String::as_str).collect();
            let result = match backend::omp_capture(&omp, &argv, timeout_secs) {
                Ok(out) if out.success => Ok(out.stdout.trim().to_string()),
                Ok(out) => Err(backend::first_error(&out.stdout, &out.stderr)),
                Err(e) => Err(e),
            };
            let _ = tx.send(crate::app::BgEvent::CliText { tag, result });
            repaint.request_repaint();
        });
    }

    /// Run a mutating omp subcommand, toast its result, then call `after` via tag-specific reload.
    pub fn spawn_cli_action(&mut self, ctx: &egui::Context, tag: &str, args: Vec<String>) {
        self.spawn_cli_text(ctx, tag, args, 60);
    }

    pub(crate) fn handle_cli_value(&mut self, ctx: &egui::Context, tag: &str, result: Result<Value, String>) {
        match tag {
            "agents_jobs" => {
                self.agents.jobs_loading = false;
                self.agents.loaded_jobs = true;
                match result {
                    Ok(v) => {
                        let mut jobs = Vec::new();
                        if let Some(reports) = v.get("reports").and_then(Value::as_array) {
                            for r in reports {
                                if let Some(units) = r.get("units").and_then(Value::as_array) {
                                    jobs.extend(units.iter().cloned());
                                }
                            }
                        } else if let Some(units) = v.get("units").and_then(Value::as_array) {
                            jobs.extend(units.iter().cloned());
                        }
                        self.agents.jobs = jobs;
                        self.agents.jobs_error = None;
                    }
                    Err(e) => self.agents.jobs_error = Some(e),
                }
            }
            "collab_list" => {
                self.agents.collab_loading = false;
                self.agents.loaded_collab = true;
                match result {
                    Ok(v) => {
                        self.agents.collab_hosts = v.get("hosts").and_then(Value::as_array).cloned().unwrap_or_default();
                        self.agents.collab_error = None;
                    }
                    Err(e) => self.agents.collab_error = Some(e),
                }
            }
            other => self.handle_integrations_value(ctx, other, result),
        }
    }

    pub(crate) fn handle_cli_text(&mut self, ctx: &egui::Context, tag: &str, result: Result<String, String>) {
        match tag {
            "cli_runner" => {
                self.settings.cli_running = false;
                match result {
                    Ok(text) => {
                        self.settings.cli_output = Some(text);
                        self.settings.cli_error = None;
                    }
                    Err(e) => {
                        self.settings.cli_output = None;
                        self.settings.cli_error = Some(e);
                    }
                }
            }
            t if t.starts_with("job_log:") => {
                let id = t.trim_start_matches("job_log:").to_string();
                self.agents.job_log_loading = false;
                match result {
                    Ok(text) => self.agents.job_log = Some((id, text)),
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
            "job_action" => {
                match result {
                    Ok(msg) => {
                        if !msg.trim().is_empty() {
                            self.toast(msg, ToastKind::Success);
                        }
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
                self.agents.loaded_jobs = false;
                self.load_agents_cli(ctx);
            }
            "usage_resets" => {
                self.usage.reset_loading = false;
                match result {
                    Ok(text) => {
                        self.usage.reset_text = Some(text);
                        self.usage.reset_error = None;
                        self.usage.reset_no_accounts = false;
                    }
                    Err(e) if e.contains("accounts found") || e.contains("use /login") => {
                        self.usage.reset_text = None;
                        self.usage.reset_error = None;
                        self.usage.reset_no_accounts = true;
                    }
                    Err(e) => {
                        self.usage.reset_error = Some(e);
                        self.usage.reset_no_accounts = false;
                    }
                }
            }
            "usage_reset_action" => {
                match result {
                    Ok(msg) => {
                        let msg = msg.trim();
                        self.toast(
                            if msg.is_empty() {
                                tr(self.lang, "Reset spent", "已使用重置", "已使用重設").to_string()
                            } else {
                                msg.to_string()
                            },
                            ToastKind::Success,
                        );
                    }
                    Err(e) => {
                        self.usage.reset_error = Some(e.clone());
                        self.toast(e, ToastKind::Error);
                    }
                }
                self.usage.loaded = false;
                self.usage.reset_loading = true;
                self.spawn_cli_text(ctx, "usage_resets", vec!["usage".into(), "reset".into()], 30);
                self.spawn_usage(ctx);
            }
            "omp_update_check" | "omp_update_install" => {
                self.settings.omp_update_busy = false;
                self.settings.omp_update_error = result.is_err();
                match result {
                    Ok(msg) => {
                        let text = if msg.trim().is_empty() {
                            tr(self.lang, "omp is up to date", "omp 已是最新版本", "omp 已是最新版本").to_string()
                        } else {
                            msg
                        };
                        self.settings.omp_update_status = Some(text.clone());
                        self.toast(text, ToastKind::Success);
                        if tag == "omp_update_install" {
                            let cfg_path = self.cfg.omp_path.clone();
                            let home = self.home.clone();
                            let tx = self.bg_tx.clone();
                            let repaint = ctx.clone();
                            std::thread::spawn(move || {
                                let (omp, agent_dir, version) = backend::omp_binary_info(&cfg_path, &home);
                                let _ = tx.send(crate::app::BgEvent::OmpPath { omp, agent_dir, version });
                                repaint.request_repaint();
                            });
                        }
                    }
                    Err(e) => {
                        self.settings.omp_update_status = Some(e.clone());
                        self.toast(format!("omp update: {e}"), ToastKind::Error);
                    }
                }
            }
            t if t == "collab_link" || t.starts_with("collab_link_view:") => {
                match result {
                    Ok(link) => {
                        let link = link.trim().to_string();
                        if link.is_empty() {
                            self.toast(tr(self.lang, "No link returned", "未返回链接", "未傳回連結"), ToastKind::Warning);
                        } else {
                            self.agents.collab_link = Some(link);
                        }
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
            other => self.handle_integrations_text(ctx, other, result),
        }
    }
}

enum TreeAction {
    Navigate(String),
    Fork(Option<String>),
    Branch(String),
}

struct TreeRow {
    id: String,
    depth: usize,
    kind: String,
    text: String,
    is_leaf: bool,
}

fn flatten_tree(nodes: &[Value], depth: usize, leaf_id: &Option<String>, out: &mut Vec<TreeRow>) {
    for n in nodes {
        let entry = n.get("entry");
        let id = entry.and_then(|e| e.get("id")).and_then(Value::as_str).unwrap_or("").to_string();
        if id.is_empty() {
            continue;
        }
        let ty = entry.and_then(|e| e.get("type")).and_then(Value::as_str).unwrap_or("entry");
        let (kind, text) = match ty {
            "message" => {
                let msg = entry.and_then(|e| e.get("message"));
                let role = msg.and_then(|m| m.get("role")).and_then(Value::as_str).unwrap_or("message");
                let body = msg.map(message_text).unwrap_or_default();
                let preview = if body.trim().is_empty() {
                    "(no text)".to_string()
                } else {
                    truncate_chars(body.trim(), 140)
                };
                (role.to_string(), preview)
            }
            "branch_summary" => (
                "summary".into(),
                truncate_chars(entry.and_then(|e| e.get("summary")).and_then(Value::as_str).unwrap_or("branch summary"), 140),
            ),
            "compaction" => ("compact".into(), "context compaction".into()),
            "label" => (
                "label".into(),
                n.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
            ),
            "custom" | "custom_message" => ("custom".into(), truncate_chars(ty, 40)),
            other => (other.to_string(), String::new()),
        };
        let is_leaf = leaf_id.as_deref() == Some(id.as_str());
        out.push(TreeRow { id, depth, kind, text, is_leaf });
        if let Some(children) = n.get("children").and_then(Value::as_array) {
            flatten_tree(children, depth + 1, leaf_id, out);
        }
    }
}

fn upsert_subagent(list: &mut Vec<Value>, snap: Value) {
    let id = snap.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    if let Some(existing) = list.iter_mut().find(|s| s.get("id").and_then(Value::as_str) == Some(id.as_str())) {
        *existing = snap;
    } else {
        list.push(snap);
    }
    list.sort_by(|a, b| {
        let ai = a.get("index").and_then(Value::as_i64).unwrap_or(0);
        let bi = b.get("index").and_then(Value::as_i64).unwrap_or(0);
        ai.cmp(&bi)
    });
}

fn message_text(m: &Value) -> String {
    let content = m.get("content");
    match content {
        Some(Value::String(s)) => s.clone(),
        Some(Value::Array(parts)) => parts
            .iter()
            .filter_map(|p| {
                if p.get("type").and_then(Value::as_str) == Some("text") {
                    p.get("text").and_then(Value::as_str).map(str::to_string)
                } else {
                    None
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => m.get("text").and_then(Value::as_str).unwrap_or("").to_string(),
    }
}

fn fit_text(ui: &Ui, text: &str, font: FontId, max_width: f32) -> String {
    if ui.painter().layout_no_wrap(text.to_string(), font.clone(), Color32::WHITE).size().x <= max_width {
        return text.to_string();
    }
    let mut chars: Vec<char> = text.chars().collect();
    while chars.len() > 1 {
        chars.pop();
        let cand = format!("{}…", chars.iter().collect::<String>());
        if ui.painter().layout_no_wrap(cand.clone(), font.clone(), Color32::WHITE).size().x <= max_width {
            return cand;
        }
    }
    "…".into()
}

pub fn truncate_chars(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

pub fn now_stamp() -> u128 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_millis())
        .unwrap_or(0)
}

// ---------------------------------------------------------------------------
// Image thumbnails (historical images + attachments)
// ---------------------------------------------------------------------------

const MAX_THUMB_DIM: u32 = 640;
const MAX_THUMB_CACHE: usize = 64;

/// Decode a base64 image into a cached, downscaled texture. Shared by transcript
/// thumbnails and composer attachment previews so each distinct image is uploaded once.
pub fn load_image_texture(
    ctx: &egui::Context,
    cache: &mut HashMap<String, egui::TextureHandle>,
    data: &str,
    mime: &str,
) -> Option<(egui::TextureHandle, [usize; 2])> {
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(data, &mut hasher);
    let key = format!("{}:{}:{:x}", mime, data.len(), std::hash::Hasher::finish(&hasher));
    if !cache.contains_key(&key) {
        if let Some(bytes) = decode_base64(data) {
            if let Ok(img) = image::load_from_memory(&bytes) {
                // UI thumbnails never exceed 640 px; downscale before uploading so large
                // screenshots do not consume tens of MB of GPU texture memory.
                let img = if img.width() > MAX_THUMB_DIM || img.height() > MAX_THUMB_DIM {
                    img.thumbnail(MAX_THUMB_DIM, MAX_THUMB_DIM)
                } else {
                    img
                };
                let rgba = img.to_rgba8();
                let (w, h) = rgba.dimensions();
                let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
                if cache.len() >= MAX_THUMB_CACHE {
                    cache.clear();
                }
                let tex = ctx.load_texture(
                    format!("nyx-img-{w}x{h}-{}", data.len()),
                    color,
                    egui::TextureOptions::LINEAR,
                );
                cache.insert(key.clone(), tex);
            }
        }
    }
    cache
        .get(&key)
        .map(|tex| (tex.clone(), [tex.resolution()[0], tex.resolution()[1]]))
}

/// Decode an image block into a downscaled cached texture and draw a bounded thumbnail.
pub fn image_thumb(
    ui: &mut Ui,
    cache: &mut HashMap<String, egui::TextureHandle>,
    pal: &Palette,
    data: &str,
    mime: &str,
) {
    match load_image_texture(ui.ctx(), cache, data, mime) {
        Some((tex, [tw, th])) => {
            let (w, h) = (tw as f32, th as f32);
            let max_w = 300.0_f32.min(ui.available_width().max(80.0));
            let scale = (max_w / w).min(220.0 / h).min(1.0);
            let size = Vec2::new((w * scale).max(24.0), (h * scale).max(24.0));
            let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
            ui.painter().rect_filled(rect.expand(1.0), CornerRadius::same(8), alpha(pal.line, 200));
            let uv = egui::Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
            ui.painter().image(tex.id(), rect, uv, Color32::WHITE);
            ui.add_space(3.0);
            ui.add(egui::Label::new(RichText::new(format!("{}×{} · {}", tw, th, mime)).size(10.2).color(pal.dim)));
        }
        None => {
            badge(ui, &format!("Image · {}", mime.rsplit('/').next().unwrap_or("img")), pal.accent2);
        }
    }
}

/// Animated waveform used while the microphone is capturing or transcribing.
/// omp's draft-only dictation RPC has no raw audio-level frame, so the bars are a
/// deterministic visual pulse rather than a literal PCM meter; they still make the
/// listening state obvious and stay calm when motion is reduced.
fn draw_voice_waveform(
    ui: &mut Ui,
    pal: &Palette,
    width: f32,
    recording: bool,
    transcribing: bool,
    animate: bool,
) {
    let width = width.clamp(140.0, 460.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::hover());
    let count = ((width / 7.0).floor() as usize).clamp(18, 56);
    let step = width / count as f32;
    let t = if animate { ui.input(|i| i.time) as f32 } else { 0.0 };
    let base_energy = if transcribing {
        0.30
    } else if recording {
        1.0
    } else {
        0.52
    };
    for i in 0..count {
        let x = rect.left() + (i as f32 + 0.5) * step;
        let u = i as f32 / (count.saturating_sub(1).max(1)) as f32;
        let center_bias = 1.0 - (u * 2.0 - 1.0).abs();
        let phase = i as f32 * 0.72;
        let wave = ((t * 5.2 + phase).sin() * 0.55
            + (t * 2.7 - phase * 0.61).sin() * 0.45)
            .abs();
        let shimmer = (t * 7.9 + phase * 1.31).sin() * 0.16;
        let breath = 0.72 + 0.28 * (t * 1.7 + u * 0.9).sin();
        let level = ((0.34 + 0.46 * wave + shimmer) * (0.45 + 0.55 * center_bias)
            * base_energy
            * breath)
            .clamp(0.10, 1.0);
        let height = 4.0 + level * (rect.height() - 8.0);
        let bar = egui::Rect::from_center_size(
            Pos2::new(x, rect.center().y),
            Vec2::new((step * 0.42).clamp(2.0, 4.0), height),
        );
        let color = if recording {
            alpha(pal.accent2, 170 + (center_bias * 85.0) as u8)
        } else if transcribing {
            alpha(pal.accent, 130 + (center_bias * 75.0) as u8)
        } else {
            alpha(pal.muted, 100 + (center_bias * 90.0) as u8)
        };
        ui.painter().rect_filled(bar, CornerRadius::same(2), color);
    }
    if animate && (recording || transcribing) {
        ui.ctx().request_repaint_after(std::time::Duration::from_millis(33));
    }
}

fn decode_base64(input: &str) -> Option<Vec<u8>> {
    let cleaned: Vec<u8> = input.bytes().filter(|b| !b.is_ascii_whitespace()).collect();
    if cleaned.is_empty() {
        return None;
    }
    // Accept both raw base64 and data: URIs.
    let cleaned = if let Some(pos) = cleaned.windows(7).position(|w| w == b"base64,") {
        cleaned[pos + 7..].to_vec()
    } else {
        cleaned
    };
    let mut out = Vec::with_capacity(cleaned.len() * 3 / 4);
    let mut buf = 0u32;
    let mut bits = 0u32;
    for b in cleaned {
        let val = match b {
            b'A'..=b'Z' => b - b'A',
            b'a'..=b'z' => b - b'a' + 26,
            b'0'..=b'9' => b - b'0' + 52,
            b'+' | b'-' => 62,
            b'/' | b'_' => 63,
            b'=' => break,
            _ => continue,
        };
        buf = (buf << 6) | val as u32;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push(((buf >> bits) & 0xFF) as u8);
        }
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

