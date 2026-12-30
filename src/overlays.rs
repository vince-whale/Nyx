//! Interview-style overlays: popovers (model / thinking / approval / goal / workspace),
//! modals, extension UI requests, and toasts.
use crate::app::{
    AskDraft, AskOption, ConfirmAction, CustomProviderApi, FormField, FormKind, Modal, NyxApp,
    PaletteAction, PaletteModal, PickerMode, PopoverKind, PromptAction, Toast, ToastKind, UiModal,
};
use crate::backend::{self};
use crate::i18n::{approval_desc, approval_label, thinking_label, tr, Lang};
use crate::protocol::{
    ApprovalOutcome, InteractionOption, InteractionRecord, InteractionSection, ToolApproval,
};
use crate::syntax::SyntaxLang;
use crate::theme::{self, alpha, Palette};
use crate::widgets; use crate::widgets::{
    badge, button, button_icon, paint_icon, switch, ButtonKind,
    Icon,
};
use crate::smooth_text::SmoothTextEdit as TextEdit;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Key, Layout, Margin, Order, Pos2, Rect,
    RichText, ScrollArea, Sense, Stroke, StrokeKind, Ui, Vec2,
};
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::Path;

use std::time::{Duration, Instant};

type ModelPick = (String, String, String, Option<String>, Option<String>);

struct SessionSearchGroup {
    name: String,
    cwd: String,
    current: bool,
    sessions: Vec<usize>,
}

fn search_workspace_key(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_end_matches('/');
    if cfg!(windows) {
        trimmed.to_ascii_lowercase()
    } else {
        trimmed.to_string()
    }
}

impl NyxApp {
    pub fn open_ui_modal(&mut self, _ctx: &egui::Context, req: Value) {
        let modal = parse_ui_modal(req);
        self.ui_active_id = Some(modal.id.clone());
        self.ui_deadline = modal
            .req
            .get("timeout")
            .and_then(Value::as_u64)
            .filter(|t| *t > 0)
            .map(|ms| Instant::now() + Duration::from_millis(ms));
        self.modal = Some(Modal::Ui(Box::new(modal)));
    }

    pub fn cancel_modal(&mut self, _ctx: &egui::Context) {
        let Some(modal) = self.modal.take() else { return };
        if let Modal::Ui(ui_modal) = modal {
            self.send_ui_response(&ui_modal.id, json!({"cancelled": true}));
            self.ui_active_id = None;
            self.ui_deadline = None;
        }
    }

    // ------------------------------------------------------------------
    // Popovers
    // ------------------------------------------------------------------
    pub fn render_popovers(&mut self, ctx: &egui::Context) {
        let Some(pop) = self.popover.as_ref() else { return };
        let kind = pop.kind;
        let anchor = pop.anchor;
        let opened_frame = pop.opened_frame;
        if ctx.input(|i| i.key_pressed(Key::Escape)) {
            self.popover = None;
            return;
        }
        let pal = self.pal;
        let lang = self.lang;
        let screen = ctx.content_rect();
        let width = match kind {
            PopoverKind::Model => 540.0,
            PopoverKind::Thinking => 310.0,
            PopoverKind::Approval => 420.0,
            PopoverKind::Goal => 360.0,
            PopoverKind::SessionMenu => 340.0,
            PopoverKind::Workspace => 380.0,
            PopoverKind::Language => 220.0,
            PopoverKind::Git => 520.0,
        };

        let mut close = false;
        let mut pick_model: Option<ModelPick> = None;
        let mut pick_thinking: Option<String> = None;
        let mut pick_approval: Option<String> = None;
        let mut pick_goal: Option<GoalAction> = None;
        let mut pick_menu: Option<MenuAction> = None;
        let mut pick_ws: Option<String> = None;
        let mut pick_lang: Option<Lang> = None;
        let mut retry_picker = false;
        let mut refresh_git = false;
        let git_cwd = self
            .workers
            .iter()
            .find(|w| w.id == self.active_worker)
            .map(|w| w.cwd.clone());

        let mut area = egui::Area::new(Id::unique("nyx-popover"))
            .order(Order::Foreground)
            .interactable(true);
        let margin = 8.0;
        match kind {
            PopoverKind::Workspace => {
                let x = anchor.left().clamp(screen.left() + margin, (screen.right() - width - margin).max(screen.left() + margin));
                area = area.pivot(Align2::LEFT_TOP).fixed_pos(Pos2::new(x, anchor.bottom() + 8.0));
            }
            PopoverKind::SessionMenu => {
                let x = (anchor.right() - width).clamp(screen.left() + margin, (screen.right() - width - margin).max(screen.left() + margin));
                area = area.pivot(Align2::LEFT_TOP).fixed_pos(Pos2::new(x, anchor.bottom() + 8.0));
            }
            PopoverKind::Git => {
                let x = anchor.left().clamp(screen.left() + margin, (screen.right() - width - margin).max(screen.left() + margin));
                area = area.pivot(Align2::LEFT_TOP).fixed_pos(Pos2::new(x, anchor.bottom() + 8.0));
            }
            _ => {
                let x = anchor.left().clamp(screen.left() + margin, (screen.right() - width - margin).max(screen.left() + margin));
                area = area
                    .pivot(Align2::LEFT_BOTTOM)
                    .fixed_pos(Pos2::new(x, (anchor.top() - 8.0).max(70.0)));
            }
        }

        let area_resp = area.show(ctx, |ui| {
            theme::popup_frame(&pal).show(ui, |ui| {
                ui.set_width(width);
                match kind {
                    PopoverKind::Model => {
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Switch model", "切换模型", "切換模型")).font(pal.display(16.0)).color(pal.text)));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let count = if self.picker.total > 0 {
                                    format!("{} {}", self.picker.total, tr(lang, "models", "个模型", "個模型"))
                                } else {
                                    String::new()
                                };
                                ui.add(egui::Label::new(RichText::new(count).size(10.8).color(pal.muted)));
                            });
                        });
                        ui.add_space(8.0);
                        ui.scope(|ui| {
                            ui.spacing_mut().interact_size.y = 24.0;
                            egui::Frame::new()
                                .fill(Color32::from_rgb(11, 10, 18))
                                .stroke(Stroke::new(1.0, pal.line))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(width - 34.0);
                                    ui.horizontal(|ui| {
                                        widgets::icon(ui, Icon::Search, 15.0, pal.muted);
                                        ui.add_space(1.0);
                                        let resp = ui.add(
                                            TextEdit::singleline(&mut self.picker.query)
                                                .id(Id::unique("nyx-model-search"))
                                                .frame(egui::Frame::NONE)
                                                .desired_width(width - 66.0)
                                                .font(pal.body(13.4))
                                                .hint_text(RichText::new(tr(lang, "Filter models…", "筛选模型…", "篩選模型…")).size(13.2).color(pal.dim))
                                                .text_color(pal.text),
                                        );
                                        if resp.changed() {
                                            self.picker.changed_at = Some(Instant::now());
                                            self.picker.loading = true;
                                        }
                                    });
                                });
                        });
                        ui.add_space(4.0);
                        if self.picker.loading && self.picker.rows.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(18.0);
                                widgets::spinner(ui, 22.0);
                                ui.add_space(5.0);
                                ui.add(egui::Label::new(RichText::new(tr(lang, "Asking omp for available models…", "正在向 omp 查询可用模型…", "正在向 omp 查詢可用模型…")).size(11.8).color(pal.muted)));
                                ui.add_space(18.0);
                            });
                        } else if let Some(err) = &self.picker.error {
                            ui.vertical_centered(|ui| {
                                ui.add_space(12.0);
                                ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
                                ui.add_space(8.0);
                                if button(ui, tr(lang, "Retry", "重试", "重試"), ButtonKind::Secondary, true).clicked() {
                                    retry_picker = true;
                                }
                                ui.add_space(10.0);
                            });
                        } else if self.picker.rows.is_empty() {
                            ui.vertical_centered(|ui| {
                                ui.add_space(16.0);
                                ui.add(egui::Label::new(RichText::new(tr(lang, "No model matches that search.", "没有匹配的模型。", "沒有符合的模型。")).size(12.0).color(pal.muted)));
                                ui.add_space(16.0);
                            });
                        } else {
                            let rows = self.picker.rows.clone();
                            let recent = self.picker.recent.min(rows.len());
                            let no_query = self.picker.query.trim().is_empty();
                            ScrollArea::vertical().id_salt("nyx-model-list").max_height(340.0).auto_shrink([false, false]).show(ui, |ui| {
                                for (i, row) in rows.iter().enumerate() {
                                    if no_query && recent > 0 && recent < rows.len() {
                                        if i == 0 {
                                            pop_group_label(ui, &pal, tr(lang, "RECENT", "最近使用", "最近使用"));
                                        }
                                        if i == recent {
                                            pop_group_label(ui, &pal, tr(lang, "ALL MODELS", "全部模型", "全部模型"));
                                        }
                                    }
                                    let cur = self
                                        .chat
                                        .model
                                        .as_ref()
                                        .map(|m| {
                                            m.provider == row.get("provider").and_then(Value::as_str).unwrap_or("")
                                                && m.id == row.get("id").and_then(Value::as_str).unwrap_or("")
                                        })
                                        .unwrap_or(false);
                                    if model_pick_row(ui, &pal, lang, row, cur, width - 12.0).clicked() {
                                        let provider = row.get("provider").and_then(Value::as_str).unwrap_or("").to_string();
                                        let id = row.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                        let name = row.get("name").and_then(Value::as_str).unwrap_or(&id).to_string();
                                        // Quick-role rows (`@plan`, `@slow`, …) carry the role and
                                        // an explicit thinking level that set_model must receive.
                                        let role = row.get("role").and_then(Value::as_str).map(str::to_string);
                                        let thinking = row.get("thinkingLevel").and_then(Value::as_str).map(str::to_string);
                                        pick_model = Some((provider, id, name, role, thinking));
                                    }
                                }
                            });
                        }
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Type to search · Enter is handled by the chat composer after closing", "输入即可搜索 · 选择后即可切换", "輸入即可搜尋 · 選擇後即可切換")).size(10.8).color(pal.dim)));
                    }
                    PopoverKind::Thinking => {
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Thinking level", "推理强度", "推理強度")).font(pal.display(15.5)).color(pal.text)));
                        if !self.chat.thinking_level.is_empty() && self.chat.thinking_level != "inherit" {
                            ui.add_space(1.0);
                            ui.add(egui::Label::new(RichText::new(format!("{} · {}", tr(lang, "active", "当前生效", "目前生效"), thinking_label(lang, &self.chat.thinking_level))).size(10.5).color(pal.muted)));
                        }
                        ui.add_space(6.0);
                        let levels: Vec<String> = if self.chat.thinking_levels.is_empty() {
                            ["off", "auto", "minimal", "low", "medium", "high", "xhigh", "max", "persistent"]
                                .iter()
                                .map(|s| s.to_string())
                                .collect()
                        } else {
                            self.chat.thinking_levels.clone()
                        };
                        let current = if self.chat.configured_thinking.is_empty() {
                            "inherit".to_string()
                        } else {
                            self.chat.configured_thinking.clone()
                        };
                        for lv in &levels {
                            let desc = match lv.as_str() {
                                "auto" => tr(lang, "Let omp choose per request", "由 omp 按请求自动选择", "由 omp 依請求自動選擇"),
                                "off" => tr(lang, "Disable reasoning", "关闭推理", "關閉推理"),
                                _ => "",
                            };
                            if pop_option(ui, &pal, Icon::Brain, thinking_label(lang, lv), desc, lv == &current, width - 12.0).clicked() {
                                pick_thinking = Some(lv.clone());
                            }
                        }
                    }
                    PopoverKind::Approval => {
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Approval mode", "权限审批", "權限核准")).font(pal.display(15.5)).color(pal.text)));
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Changing this restarts the omp worker and resumes the saved conversation.", "更改后会重启 omp 工作进程，并恢复已保存的会话。", "變更後會重新啟動 omp 工作程序，並恢復已儲存的工作階段。")).size(10.8).color(pal.muted)));
                        ui.add_space(6.0);
                        for mode in ["always-ask", "always-ask-cached", "write", "yolo"] {
                            if pop_option(ui, &pal, Icon::Shield, approval_label(lang, mode), approval_desc(lang, mode), self.approval_mode == mode, width - 12.0).clicked() {
                                pick_approval = Some(mode.to_string());
                            }
                        }
                    }
                    PopoverKind::Goal => {
                        if let Some(goal) = self.chat.goal.clone() {
                            let objective = crate::protocol::goal_objective(&goal);
                            let paused = goal.get("status").and_then(Value::as_str) == Some("paused")
                                || goal.get("paused").and_then(Value::as_bool).unwrap_or(false);
                            ui.add(egui::Label::new(RichText::new(if paused { tr(lang, "Goal paused", "目标已暂停", "目標已暫停") } else { tr(lang, "Active goal", "当前目标", "目前目標") }).font(pal.display(15.5)).color(pal.text)));
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(objective).size(12.0).color(pal.text2)));
                            ui.add_space(6.0);
                            if pop_option(ui, &pal, if paused { Icon::ArrowRight } else { Icon::Stop }, if paused { tr(lang, "Resume goal", "继续目标", "繼續目標") } else { tr(lang, "Pause goal", "暂停目标", "暫停目標") }, "", false, width - 12.0).clicked() {
                                pick_goal = Some(if paused { GoalAction::Resume } else { GoalAction::Pause });
                            }
                            if pop_option(ui, &pal, Icon::Trash, tr(lang, "Drop goal", "移除目标", "移除目標"), "", false, width - 12.0).clicked() {
                                pick_goal = Some(GoalAction::Drop);
                            }
                        } else {
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Goal", "目标", "目標")).font(pal.display(15.5)).color(pal.text)));
                            ui.add_space(2.0);
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Give omp a persistent objective it should keep working toward across turns.", "给 omp 一个持续目标，让它跨回合保持方向。", "給 omp 一個持續目標，讓它跨回合保持方向。")).size(11.2).color(pal.muted)));
                            ui.add_space(6.0);
                            if pop_option(ui, &pal, Icon::Target, tr(lang, "Set a goal", "新建目标", "新增目標"), "", false, width - 12.0).clicked() {
                                pick_goal = Some(GoalAction::New);
                            }
                        }
                    }
                    PopoverKind::SessionMenu => {
                        let has = self.session.is_some() && !self.chat.closed;
                        let label = self.chat.session_name.clone().unwrap_or_else(|| tr(lang, "Untitled session", "未命名会话", "未命名工作階段").to_string());
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Session", "会话", "工作階段")).font(pal.display(15.5)).color(pal.text)));
                        ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)).truncate());
                        ui.add_space(4.0);
                        let w = width - 12.0;
                        let max_h = (screen.bottom() - anchor.bottom() - 90.0).clamp(220.0, 560.0);
                        ScrollArea::vertical().id_salt("session-menu-scroll").max_height(max_h).auto_shrink([false, false]).show(ui, |ui| {
                            if pop_option(ui, &pal, Icon::Edit, tr(lang, "Rename session", "重命名会话", "重新命名工作階段"), "omp set_session_name", false, w).clicked() && has {
                                pick_menu = Some(MenuAction::Rename);
                            }
                            if has && pop_option(ui, &pal, Icon::Sessions, tr(lang, "Session tree…", "会话树…", "工作階段樹…"), tr(lang, "Navigate, fork or branch", "移动、派生或分支", "移動、派生或分支"), false, w).clicked() {
                                pick_menu = Some(MenuAction::Tree);
                            }
                            if has && pop_option(ui, &pal, Icon::Sessions, tr(lang, "Fork session…", "派生会话…", "派生工作階段…"), tr(lang, "Copy history into a new session", "将历史复制到新会话", "將歷史複製到新工作階段"), false, w).clicked() {
                                pick_menu = Some(MenuAction::ForkPicker);
                            }
                            if has && pop_option(ui, &pal, Icon::Edit, tr(lang, "Branch at message…", "在消息处分支…", "在訊息處分支…"), tr(lang, "Branch from a past user message", "从历史用户消息分支", "從歷史使用者訊息分支"), false, w).clicked() {
                                pick_menu = Some(MenuAction::BranchPicker);
                            }
                            if has && pop_option(ui, &pal, Icon::Plan, tr(lang, "Compact context", "压缩上下文", "壓縮上下文"), "/compact", false, w).clicked() {
                                pick_menu = Some(MenuAction::Compact);
                            }
                            if has && pop_option(ui, &pal, Icon::ArrowRight, tr(lang, "Handoff conversation", "交接对话", "交接對話"), tr(lang, "Fresh session with a summary", "带摘要的新会话", "帶摘要的新工作階段"), false, w).clicked() {
                                pick_menu = Some(MenuAction::Handoff);
                            }
                            if has && pop_option(ui, &pal, Icon::Trash, tr(lang, "Clear context", "清空上下文", "清空上下文"), "clear_context", false, w).clicked() {
                                pick_menu = Some(MenuAction::ClearContext);
                            }
                            if has && pop_option(ui, &pal, Icon::Copy, tr(lang, "Copy last reply", "复制最新回复", "複製最新回覆"), "get_last_assistant_text", false, w).clicked() {
                                pick_menu = Some(MenuAction::CopyLastReply);
                            }
                            if has && pop_option(ui, &pal, Icon::Save, tr(lang, "Export session to HTML", "导出会话为 HTML", "匯出工作階段為 HTML"), "export_html", false, w).clicked() {
                                pick_menu = Some(MenuAction::ExportHtml);
                            }
                            let has_command = |name: &str| {
                                self.chat.commands.iter().any(|c| {
                                    c.get("name")
                                        .and_then(Value::as_str)
                                        .map(|n| n.trim_start_matches('/') == name)
                                        .unwrap_or(false)
                                })
                            };
                            if has && has_command("share")
                                && pop_option(ui, &pal, Icon::External, tr(lang, "Share session (/share)", "分享会话（/share）", "分享工作階段（/share）"), "", false, w).clicked()
                            {
                                pick_menu = Some(MenuAction::Share);
                            }
                            if pop_option(
                                ui,
                                &pal,
                                Icon::Broadcast,
                                if self.recording.is_active() {
                                    tr(lang, "Stop screen recording", "停止屏幕录制", "停止螢幕錄製")
                                } else {
                                    tr(lang, "Start screen recording", "开始屏幕录制", "開始螢幕錄製")
                                },
                                "/record",
                                self.recording.is_active(),
                                w,
                            )
                            .clicked()
                            {
                                pick_menu = Some(MenuAction::Record);
                            }
                            if pop_option(ui, &pal, Icon::File, tr(lang, "Recordings…", "录制列表…", "錄製列表…"), tr(lang, "Play saved captures", "播放已保存的录制", "播放已儲存的錄製"), false, w).clicked() {
                                pick_menu = Some(MenuAction::Recordings);
                            }
                            if pop_option(ui, &pal, Icon::Broadcast, tr(lang, "Share latest clip…", "分享最新录制为片段…", "分享最新錄製為片段…"), "omp clip", false, w).clicked() {
                                pick_menu = Some(MenuAction::ClipLatest);
                            }
                            ui.separator();
                            widgets::eyebrow(ui, tr(lang, "SESSION MODE", "会话模式", "工作階段模式"), pal.dim);
                            if has {
                                if self.chat.streaming
                                    && pop_option(
                                        ui,
                                        &pal,
                                        Icon::ArrowDown,
                                        tr(lang, "Stop and deliver queued", "停止并发送排队消息", "停止並傳送排隊訊息"),
                                        "abort_and_deliver_queue",
                                        false,
                                        w,
                                    )
                                    .clicked()
                                {
                                    pick_menu = Some(MenuAction::AbortDeliverQueue);
                                }
                                if self.chat.streaming
                                    && pop_option(
                                        ui,
                                        &pal,
                                        Icon::ArrowDown,
                                        tr(lang, "Stop and restore queue", "停止并恢复排队消息", "停止並恢復排隊訊息"),
                                        "abort_and_restore_queue",
                                        false,
                                        w,
                                    )
                                    .clicked()
                                {
                                    pick_menu = Some(MenuAction::AbortRestoreQueue);
                                }
                                if self.omp_supports_config("extendedContext")
                                    && pop_option(
                                        ui,
                                        &pal,
                                        if self.chat.extended_context { Icon::Check } else { Icon::Plan },
                                        tr(lang, "Extended context", "扩展上下文", "擴展上下文"),
                                        if self.chat.extended_context { tr(lang, "On", "开", "開") } else { tr(lang, "Off", "关", "關") },
                                        self.chat.extended_context,
                                        w,
                                    )
                                    .clicked()
                                {
                                    pick_menu = Some(MenuAction::ExtendedContextToggle);
                                }
                                if pop_option(
                                    ui,
                                    &pal,
                                    if self.chat.auto_compaction { Icon::Check } else { Icon::Plan },
                                    tr(lang, "Auto-compaction", "自动压缩", "自動壓縮"),
                                    if self.chat.auto_compaction { tr(lang, "On", "开", "開") } else { tr(lang, "Off", "关", "關") },
                                    self.chat.auto_compaction,
                                    w,
                                )
                                .clicked()
                                {
                                    pick_menu = Some(MenuAction::AutoCompactionToggle);
                                }
                                if self.omp_supports_config("retry.enabled")
                                    && pop_option(
                                        ui,
                                        &pal,
                                        if self.chat.auto_retry { Icon::Check } else { Icon::Refresh },
                                        tr(lang, "Auto-retry", "自动重试", "自動重試"),
                                        if self.chat.auto_retry { tr(lang, "On", "开", "開") } else { tr(lang, "Off", "关", "關") },
                                        self.chat.auto_retry,
                                        w,
                                    )
                                    .clicked()
                                {
                                    pick_menu = Some(MenuAction::AutoRetryToggle);
                                }
                                if self.chat.slow_mode_supported
                                    && pop_option(
                                        ui,
                                        &pal,
                                        if self.chat.slow_mode_enabled { Icon::Check } else { Icon::Bolt },
                                        tr(lang, "Slow mode", "慢速模式", "慢速模式"),
                                        if self.chat.slow_mode_enabled {
                                            tr(lang, "On (cheaper, lower priority)", "开（更便宜、低优先级）", "開（更便宜、低優先順序）")
                                        } else {
                                            tr(lang, "Off", "关", "關")
                                        },
                                        self.chat.slow_mode_enabled,
                                        w,
                                    )
                                    .clicked()
                                {
                                    pick_menu = Some(MenuAction::SlowToggle);
                                }
                                let cw = self.chat.cache_warming.as_str();
                                if self.omp_supports_config("providers.cacheWarming")
                                    && pop_option(
                                        ui,
                                        &pal,
                                        Icon::Bolt,
                                        tr(lang, "Cache warming", "缓存预热", "快取預熱"),
                                        match cw {
                                            "streaming" => tr(lang, "Streaming · press to cycle", "流式 · 点击切换", "串流 · 點擊切換"),
                                            "idle" => tr(lang, "Idle · press to cycle", "空闲 · 点击切换", "閒置 · 點擊切換"),
                                            _ => tr(lang, "Off · press to cycle", "关 · 点击切换", "關 · 點擊切換"),
                                        },
                                        cw != "off",
                                        w,
                                    )
                                    .clicked()
                                {
                                    pick_menu = Some(MenuAction::CacheWarmingCycle);
                                }
                                if pop_option(
                                    ui,
                                    &pal,
                                    Icon::ArrowDown,
                                    tr(lang, "Steering delivery", "引导投递方式", "引導傳遞方式"),
                                    if self.chat.steering_mode == "all" {
                                        tr(lang, "All at once", "全部一次", "全部一次")
                                    } else {
                                        tr(lang, "One at a time", "逐个处理", "逐個處理")
                                    },
                                    self.chat.steering_mode == "one-at-a-time",
                                    w,
                                )
                                .clicked()
                                {
                                    pick_menu = Some(MenuAction::SteeringCycle);
                                }
                                if pop_option(
                                    ui,
                                    &pal,
                                    Icon::ArrowDown,
                                    tr(lang, "Follow-up delivery", "后续投递方式", "後續傳遞方式"),
                                    if self.chat.follow_up_mode == "all" {
                                        tr(lang, "All at once", "全部一次", "全部一次")
                                    } else {
                                        tr(lang, "One at a time", "逐个处理", "逐個處理")
                                    },
                                    self.chat.follow_up_mode == "one-at-a-time",
                                    w,
                                )
                                .clicked()
                                {
                                    pick_menu = Some(MenuAction::FollowUpCycle);
                                }
                                if pop_option(
                                    ui,
                                    &pal,
                                    Icon::Stop,
                                    tr(lang, "Interrupt steering", "打断引导", "打斷引導"),
                                    if self.chat.interrupt_mode == "immediate" {
                                        tr(lang, "Immediate", "立即", "立即")
                                    } else {
                                        tr(lang, "Wait for tools", "等待工具完成", "等待工具完成")
                                    },
                                    self.chat.interrupt_mode == "wait",
                                    w,
                                )
                                .clicked()
                                {
                                    pick_menu = Some(MenuAction::InterruptCycle);
                                }
                            }
                            if pop_option(ui, &pal, Icon::Stop, tr(lang, "Stop omp worker", "停止 omp 工作进程", "停止 omp 工作程序"), tr(lang, "Ends the live RPC process", "结束当前 RPC 进程", "結束目前 RPC 程序"), false, w).clicked() {
                                pick_menu = Some(MenuAction::Stop);
                            }
                        });
                    }
                    PopoverKind::Workspace => {
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Workspaces", "工作区", "工作區")).font(pal.display(15.5)).color(pal.text)));
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Workers", "工作进程", "工作程序")).size(10.0).color(pal.dim)));
                        ui.add_space(4.0);
                        let current = self.session_cwd.to_string_lossy().to_string();
                        let workers: Vec<(u64, String, String, bool, bool)> = self
                            .workers
                            .iter()
                            .map(|w| {
                                let active = w.id == self.active_worker;
                                let streaming = if active {
                                    self.chat.streaming
                                } else {
                                    w.runtime.chat.streaming
                                };
                                (w.id, w.name.clone(), w.cwd.to_string_lossy().to_string(), active, streaming)
                            })
                            .collect();
                        for (_id, name, path, active, streaming) in &workers {
                            let dot = if *streaming { "●" } else { "○" };
                            let label = format!("{dot} {name}");
                            if workspace_row(ui, &pal, &label, path, *active, width - 12.0).clicked() {
                                pick_ws = Some(path.clone());
                            }
                        }
                        ui.add_space(4.0);
                        ui.separator();
                        ui.add_space(4.0);
                        if pop_option(ui, &pal, Icon::Folder, tr(lang, "New worker…", "新建工作进程…", "新增工作程序…"), tr(lang, "Pick a workspace folder", "选择工作区文件夹", "選擇工作區資料夾"), false, width - 12.0).clicked() {
                            pick_ws = Some("__new_worker__".into());
                        }
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Recent folders", "最近文件夹", "最近資料夾")).size(10.0).color(pal.dim)));
                        ui.add_space(4.0);
                        let mut list = self.recent_ws.clone();
                        list.retain(|p| std::path::Path::new(p).is_dir());
                        list.truncate(8);
                        for p in &list {
                            let name = std::path::Path::new(p).file_name().and_then(|s| s.to_str()).unwrap_or(p).to_string();
                            let is_cur = p == &current;
                            if workspace_row(ui, &pal, &name, p, is_cur, width - 12.0).clicked() {
                                pick_ws = Some(p.clone());
                            }
                        }
                    }
                    PopoverKind::Git => {
                        let wid = self.active_worker;
                        let info = self.git_cache.get(&wid).cloned();
                        let loading = self.git_loading.contains(&wid);
                        let error = self.git_errors.get(&wid).cloned();
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(
                                RichText::new(tr(lang, "Git", "Git", "Git"))
                                    .font(pal.display(15.5))
                                    .color(pal.text),
                            ));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if widgets::icon_button(
                                    ui,
                                    Icon::Refresh,
                                    false,
                                    true,
                                    tr(lang, "Refresh Git status", "刷新 Git 状态", "重新整理 Git 狀態"),
                                )
                                .clicked()
                                {
                                    refresh_git = true;
                                }
                            });
                        });
                        ui.add_space(2.0);
                        if loading && info.is_none() {
                            ui.horizontal(|ui| {
                                widgets::spinner(ui, 14.0);
                                ui.add(egui::Label::new(
                                    RichText::new(tr(lang, "Reading repository…", "正在读取仓库…", "正在讀取儲存庫…"))
                                        .size(11.4)
                                        .color(pal.muted),
                                ));
                            });
                        } else if let Some(err) = error {
                            ui.add(egui::Label::new(RichText::new(err).size(11.4).color(pal.red)).wrap());
                        } else {
                            match info {
                                Some(Some(git)) => {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(crate::config::pretty_path(&git.root))
                                                .font(pal.mono(10.4))
                                                .color(pal.muted),
                                        )
                                        .truncate(),
                                    );
                                    ui.add_space(5.0);
                                    ui.horizontal_wrapped(|ui| {
                                        widgets::badge(ui, &git.branch, pal.accent2);
                                        if git.detached {
                                            widgets::badge(ui, tr(lang, "detached", "分离头指针", "分離頭指標"), pal.amber);
                                        }
                                        if !git.upstream.is_empty() {
                                            widgets::badge(ui, &format!("upstream {}", git.upstream), pal.muted);
                                        }
                                        if git.ahead > 0 {
                                            widgets::badge(ui, &format!("↑{}", git.ahead), pal.green);
                                        }
                                        if git.behind > 0 {
                                            widgets::badge(ui, &format!("↓{}", git.behind), pal.amber);
                                        }
                                    });
                                    ui.add_space(5.0);
                                    let dirty = git.staged + git.modified + git.untracked + git.conflicts;
                                    if dirty == 0 {
                                        widgets::badge(ui, tr(lang, "Working tree clean", "工作区干净", "工作區乾淨"), pal.green);
                                    } else {
                                        ui.horizontal_wrapped(|ui| {
                                            if git.staged > 0 {
                                                widgets::badge(ui, &format!("{} {}", tr(lang, "Staged", "已暂存", "已暫存"), git.staged), pal.green);
                                            }
                                            if git.modified > 0 {
                                                widgets::badge(ui, &format!("{} {}", tr(lang, "Modified", "已修改", "已修改"), git.modified), pal.amber);
                                            }
                                            if git.untracked > 0 {
                                                widgets::badge(ui, &format!("{} {}", tr(lang, "Untracked", "未跟踪", "未追蹤"), git.untracked), pal.muted);
                                            }
                                            if git.conflicts > 0 {
                                                widgets::badge(ui, &format!("{} {}", tr(lang, "Conflicts", "冲突", "衝突"), git.conflicts), pal.red);
                                            }
                                        });
                                    }
                                    if let Some(remote) = &git.remote {
                                        ui.add_space(4.0);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("origin · {remote}"))
                                                    .font(pal.mono(10.0))
                                                    .color(pal.dim),
                                            )
                                            .truncate(),
                                        );
                                    }
                                    ui.add_space(6.0);
                                    ui.separator();
                                    ui.add_space(4.0);
                                    ui.add(egui::Label::new(
                                        RichText::new(tr(lang, "RECENT COMMITS", "最近提交", "最近提交"))
                                            .size(10.0)
                                            .color(pal.dim),
                                    ));
                                    ui.add_space(3.0);
                                    if git.commits.is_empty() {
                                        ui.add(egui::Label::new(
                                            RichText::new(tr(lang, "No commits yet", "还没有提交", "還沒有提交"))
                                                .size(11.2)
                                                .color(pal.muted),
                                        ));
                                    } else {
                                        let row_w = (width - 22.0).max(120.0);
                                        for commit in &git.commits {
                                            let (row, resp) = ui.allocate_exact_size(
                                                Vec2::new(row_w, 28.0),
                                                Sense::hover(),
                                            );
                                            let hover = ui.ctx().animate_bool_with_time(
                                                resp.id.with("gc"),
                                                resp.hovered(),
                                                0.10,
                                            );
                                            if hover > 0.0 {
                                                ui.painter().rect_filled(
                                                    row,
                                                    CornerRadius::same(6),
                                                    alpha(pal.surface3, (hover * 130.0) as u8),
                                                );
                                            }
                                            let hg = ui.painter().layout_no_wrap(
                                                commit.short.clone(),
                                                pal.mono(10.6),
                                                pal.accent2,
                                            );
                                            ui.painter().galley(
                                                Pos2::new(row.left() + 5.0, row.center().y - hg.size().y / 2.0),
                                                hg,
                                                pal.accent2,
                                            );
                                            let subj_x = row.left() + 64.0;
                                            let meta = format!("{} · {}", commit.author, commit.date);
                                            let meta_g = ui.painter().layout_no_wrap(
                                                meta.clone(),
                                                FontId::new(9.8, egui::FontFamily::Proportional),
                                                pal.dim,
                                            );
                                            let meta_w = meta_g.size().x.min(row_w * 0.34);
                                            let subject_w = (row.right() - 8.0 - meta_w - 8.0 - subj_x).max(60.0);
                                            let subject = crate::app::ellipsize_width(
                                                ui.painter(),
                                                &commit.subject,
                                                FontId::new(11.4, egui::FontFamily::Proportional),
                                                pal.text,
                                                subject_w,
                                            );
                                            let sg = ui.painter().layout_no_wrap(
                                                subject,
                                                FontId::new(11.4, egui::FontFamily::Proportional),
                                                pal.text,
                                            );
                                            ui.painter().galley(
                                                Pos2::new(subj_x, row.center().y - sg.size().y / 2.0),
                                                sg,
                                                pal.text,
                                            );
                                            let mg = ui.painter().layout_no_wrap(
                                                crate::app::ellipsize_width(
                                                    ui.painter(),
                                                    &meta,
                                                    FontId::new(9.8, egui::FontFamily::Proportional),
                                                    pal.dim,
                                                    meta_w,
                                                ),
                                                FontId::new(9.8, egui::FontFamily::Proportional),
                                                pal.dim,
                                            );
                                            ui.painter().galley(
                                                Pos2::new(row.right() - mg.size().x - 5.0, row.center().y - mg.size().y / 2.0),
                                                mg,
                                                pal.dim,
                                            );
                                            let _ = resp.on_hover_text(format!(
                                                "{} · {}\n{}",
                                                commit.author, commit.date, commit.subject
                                            ));
                                        }
                                    }
                                }
                                Some(None) => {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(tr(lang, "This workspace is not a Git repository.", "此工作区不是 Git 仓库。", "此工作區不是 Git 儲存庫。"))
                                                .size(11.5)
                                                .color(pal.muted),
                                        )
                                        .wrap(),
                                    );
                                }
                                None => {
                                    ui.horizontal(|ui| {
                                        widgets::spinner(ui, 14.0);
                                        ui.add(egui::Label::new(
                                            RichText::new(tr(lang, "Loading Git info…", "正在加载 Git 信息…", "正在載入 Git 資訊…"))
                                                .size(11.4)
                                                .color(pal.muted),
                                        ));
                                    });
                                }
                            }
                        }
                    }
                    PopoverKind::Language => {
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Language", "语言", "語言")).font(pal.display(15.0)).color(pal.text)));
                        ui.add_space(4.0);
                        for l in [Lang::En, Lang::ZhCn, Lang::ZhTw] {
                            let sel = self.lang == l;
                            if pop_option(ui, &pal, if sel { Icon::Check } else { Icon::Globe }, l.native_name(), "", sel, width - 12.0).clicked() {
                                pick_lang = Some(l);
                            }
                        }
                    }
                }
            });
        });

        // Click outside closes. Ignore the frame that opened the popover (chip click).
        if self.popover.is_some() && opened_frame != self.frame_no {
            let inside = area_resp.response.rect.contains(
                ctx.input(|i| i.pointer.interact_pos()).unwrap_or(Pos2::new(-9999.0, -9999.0)),
            );
            if ctx.input(|i| i.pointer.any_click()) && !inside {
                close = true;
            }
        }
        if let Some((provider, id, name, role, thinking)) = pick_model {
            let mut cmd = json!({"type": "set_model", "provider": provider, "modelId": id});
            if let Some(role) = &role {
                cmd["role"] = json!(role);
            }
            if let Some(thinking) = &thinking {
                cmd["thinkingLevel"] = json!(thinking);
            }
            if self.send_rpc(
                ctx,
                cmd,
                crate::app::RpcKind::SetModel { provider, id, name },
                30000,
            ) {
                close = true;
            }
        }
        if let Some(level) = pick_thinking {
            if self.send_rpc(
                ctx,
                json!({"type": "set_thinking_level", "level": level}),
                crate::app::RpcKind::SetThinking { level: level.clone() },
                20000,
            ) {
                self.chat.configured_thinking = level.clone();
                if level != "auto" && level != "inherit" {
                    self.chat.thinking_level = level;
                }
                close = true;
            }
        }
        if let Some(mode) = pick_approval {
            close = true;
            if mode != self.approval_mode {
                let body = if self.chat.streaming {
                    tr(lang, "omp is still working on the current turn. Restarting the worker will interrupt it, then resume the saved conversation.", "omp 仍在处理当前回合。重启工作进程会中断它，然后恢复已保存的会话。", "omp 仍在處理目前回合。重新啟動工作程序會中斷它，然後恢復已儲存的工作階段。")
                } else {
                    tr(lang, "Nyx will restart the omp worker with this approval mode and resume the conversation.", "Nyx 将使用该权限模式重启 omp 工作进程并恢复当前会话。", "Nyx 將使用該權限模式重新啟動 omp 工作程序並恢復目前工作階段。")
                };
                self.open_confirm(
                    ctx,
                    &format!("{}: {}", tr(lang, "Switch approval mode", "切换权限模式", "切換權限模式"), approval_label(lang, &mode)),
                    body,
                    tr(lang, "Restart & resume", "重启并恢复", "重新啟動並恢復"),
                    ConfirmAction::Approval { mode },
                    false,
                );
            }
        }
        if let Some(goal_action) = pick_goal {
            close = true;
            match goal_action {
                GoalAction::Pause => {
                    self.send_rpc(ctx, json!({"type": "goal", "op": "pause"}), crate::app::RpcKind::Goal, 20000);
                }
                GoalAction::Resume => {
                    self.send_rpc(ctx, json!({"type": "goal", "op": "resume"}), crate::app::RpcKind::Goal, 20000);
                }
                GoalAction::Drop => {
                    self.send_rpc(ctx, json!({"type": "goal", "op": "drop"}), crate::app::RpcKind::Goal, 20000);
                }
                GoalAction::New => self.open_goal_modal(),
            }
        }
        if let Some(menu) = pick_menu {
            match menu {
                MenuAction::Rename => {
                    close = true;
                    self.open_rename_modal();
                }
                MenuAction::Compact => {
                    close = true;
                    self.run_slash(ctx, "/compact");
                }
                MenuAction::Stop => {
                    close = true;
                    self.stop_worker();
                }
                MenuAction::Tree => {
                    close = true;
                    self.open_session_tree(ctx);
                }
                MenuAction::ForkPicker => {
                    close = true;
                    self.open_branch_picker(ctx, crate::extras::BranchMode::Fork);
                }
                MenuAction::BranchPicker => {
                    close = true;
                    self.open_branch_picker(ctx, crate::extras::BranchMode::Branch);
                }
                MenuAction::Handoff => {
                    self.send_rpc(ctx, json!({"type": "handoff"}), crate::app::RpcKind::Handoff, 0);
                }
                MenuAction::ExportHtml => {
                    self.send_rpc(ctx, json!({"type": "export_html"}), crate::app::RpcKind::ExportHtml, 30000);
                }
                MenuAction::Share => {
                    close = true;
                    self.run_slash(ctx, "/share");
                }
                MenuAction::Record => {
                    close = true;
                    self.toggle_recording(ctx);
                }
                MenuAction::Recordings => {
                    close = true;
                    self.recording.open_library();
                }
                MenuAction::ClipLatest => {
                    close = true;
                    self.open_clip_latest(None);
                }
                MenuAction::ClearContext => {
                    close = true;
                    self.send_rpc(
                        ctx,
                        json!({"type": "clear_context"}),
                        crate::app::RpcKind::ClearContext,
                        30000,
                    );
                }
                MenuAction::CopyLastReply => {
                    close = true;
                    self.send_rpc(
                        ctx,
                        json!({"type": "get_last_assistant_text"}),
                        crate::app::RpcKind::CopyLastReply,
                        15000,
                    );
                }
                MenuAction::AbortDeliverQueue => {
                    close = true;
                    self.send_rpc(
                        ctx,
                        json!({"type": "abort_and_deliver_queue"}),
                        crate::app::RpcKind::AbortAndDeliver,
                        30000,
                    );
                }
                MenuAction::AbortRestoreQueue => {
                    close = true;
                    self.send_rpc(
                        ctx,
                        json!({"type": "abort_and_restore_queue"}),
                        crate::app::RpcKind::AbortAndRestore,
                        30000,
                    );
                }
                MenuAction::ExtendedContextToggle => {
                    close = true;
                    let want = !self.chat.extended_context;
                    self.send_rpc(
                        ctx,
                        json!({"type": "prompt", "message": format!("/extended-context {}", if want { "on" } else { "off" })}),
                        crate::app::RpcKind::ExtendedContext { want },
                        30000,
                    );
                }
                MenuAction::SlowToggle => {
                    let want = !self.chat.slow_mode_enabled;
                    self.send_rpc(ctx, json!({"type": "set_slow_mode", "enabled": want}), crate::app::RpcKind::SetSlow, 15000);
                }
                MenuAction::AutoCompactionToggle => {
                    let want = !self.chat.auto_compaction;
                    self.send_rpc(ctx, json!({"type": "set_auto_compaction", "enabled": want}), crate::app::RpcKind::SetAutoCompaction, 15000);
                }
                MenuAction::AutoRetryToggle => {
                    let want = !self.chat.auto_retry;
                    self.send_rpc(ctx, json!({"type": "set_auto_retry", "enabled": want}), crate::app::RpcKind::SetAutoRetry, 15000);
                }
                MenuAction::CacheWarmingCycle => {
                    let next = match self.chat.cache_warming.as_str() {
                        "off" => "streaming",
                        "streaming" => "idle",
                        _ => "off",
                    };
                    self.send_rpc(ctx, json!({"type": "set_cache_warming", "mode": next}), crate::app::RpcKind::SetCacheWarming, 15000);
                }
                MenuAction::SteeringCycle => {
                    let next = if self.chat.steering_mode == "all" { "one-at-a-time" } else { "all" };
                    self.send_rpc(ctx, json!({"type": "set_steering_mode", "mode": next}), crate::app::RpcKind::SetSteeringMode, 15000);
                }
                MenuAction::FollowUpCycle => {
                    let next = if self.chat.follow_up_mode == "all" { "one-at-a-time" } else { "all" };
                    self.send_rpc(ctx, json!({"type": "set_follow_up_mode", "mode": next}), crate::app::RpcKind::SetFollowUpMode, 15000);
                }
                MenuAction::InterruptCycle => {
                    let next = if self.chat.interrupt_mode == "immediate" { "wait" } else { "immediate" };
                    self.send_rpc(ctx, json!({"type": "set_interrupt_mode", "mode": next}), crate::app::RpcKind::SetInterruptMode, 15000);
                }
            }
        }
        if let Some(ws) = pick_ws {
            close = true;
            if ws == "__new_worker__" {
                self.open_file_picker(ctx, PickerMode::NewWorker, self.home.clone());
            } else if ws == "__browse__" {
                self.open_file_picker(ctx, PickerMode::Workspace, self.session_cwd.clone());
            } else {
                self.switch_workspace(ctx, ws);
            }
        }
        if let Some(l) = pick_lang {
            self.set_language(l);
            close = true;
        }
        if retry_picker {
            let q = self.picker.query.clone();
            self.request_model_picker_pub(ctx, q);
        }
        if refresh_git {
            if let Some(cwd) = git_cwd.clone() {
                self.refresh_git_info(ctx, self.active_worker, &cwd);
            }
        }
        if close {
            self.popover = None;
        }
    }

    pub fn request_model_picker_pub(&mut self, ctx: &egui::Context, query: String) {
        self.picker.token += 1;
        let token = self.picker.token;
        self.picker.loading = true;
        self.picker.error = None;
        self.picker.changed_at = None;
        if self.session.is_none() || self.chat.closed {
            self.picker.loading = false;
            self.picker.error = Some(tr(self.lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段").into());
            return;
        }
        self.send_rpc(
            ctx,
            json!({"type": "get_model_picker", "query": query, "limit": 80}),
            crate::app::RpcKind::ModelPicker { token },
            20000,
        );
    }

    // ------------------------------------------------------------------
    // Modals
    // ------------------------------------------------------------------
    pub fn render_modal(&mut self, ctx: &egui::Context) {
        let Some(mut modal) = self.modal.take() else { return };
        let pal = self.pal;
        let lang = self.lang;
        let mut keep = true;
        let mut confirm_action: Option<ConfirmAction> = None;
        let mut prompt_submit: Option<(PromptAction, String)> = None;
        let mut ui_submit_payload: Option<Value> = None;
        let mut ui_close: Option<String> = None;
        let mut ui_stop_session = false;
        let mut run_palette: Option<PaletteAction> = None;
        let mut open_session: Option<(String, String)> = None;
        let mut open_url: Option<String> = None;
        let supports_custom_video = self.omp_caps.custom_model_video_input();

        // Width and title by variant.
        let (modal_w, pad): (f32, f32) = match &modal {
            Modal::Confirm(_) => (500.0, 20.0),
            Modal::Prompt(_) => (510.0, 20.0),
            Modal::Ui(u) if u.method == "ask" || u.method == "form" => (680.0, 20.0),
            Modal::Ui(_) => (540.0, 20.0),
            Modal::Palette(_) => (620.0, 12.0),
            Modal::SessionSearch(_) => (780.0, 12.0),
            Modal::Link(_) => (540.0, 20.0),
            Modal::CustomProvider(_) => (620.0, 20.0),
        };
        let frame = egui::Frame::new()
            .fill(Color32::from_rgb(14, 13, 22))
            .stroke(Stroke::new(1.0, pal.line_strong))
            .corner_radius(CornerRadius::same(17))
            .inner_margin(Margin::same(pad as i8))
            .shadow(egui::epaint::Shadow {
                offset: [0, 20],
                blur: 50,
                spread: 0,
                color: Color32::from_black_alpha(170),
            });
        let modal_resp = egui::Modal::new(Id::unique("nyx-modal"))
            .backdrop_color(Color32::from_black_alpha(160))
            .frame(frame)
            .show(ctx, |ui| {
                ui.set_width(modal_w);
                match &mut modal {
                    Modal::Confirm(m) => {
                        modal_header(ui, &pal, Icon::Info, &m.title, "");
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(&m.body).size(13.0).color(pal.text2)));
                        ui.add_space(16.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button_icon(
                                    ui,
                                    if m.danger { Some(Icon::Trash) } else { None },
                                    &m.confirm_label,
                                    if m.danger { ButtonKind::Danger } else { ButtonKind::Primary },
                                    true,
                                ).clicked() {
                                    confirm_action = Some(m.action.clone());
                                    keep = false;
                                }
                                if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Ghost, true).clicked() {
                                    keep = false;
                                }
                            });
                        });
                    }
                    Modal::Prompt(m) => {
                        modal_header(ui, &pal, Icon::Edit, &m.title, "");
                        ui.add_space(8.0);
                        if !m.label.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&m.label).size(11.5).color(pal.muted)));
                            ui.add_space(4.0);
                        }
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, if m.error.is_some() { pal.red } else { pal.line }))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 46.0);
                                if m.multiline {
                                    ui.add(TextEdit::multiline(&mut m.value).id(Id::unique("nyx-prompt-input")).frame(egui::Frame::NONE).desired_rows(4).desired_width(f32::INFINITY).hint_text(RichText::new(&m.placeholder).color(pal.dim)).text_color(pal.text));
                                } else {
                                    let resp = ui.add(TextEdit::singleline(&mut m.value).id(Id::unique("nyx-prompt-input")).frame(egui::Frame::NONE).desired_width(f32::INFINITY).hint_text(RichText::new(&m.placeholder).color(pal.dim)).text_color(pal.text));
                                    if resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                                        let v = m.value.trim().to_string();
                                        if v.is_empty() {
                                            m.error = Some(tr(lang, "This field is required.", "此项不能为空。", "此欄位不能為空。").into());
                                        } else {
                                            prompt_submit = Some((m.action.clone(), v));
                                            keep = false;
                                        }
                                    }
                                }
                            });
                        if let Some(e) = &m.error {
                            ui.add_space(5.0);
                            ui.add(egui::Label::new(RichText::new(e).size(11.5).color(pal.red)));
                        }
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button(ui, &m.confirm_label, ButtonKind::Primary, true).clicked() {
                                    let v = m.value.trim().to_string();
                                    if v.is_empty() {
                                        m.error = Some(tr(lang, "This field is required.", "此项不能为空。", "此欄位不能為空。").into());
                                    } else {
                                        prompt_submit = Some((m.action.clone(), v));
                                        keep = false;
                                    }
                                }
                                if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Ghost, true).clicked() {
                                    keep = false;
                                }
                            });
                        });
                    }
                    Modal::Ui(m) => {
                        render_ui_modal(
                            ui,
                            &pal,
                            lang,
                            m,
                            modal_w,
                            &mut ui_submit_payload,
                            &mut ui_close,
                            &mut keep,
                            &mut ui_stop_session,
                        );
                    }
                    Modal::Palette(m) => {
                        self.render_palette_modal(ui, ctx, &pal, lang, m, modal_w, &mut run_palette, &mut keep);
                    }
                    Modal::SessionSearch(m) => {
                        self.render_session_search_modal(
                            ui,
                            ctx,
                            &pal,
                            lang,
                            m,
                            modal_w,
                            &mut open_session,
                            &mut keep,
                        );
                    }
                    Modal::Link(m) => {
                        modal_header(ui, &pal, Icon::External, &m.title, "");
                        ui.add_space(8.0);
                        if !m.body.is_empty() {
                            ui.add(egui::Label::new(RichText::new(&m.body).size(12.6).color(pal.text2)));
                            ui.add_space(8.0);
                        }
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 44.0);
                                ui.add(egui::Label::new(RichText::new(&m.url).font(pal.mono(11.0)).color(pal.accent2)).selectable(true));
                            });
                        ui.add_space(14.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button_icon(ui, Some(Icon::External), tr(lang, "Open in browser", "在浏览器中打开", "在瀏覽器中開啟"), ButtonKind::Primary, true).clicked() {
                                    open_url = Some(m.url.clone());
                                    keep = false;
                                }
                                if button(ui, tr(lang, "Copy URL", "复制链接", "複製連結"), ButtonKind::Secondary, true).clicked() {
                                    ui.ctx().copy_text(m.url.clone());
                                }
                                if button(ui, tr(lang, "Close", "关闭", "關閉"), ButtonKind::Ghost, true).clicked() {
                                    keep = false;
                                }
                            });
                        });
                    }
                    Modal::CustomProvider(m) => {
                        modal_header(
                            ui,
                            &pal,
                            Icon::Plus,
                            tr(lang, "Custom provider", "自定义提供商", "自訂供應商"),
                            "",
                        );
                        ui.add_space(6.0);
                        widgets::paragraph(
                            ui,
                            tr(
                                lang,
                                "Writes a provider block into ~/.omp/agent/models.yml. Existing providers and comments are preserved.",
                                "将提供商配置写入 ~/.omp/agent/models.yml，并保留已有提供商与注释。",
                                "將供應商設定寫入 ~/.omp/agent/models.yml，並保留既有供應商與註解。",
                            ),
                            11.8,
                            pal.muted,
                            modal_w - 46.0,
                        );
                        ui.add_space(10.0);
                        let form_w = modal_w - 46.0;
                        ScrollArea::vertical()
                            .id_salt("custom-provider-form")
                            .max_height((ctx.content_rect().height() - 250.0).clamp(260.0, 560.0))
                            .auto_shrink([false, true])
                            .show(ui, |ui| {
                                ui.set_width(form_w);
                                custom_provider_field(
                                    ui,
                                    &pal,
                                    tr(lang, "Provider ID", "提供商 ID", "供應商 ID"),
                                    &mut m.id,
                                    "my-gateway",
                                    false,
                                    false,
                                    form_w,
                                );
                                ui.add_space(8.0);
                                ui.add(egui::Label::new(RichText::new(tr(lang, "Compatibility", "兼容协议", "相容協定")).size(11.5).color(pal.muted)));
                                ui.add_space(4.0);
                                ui.horizontal(|ui| {
                                    if button(
                                        ui,
                                        tr(lang, "OpenAI Compatible", "OpenAI 兼容", "OpenAI 相容"),
                                        if m.api == CustomProviderApi::OpenAiCompatible { ButtonKind::Primary } else { ButtonKind::Secondary },
                                        true,
                                    )
                                    .clicked()
                                    {
                                        m.api = CustomProviderApi::OpenAiCompatible;
                                    }
                                    if button(
                                        ui,
                                        tr(lang, "Anthropic Compatible", "Anthropic 兼容", "Anthropic 相容"),
                                        if m.api == CustomProviderApi::AnthropicCompatible { ButtonKind::Primary } else { ButtonKind::Secondary },
                                        true,
                                    )
                                    .clicked()
                                    {
                                        m.api = CustomProviderApi::AnthropicCompatible;
                                    }
                                    ui.add(egui::Label::new(
                                        RichText::new(m.api.api_value())
                                            .font(pal.mono(10.2))
                                            .color(pal.dim),
                                    ));
                                });
                                ui.add_space(8.0);
                                custom_provider_field(
                                    ui,
                                    &pal,
                                    tr(lang, "Base URL", "Base URL", "Base URL"),
                                    &mut m.base_url,
                                    "https://api.example.com/v1",
                                    false,
                                    false,
                                    form_w,
                                );
                                ui.add_space(8.0);
                                custom_provider_field(
                                    ui,
                                    &pal,
                                    tr(lang, "API key", "API Key", "API Key"),
                                    &mut m.api_key,
                                    tr(lang, "Leave empty for local endpoints", "本地端点可留空", "本機端點可留空"),
                                    true,
                                    false,
                                    form_w,
                                );
                                ui.add_space(5.0);
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(
                                        RichText::new(tr(lang, "No authentication (local endpoint)", "无需认证（本地端点）", "無需認證（本機端點）"))
                                            .size(11.5)
                                            .color(pal.muted),
                                    ));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let _ = switch(ui, &mut m.no_auth, true);
                                    });
                                });
                                ui.add_space(8.0);
                                custom_provider_field(
                                    ui,
                                    &pal,
                                    tr(lang, "Model IDs", "模型 ID", "模型 ID"),
                                    &mut m.model_ids,
                                    tr(lang, "One per line or comma separated", "每行一个或用逗号分隔", "每行一個或以逗號分隔"),
                                    false,
                                    true,
                                    form_w,
                                );
                                ui.add_space(8.0);
                                let half = ((form_w - 8.0) / 2.0).max(120.0);
                                ui.horizontal_top(|ui| {
                                    ui.allocate_ui_with_layout(Vec2::new(half, 0.0), Layout::top_down(Align::Min), |ui| {
                                        ui.set_width(half);
                                        custom_provider_field(
                                            ui,
                                            &pal,
                                            tr(lang, "Context window", "上下文窗口", "上下文視窗"),
                                            &mut m.context_window,
                                            "128000",
                                            false,
                                            false,
                                            half,
                                        );
                                    });
                                    ui.add_space(8.0);
                                    ui.allocate_ui_with_layout(Vec2::new(half, 0.0), Layout::top_down(Align::Min), |ui| {
                                        ui.set_width(half);
                                        custom_provider_field(
                                            ui,
                                            &pal,
                                            tr(lang, "Max output tokens", "最大输出 Token", "最大輸出 Token"),
                                            &mut m.max_tokens,
                                            "8192",
                                            false,
                                            false,
                                            half,
                                        );
                                    });
                                });
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Reasoning model", "推理模型", "推理模型")).size(11.5).color(pal.muted)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let _ = switch(ui, &mut m.reasoning, true);
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Image input", "支持图片输入", "支援圖片輸入")).size(11.5).color(pal.muted)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let _ = switch(ui, &mut m.vision, true);
                                    });
                                });
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Audio input", "支持音频输入", "支援音訊輸入")).size(11.5).color(pal.muted)));
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        let _ = switch(ui, &mut m.audio, true);
                                    });
                                });
                                if supports_custom_video {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Label::new(RichText::new(tr(lang, "Video input", "支持视频输入", "支援影片輸入")).size(11.5).color(pal.muted)));
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            let _ = switch(ui, &mut m.video, true);
                                        });
                                    });
                                }
                            });
                        if let Some(e) = &m.error {
                            ui.add_space(6.0);
                            ui.add(egui::Label::new(RichText::new(e).size(11.5).color(pal.red)));
                        }
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                let save_now = button(
                                    ui,
                                    tr(lang, "Save provider", "保存提供商", "儲存供應商"),
                                    ButtonKind::Primary,
                                    true,
                                )
                                .clicked();
                                if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Ghost, true).clicked() {
                                    keep = false;
                                }
                                if save_now {
                                    let id = m.id.trim().to_string();
                                    let base_url = m.base_url.trim().to_string();
                                    let api_key = m.api_key.trim().to_string();
                                    let models: Vec<crate::backend::CustomProviderModel> = m
                                        .model_ids
                                        .split([',', '\n'])
                                        .map(str::trim)
                                        .filter(|s| !s.is_empty())
                                        .map(|id| crate::backend::CustomProviderModel {
                                            id: id.to_string(),
                                            context_window: m.context_window.trim().parse().unwrap_or(0),
                                            max_tokens: m.max_tokens.trim().parse().unwrap_or(0),
                                            reasoning: m.reasoning,
                                            vision: m.vision,
                                            audio: m.audio,
                                            video: supports_custom_video && m.video,
                                        })
                                        .collect();
                                    let err = if id.is_empty() {
                                        Some(tr(lang, "Provider ID is required.", "提供商 ID 不能为空。", "供應商 ID 不能為空。").to_string())
                                    } else if !id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-')) {
                                        Some(tr(lang, "Provider ID may only contain letters, numbers, '.', '_' and '-'.", "提供商 ID 只能包含字母、数字、'.'、'_' 和 '-'。", "供應商 ID 只能包含字母、數字、'.'、'_' 和 '-'。").to_string())
                                    } else if !(base_url.starts_with("https://") || base_url.starts_with("http://")) {
                                        Some(tr(lang, "Base URL must start with http:// or https://.", "Base URL 必须以 http:// 或 https:// 开头。", "Base URL 必須以 http:// 或 https:// 開頭。").to_string())
                                    } else if !m.no_auth && api_key.is_empty() {
                                        Some(tr(lang, "API key is required unless no authentication is selected.", "API Key 不能为空，除非勾选了无需认证。", "API Key 不能為空，除非勾選了無需認證。").to_string())
                                    } else if models.is_empty() || models.iter().any(|x| x.id.is_empty()) {
                                        Some(tr(lang, "At least one model ID is required.", "至少需要填写一个模型 ID。", "至少需要填寫一個模型 ID。").to_string())
                                    } else if models.iter().any(|x| x.context_window == 0 || x.max_tokens == 0) {
                                        Some(tr(lang, "Context window and max output tokens must be positive numbers.", "上下文窗口和最大输出 Token 必须是正整数。", "上下文視窗和最大輸出 Token 必須是正整數。").to_string())
                                    } else {
                                        None
                                    };
                                    if let Some(e) = err {
                                        m.error = Some(e);
                                    } else {
                                        let cfg = backend::CustomProviderConfig {
                                            id,
                                            api: m.api.api_value().to_string(),
                                            base_url,
                                            api_key,
                                            auth_none: m.no_auth,
                                            models,
                                        };
                                        match backend::save_custom_provider(&self.agent_dir, &cfg) {
                                            Ok(path) => {
                                                m.error = None;
                                                keep = false;
                                                self.models.catalog = None;
                                                self.models.error = None;
                                                self.spawn_models_refresh(ctx);
                                                if self.settings.file_name == "models.yml" || self.settings.file_name == "models.yaml" {
                                                    self.settings.file_doc = None;
                                                    self.settings.file_content.clear();
                                                    self.settings.file_original.clear();
                                                    self.settings.file_loading = false;
                                                    self.spawn_file_read(ctx, self.settings.file_name.clone());
                                                }
                                                self.toast(
                                                    format!("{}: {}", tr(lang, "Custom provider saved", "自定义提供商已保存", "自訂供應商已儲存"), path.display()),
                                                    ToastKind::Success,
                                                );
                                            }
                                            Err(e) => m.error = Some(e),
                                        }
                                    }
                                }
                            });
                        });
                    }
                }
            });

        // Standard pickers and dialogs dismiss when clicking the backdrop. Extension UI modals
        // stay explicit because closing them must send a cancellation response to omp.
        let backdrop_dismissible = matches!(
            &modal,
            Modal::Confirm(_)
                | Modal::Prompt(_)
                | Modal::Palette(_)
                | Modal::SessionSearch(_)
                | Modal::Link(_)
                | Modal::CustomProvider(_)
        );
        if keep && backdrop_dismissible && modal_resp.should_close() {
            keep = false;
        }
        if ui_stop_session {
            keep = false;
            ui_submit_payload = Some(json!({"cancelled": true, "stopped": true}));
            if let Modal::Ui(m) = &modal {
                ui_close = Some(m.id.clone());
            }
        }
        let ui_payload = ui_submit_payload
            .clone()
            .unwrap_or_else(|| json!({"cancelled": true}));
        let ui_record = match &modal {
            Modal::Ui(m) if !keep && (ui_submit_payload.is_some() || ui_close.is_some()) => {
                build_ui_record(m, &ui_payload, lang)
            }
            _ => None,
        };
        let ui_approval = match &modal {
            Modal::Ui(m) if !keep && (ui_submit_payload.is_some() || ui_close.is_some()) => {
                build_tool_approval(m, &ui_payload, lang)
            }
            _ => None,
        };
        let ui_interaction = match &modal {
            Modal::Ui(m) if !keep && (ui_submit_payload.is_some() || ui_close.is_some()) => {
                build_interaction_record(m, &ui_payload, lang)
            }
            _ => None,
        };
        let has_tool_approval = ui_approval.is_some();
        let stop_session_now = ui_stop_session;
        if keep {
            self.modal = Some(modal);
        } else if matches!(modal, Modal::Ui(_)) {
            self.ui_active_id = None;
            self.ui_deadline = None;
        }

        if let Some(action) = confirm_action {
            self.run_confirm_action(ctx, action);
        }
        if let Some((action, value)) = prompt_submit {
            match action {
                PromptAction::RenameSession => {
                    if self.send_rpc(
                        ctx,
                        json!({"type": "set_session_name", "name": value.clone()}),
                        crate::app::RpcKind::SetSessionName { name: value },
                        20000,
                    ) {
                        // response updates state
                    }
                }
                PromptAction::NewGoal => {
                    self.send_rpc(
                        ctx,
                        json!({"type": "goal", "op": "create", "objective": value}),
                        crate::app::RpcKind::Goal,
                        20000,
                    );
                }
            }
        }
        if has_tool_approval {
            if let Some(approval) = ui_approval {
                self.chat.attach_approval(approval);
            }
        }
        if let Some(payload) = ui_submit_payload {
            if !has_tool_approval {
                if let Some(record) = ui_interaction.clone() {
                    let fallback = ui_record.as_ref().map(|(text, _)| text.as_str()).unwrap_or("");
                    self.chat.interaction(record, fallback);
                } else if let Some((text, kind)) = ui_record.clone() {
                    self.chat.system(&text, &kind);
                }
            }
            if let Some(id) = ui_close.take() {
                self.send_ui_response(&id, payload);
            }
            self.ui_active_id = None;
            self.ui_deadline = None;
        } else if let Some(id) = ui_close {
            if !has_tool_approval {
                if let Some(record) = ui_interaction.clone() {
                    let fallback = ui_record.as_ref().map(|(text, _)| text.as_str()).unwrap_or("");
                    self.chat.interaction(record, fallback);
                } else if let Some((text, kind)) = ui_record.clone() {
                    self.chat.system(&text, &kind);
                }
            }
            self.send_ui_response(&id, json!({"cancelled": true}));
            self.ui_active_id = None;
            self.ui_deadline = None;
        }
        if stop_session_now {
            self.handle_abort(ctx);
        }
        if let Some(action) = run_palette {
            self.run_palette_action(ctx, action);
        }
        if let Some((path, cwd)) = open_session {
            self.resume_session(ctx, path, cwd);
        }
        if let Some(url) = open_url {
            let _ = webbrowser::open(&url);
        }
    }

    fn run_confirm_action(&mut self, ctx: &egui::Context, action: ConfirmAction) {
        match action {
            ConfirmAction::NewSession => self.new_session_confirmed(ctx),
            ConfirmAction::Resume { cwd, path } => {
                self.resume_session_confirmed(ctx, path, cwd);
            }
            ConfirmAction::Approval { mode } => self.restart_with_approval(ctx, mode),
            ConfirmAction::DeleteSession { path, title } => {
                let active = self.active_file().as_deref() == Some(path.as_str());
                if active {
                    // Detach the worker first so omp cannot rewrite or keep appending to the
                    // deleted transcript. A fresh session opens once the file is gone.
                    self.halt_worker();
                    self.chat.reset();
                    self.history_raw.clear();
                    self.active_resume = None;
                }
                let agent = self.agent_dir.clone();
                let tx = self.bg_tx.clone();
                let ctx = ctx.clone();
                self.toast(format!("{} · {title}", tr(self.lang, "Deleting session", "正在删除会话", "正在刪除工作階段")), ToastKind::Info);
                std::thread::spawn(move || {
                    let result = backend::delete_session(&agent, &path);
                    let _ = tx.send(crate::app::BgEvent::DeleteSession { path, result, active });
                    ctx.request_repaint();
                });
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn render_palette_modal(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        pal: &Palette,
        lang: Lang,
        m: &mut PaletteModal,
        modal_w: f32,
        run: &mut Option<PaletteAction>,
        keep: &mut bool,
    ) {
        let items = self.palette_items();
        let query = m.query.trim().to_ascii_lowercase();
        let filtered: Vec<&crate::app::PaletteItem> = items
            .iter()
            .filter(|it| {
                query.is_empty()
                    || it.label.to_ascii_lowercase().contains(&query)
                    || it.hint.to_ascii_lowercase().contains(&query)
            })
            .collect();
        if m.index >= filtered.len() {
            m.index = 0;
        }
        // Keyboard handling before TextEdit? TextEdit consumes arrows only with modifiers; we can check input.
        let down = ctx.input(|i| i.key_pressed(Key::ArrowDown));
        let up = ctx.input(|i| i.key_pressed(Key::ArrowUp));
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        if !filtered.is_empty() {
            if down {
                m.index = (m.index + 1) % filtered.len();
            }
            if up {
                m.index = (m.index + filtered.len() - 1) % filtered.len();
            }
            if enter {
                *run = Some(filtered[m.index].action.clone());
                *keep = false;
            }
        }
        egui::Frame::new().inner_margin(Margin::symmetric(4, 4)).show(ui, |ui| {
            ui.set_width(modal_w - 8.0);
            let mut search_rect = None;
            let row = ui.horizontal(|ui| {
                ui.add_space(22.0);
                let resp = ui.add(
                    TextEdit::singleline(&mut m.query)
                        .id(Id::unique("nyx-palette-input"))
                        .frame(egui::Frame::NONE)
                        .desired_width(modal_w - 70.0)
                        .font(FontId::new(16.0, egui::FontFamily::Proportional))
                        .hint_text(RichText::new(tr(lang, "Type a command or search…", "输入命令或搜索…", "輸入命令或搜尋…")).color(pal.dim))
                        .text_color(pal.text),
                );
                search_rect = Some(resp.rect);
                if resp.changed() {
                    m.index = 0;
                }
                if m.query.is_empty() {
                    ui.memory_mut(|mem| mem.request_focus(Id::unique("nyx-palette-input")));
                }
            });
            if let Some(rect) = search_rect {
                let icon_rect = Rect::from_center_size(
                    Pos2::new(row.response.rect.left() + 8.0, rect.center().y),
                    Vec2::splat(16.0),
                );
                paint_icon(ui.painter(), icon_rect, Icon::Search, pal.accent2);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);
        ScrollArea::vertical().id_salt("palette-list").max_height(420.0).auto_shrink([false, false]).show(ui, |ui| {
            if filtered.is_empty() {
                ui.add_space(18.0);
                ui.vertical_centered(|ui| {
                    ui.add(egui::Label::new(RichText::new(tr(lang, "No matching action", "没有匹配的操作", "沒有符合的操作")).size(12.5).color(pal.muted)));
                });
                ui.add_space(18.0);
            }
            for (i, it) in filtered.iter().enumerate() {
                if pop_option(ui, pal, it.icon, &it.label, &it.hint, i == m.index, modal_w - 16.0).clicked() {
                    *run = Some(it.action.clone());
                    *keep = false;
                }
            }
        });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            widgets::kbd(ui, "↑↓");
            ui.add(egui::Label::new(RichText::new(tr(lang, "Navigate", "选择", "選擇")).size(10.2).color(pal.dim)));
            widgets::kbd(ui, "Enter");
            ui.add(egui::Label::new(RichText::new(tr(lang, "Run", "执行", "執行")).size(10.2).color(pal.dim)));
            widgets::kbd(ui, "Esc");
            ui.add(egui::Label::new(RichText::new(tr(lang, "Close", "关闭", "關閉")).size(10.2).color(pal.dim)));
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn render_session_search_modal(
        &mut self,
        ui: &mut Ui,
        ctx: &egui::Context,
        pal: &Palette,
        lang: Lang,
        m: &mut crate::app::SessionSearchModal,
        modal_w: f32,
        open_session: &mut Option<(String, String)>,
        keep: &mut bool,
    ) {
        egui::Frame::new().inner_margin(Margin::symmetric(4, 4)).show(ui, |ui| {
            ui.set_width(modal_w - 8.0);
            let mut search_rect = None;
            let row = ui.horizontal(|ui| {
                ui.add_space(22.0);
                let resp = ui.add(
                    TextEdit::singleline(&mut m.query)
                        .id(Id::unique("nyx-session-search-input"))
                        .frame(egui::Frame::NONE)
                        .desired_width(modal_w - 70.0)
                        .font(FontId::new(16.0, egui::FontFamily::Proportional))
                        .hint_text(
                            RichText::new(tr(
                                lang,
                                "Search sessions, workers or directories…",
                                "搜索会话、Worker 或目录…",
                                "搜尋工作階段、Worker 或目錄…",
                            ))
                            .color(pal.dim),
                        )
                        .text_color(pal.text),
                );
                search_rect = Some(resp.rect);
                if resp.changed() {
                    m.index = 0;
                }
                if m.query.is_empty() {
                    ui.memory_mut(|mem| mem.request_focus(Id::unique("nyx-session-search-input")));
                }
            });
            if let Some(rect) = search_rect {
                let icon_rect = Rect::from_center_size(
                    Pos2::new(row.response.rect.left() + 8.0, rect.center().y),
                    Vec2::splat(16.0),
                );
                paint_icon(ui.painter(), icon_rect, Icon::Search, pal.accent2);
            }
        });
        ui.add_space(4.0);
        ui.separator();
        ui.add_space(4.0);

        let query = m.query.trim().to_ascii_lowercase();
        let items = &self.sessions.items;
        let mut used = vec![false; items.len()];
        let mut groups: Vec<SessionSearchGroup> = Vec::new();
        for worker in &self.workers {
            let cwd = worker.cwd.to_string_lossy().to_string();
            let worker_key = search_workspace_key(&cwd);
            let name_lower = worker.name.to_ascii_lowercase();
            let cwd_lower = cwd.to_ascii_lowercase();
            let worker_hit = query.is_empty() || name_lower.contains(&query) || cwd_lower.contains(&query);
            let mut sessions = Vec::new();
            for (index, s) in items.iter().enumerate() {
                if !s.cwd.is_empty() && search_workspace_key(&s.cwd) == worker_key {
                    used[index] = true;
                    if worker_hit || crate::pages::session_matches(s, &query) {
                        sessions.push(index);
                    }
                }
            }
            if query.is_empty() || !sessions.is_empty() {
                groups.push(SessionSearchGroup {
                    name: worker.name.clone(),
                    cwd,
                    current: worker.id == self.active_worker,
                    sessions,
                });
            }
        }
        let mut unmatched: HashMap<String, Vec<usize>> = HashMap::new();
        for (index, s) in items.iter().enumerate() {
            if used[index] || !crate::pages::session_matches(s, &query) {
                continue;
            }
            unmatched.entry(s.cwd.clone()).or_default().push(index);
        }
        let mut extra: Vec<SessionSearchGroup> = unmatched
            .into_iter()
            .map(|(cwd, sessions)| SessionSearchGroup {
                name: if cwd.is_empty() {
                    tr(lang, "Other sessions", "其他会话", "其他工作階段").to_string()
                } else {
                    crate::app::worker_name(Path::new(&cwd))
                },
                cwd,
                current: false,
                sessions,
            })
            .collect();
        extra.sort_by(|a, b| {
            let a_time = a.sessions.iter().map(|i| items[*i].updated).max().unwrap_or(0);
            let b_time = b.sessions.iter().map(|i| items[*i].updated).max().unwrap_or(0);
            b_time.cmp(&a_time)
        });
        groups.extend(extra);
        let visible: Vec<usize> = groups.iter().flat_map(|g| g.sessions.iter().copied()).collect();
        if m.index >= visible.len() {
            m.index = 0;
        }
        let down = ctx.input(|i| i.key_pressed(Key::ArrowDown));
        let up = ctx.input(|i| i.key_pressed(Key::ArrowUp));
        let enter = ctx.input(|i| i.key_pressed(Key::Enter));
        if !visible.is_empty() {
            if down {
                m.index = (m.index + 1) % visible.len();
            }
            if up {
                m.index = (m.index + visible.len() - 1) % visible.len();
            }
            if enter {
                let s = &items[visible[m.index]];
                *open_session = Some((s.path.clone(), s.cwd.clone()));
                *keep = false;
            }
        }

        ScrollArea::vertical()
            .id_salt("session-search-list")
            .max_height(540.0)
            .auto_shrink([false, true])
            .show(ui, |ui| {
                if self.sessions.loading && items.is_empty() {
                    ui.add_space(28.0);
                    ui.vertical_centered(|ui| {
                        widgets::spinner(ui, 26.0);
                        ui.add_space(8.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr(lang, "Scanning saved sessions…", "正在扫描已保存的会话…", "正在掃描已儲存的工作階段…"))
                                    .size(12.5)
                                    .color(pal.muted),
                            ),
                        );
                    });
                    ui.add_space(28.0);
                    return;
                }
                if groups.is_empty() {
                    ui.add_space(22.0);
                    ui.vertical_centered(|ui| {
                        ui.add(
                            egui::Label::new(
                                RichText::new(if items.is_empty() {
                                    tr(lang, "No saved sessions yet", "还没有保存的会话", "還沒有儲存的工作階段")
                                } else {
                                    tr(lang, "No matching sessions", "没有匹配的会话", "沒有符合的工作階段")
                                })
                                .size(12.5)
                                .color(pal.muted),
                            ),
                        );
                    });
                    ui.add_space(22.0);
                    return;
                }
                let mut flat = 0usize;
                for group in &groups {
                    egui::Frame::new()
                        .fill(alpha(pal.surface2, 150))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(10, 7))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let row = ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                let name = ui.add(egui::Label::new(RichText::new(&group.name).size(13.4).color(pal.text)));
                                if group.current {
                                    badge(ui, tr(lang, "CURRENT", "当前", "目前"), pal.accent2);
                                }
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let count = format!(
                                        "{} {}",
                                        group.sessions.len(),
                                        tr(lang, "sessions", "个会话", "個工作階段")
                                    );
                                    ui.add(egui::Label::new(RichText::new(count).font(pal.mono(10.4)).color(pal.dim)));
                                });
                                name.rect
                            });
                            let icon_rect = Rect::from_center_size(
                                Pos2::new(row.response.rect.left() + 7.0, row.inner.center().y),
                                Vec2::splat(14.0),
                            );
                            paint_icon(ui.painter(), icon_rect, Icon::Folder, pal.accent2);
                            ui.horizontal(|ui| {
                                ui.add_space(22.0);
                                let path = if group.cwd.is_empty() { "—".to_string() } else { group.cwd.clone() };
                                ui.add(
                                    egui::Label::new(RichText::new(path).font(pal.mono(10.5)).color(pal.muted))
                                        .wrap_mode(egui::TextWrapMode::Wrap),
                                );
                            });
                        });
                    ui.add_space(4.0);
                    if group.sessions.is_empty() {
                        ui.add_space(2.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr(lang, "No saved sessions in this worker", "该 Worker 下还没有已保存的会话", "此 Worker 下還沒有已儲存的工作階段"))
                                    .size(11.6)
                                    .color(pal.dim),
                            ),
                        );
                        ui.add_space(6.0);
                        continue;
                    }
                    for index in &group.sessions {
                        let s = &items[*index];
                        let selected = flat == m.index;
                        flat += 1;
                        let inner = egui::Frame::new()
                            .fill(if selected { alpha(pal.accent, 28) } else { Color32::TRANSPARENT })
                            .stroke(if selected {
                                Stroke::new(1.0, alpha(pal.accent, 90))
                            } else {
                                Stroke::NONE
                            })
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(12, 8))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.vertical(|ui| {
                                    ui.add(
                                        egui::Label::new(RichText::new(&s.title).size(13.2).color(if selected { pal.text } else { pal.text2 }))
                                            .truncate(),
                                    );
                                    if !s.preview.is_empty() {
                                        ui.add_space(2.0);
                                        ui.add(
                                            egui::Label::new(RichText::new(&s.preview).size(11.2).color(pal.muted))
                                                .truncate(),
                                        );
                                    }
                                    ui.add_space(3.0);
                                    let meta = format!(
                                        "{} · {} · {}",
                                        if s.model.is_empty() { tr(lang, "unknown model", "未知模型", "未知模型") } else { &s.model },
                                        backend::rel_time(s.updated, lang),
                                        backend::format_size(s.size)
                                    );
                                    ui.add(egui::Label::new(RichText::new(meta).size(10.4).color(pal.dim)).truncate());
                                });
                            });
                        let row_id = Id::unique(("nyx-session-search-row", s.path.as_str()));
                        let resp = ui.interact(inner.response.rect, row_id, Sense::click());
                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if resp.clicked() {
                            *open_session = Some((s.path.clone(), s.cwd.clone()));
                            *keep = false;
                        }
                        ui.add_space(3.0);
                    }
                    ui.add_space(5.0);
                }
            });
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            widgets::kbd(ui, "↑↓");
            ui.add(egui::Label::new(RichText::new(tr(lang, "Navigate", "选择", "選擇")).size(10.2).color(pal.dim)));
            widgets::kbd(ui, "Enter");
            ui.add(egui::Label::new(RichText::new(tr(lang, "Open", "打开", "開啟")).size(10.2).color(pal.dim)));
            widgets::kbd(ui, "Esc");
            ui.add(egui::Label::new(RichText::new(tr(lang, "Close", "关闭", "關閉")).size(10.2).color(pal.dim)));
        });
    }

    // ------------------------------------------------------------------
    // Toasts
    // ------------------------------------------------------------------
    pub fn render_toasts(&mut self, ctx: &egui::Context) {
        if self.toasts.is_empty() {
            return;
        }
        let pal = self.pal;
        let now = self.now;
        let list: Vec<Toast> = self
            .toasts
            .iter()
            .map(|t| Toast {
                id: t.id,
                text: t.text.clone(),
                kind: t.kind,
                until: t.until,
                created: t.created,
            })
            .collect();
        egui::Area::new(Id::unique("nyx-toasts"))
            .order(Order::Tooltip)
            .anchor(Align2::RIGHT_TOP, Vec2::new(-16.0, crate::window_chrome::TITLEBAR_H + 60.0))
            .interactable(false)
            .show(ctx, |ui| {
                ui.vertical(|ui| {
                    for t in list.iter().rev() {
                        let age = (now - t.created).max(0.0) as f32;
                        let remain = (t.until - now).max(0.0) as f32;
                        let appear = (age / 0.18).clamp(0.0, 1.0);
                        let fade = (remain / 0.35).clamp(0.0, 1.0);
                        let a = (appear * fade * 255.0).clamp(0.0, 255.0) as u8;
                        let (icon, color) = match t.kind {
                            ToastKind::Success => (Icon::Check, pal.green),
                            ToastKind::Warning => (Icon::Alert, pal.amber),
                            ToastKind::Error => (Icon::Alert, pal.red),
                            ToastKind::Info => (Icon::Info, pal.accent2),
                        };
                        let max_w = 360.0;
                        let galley = ui.painter().layout(
                            t.text.clone(),
                            FontId::new(12.4, egui::FontFamily::Proportional),
                            Color32::from_rgba_unmultiplied(pal.text.r(), pal.text.g(), pal.text.b(), a),
                            max_w - 50.0,
                        );
                        let w = (galley.size().x + 54.0).clamp(190.0, max_w);
                        let h = (galley.size().y + 22.0).max(44.0);
                        let (rect, _) = ui.allocate_exact_size(Vec2::new(w, h), Sense::hover());
                        let offset_x = (1.0 - appear) * 18.0;
                        let rect = rect.translate(Vec2::new(offset_x, 0.0));
                        ui.painter().rect_filled(rect, CornerRadius::same(11), Color32::from_rgba_unmultiplied(17, 16, 27, (a as f32 * 0.96) as u8));
                        ui.painter().rect_stroke(rect, CornerRadius::same(11), Stroke::new(1.0, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), (a as f32 * 0.42) as u8)), StrokeKind::Inside);
                        ui.painter().rect_filled(
                            Rect::from_min_size(rect.min, Vec2::new(3.0, rect.height() - 2.0)).translate(Vec2::new(0.5, 1.0)),
                            CornerRadius::same(2),
                            Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a),
                        );
                        let ir = Rect::from_min_size(Pos2::new(rect.left() + 16.0, rect.center().y - 8.0), Vec2::splat(16.0));
                        paint_icon(ui.painter(), ir, icon, Color32::from_rgba_unmultiplied(color.r(), color.g(), color.b(), a));
                        ui.painter().galley(
                            Pos2::new(rect.left() + 40.0, rect.center().y - galley.size().y / 2.0),
                            galley,
                            color,
                        );
                        ui.add_space(6.0);
                    }
                });
            });
        // Keep the toast stack in the corner and repaint while entries animate/expire.
        if !self.toasts.is_empty() {
            ctx.request_repaint_after(Duration::from_millis(33));
        }
    }
}

enum GoalAction {
    Pause,
    Resume,
    Drop,
    New,
}

enum MenuAction {
    Rename,
    Compact,
    Stop,
    Tree,
    ForkPicker,
    BranchPicker,
    Handoff,
    ExportHtml,
    Share,
    Record,
    Recordings,
    ClipLatest,
    ClearContext,
    CopyLastReply,
    AbortDeliverQueue,
    AbortRestoreQueue,
    ExtendedContextToggle,
    SlowToggle,
    AutoCompactionToggle,
    AutoRetryToggle,
    CacheWarmingCycle,
    SteeringCycle,
    FollowUpCycle,
    InterruptCycle,
}

fn pop_group_label(ui: &mut Ui, pal: &Palette, text: &str) {
    ui.add_space(6.0);
    widgets::eyebrow(ui, text, pal.dim);
    ui.add_space(2.0);
}

#[allow(clippy::too_many_arguments)]
fn custom_provider_field(
    ui: &mut Ui,
    pal: &Palette,
    label: &str,
    value: &mut String,
    hint: &str,
    password: bool,
    multiline: bool,
    width: f32,
) {
    ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
    ui.add_space(4.0);
    egui::Frame::new()
        .fill(Color32::from_rgb(10, 9, 16))
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(if multiline {
            Margin::symmetric(10, 8)
        } else {
            Margin::symmetric(10, 6)
        })
        .show(ui, |ui| {
            let edit_w = (width - 22.0).max(80.0);
            ui.set_width(edit_w);
            if multiline {
                ui.add(
                    TextEdit::multiline(value)
                        .id(Id::unique(("nyx-custom-provider-field", label)))
                        .frame(egui::Frame::NONE)
                        .desired_rows(3)
                        .desired_width(edit_w)
                        .font(pal.body(13.0))
                        .hint_text(RichText::new(hint).size(12.4).color(pal.dim))
                        .text_color(pal.text),
                );
            } else {
                ui.add(
                    TextEdit::singleline(value)
                        .id(Id::unique(("nyx-custom-provider-field", label)))
                        .frame(egui::Frame::NONE)
                        .desired_width(edit_w)
                        .font(pal.body(13.0))
                        .password(password)
                        .hint_text(RichText::new(hint).size(12.4).color(pal.dim))
                        .text_color(pal.text),
                );
            }
        });
}

fn modal_header(ui: &mut Ui, pal: &Palette, icon: Icon, title: &str, sub: &str) {
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(Vec2::splat(34.0), Sense::hover());
        ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.accent, 34));
        ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, alpha(pal.accent, 90)), StrokeKind::Inside);
        paint_icon(ui.painter(), rect.shrink(9.0), icon, pal.accent2);
        ui.add_space(8.0);
        ui.vertical(|ui| {
            ui.add(egui::Label::new(RichText::new(title).font(pal.display(18.0)).color(pal.text)));
            if !sub.is_empty() {
                ui.add(egui::Label::new(RichText::new(sub).size(11.0).color(pal.muted)));
            }
        });
    });
}

fn pop_option(
    ui: &mut Ui,
    pal: &Palette,
    icon: Icon,
    title: &str,
    desc: &str,
    selected: bool,
    width: f32,
) -> egui::Response {
    let h = if desc.is_empty() { 38.0 } else if desc.chars().count() > 58 { 54.0 } else { 46.0 };
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    if selected {
        ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.accent, 28));
        ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, alpha(pal.accent, 95)), StrokeKind::Inside);
    } else if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.surface3, (hover * 190.0) as u8));
    }
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.center().y - 7.0), Vec2::splat(14.0));
    paint_icon(ui.painter(), ir, icon, if selected { pal.accent2 } else { pal.muted });
    let tg = ui.painter().layout_no_wrap(title.to_string(), FontId::new(12.6, egui::FontFamily::Proportional), if selected { pal.text } else { pal.text2 });
    let ty = if desc.is_empty() { rect.center().y - tg.size().y / 2.0 } else { rect.top() + 7.0 };
    ui.painter().galley(Pos2::new(rect.left() + 34.0, ty), tg.clone(), pal.text2);
    if !desc.is_empty() {
        let dg = ui.painter().layout(desc.to_string(), FontId::new(10.5, egui::FontFamily::Proportional), pal.muted, width - 64.0);
        ui.painter().galley(Pos2::new(rect.left() + 34.0, ty + tg.size().y + 1.0), dg, pal.muted);
    }
    if selected {
        paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.right() - 24.0, rect.center().y - 6.0), Vec2::splat(12.0)), Icon::Check, pal.accent2);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn model_pick_row(ui: &mut Ui, pal: &Palette, lang: Lang, row: &Value, current: bool, width: f32) -> egui::Response {
    let h = 54.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, h), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    if current {
        ui.painter().rect_filled(rect, CornerRadius::same(11), alpha(pal.accent, 22));
        ui.painter().rect_stroke(rect, CornerRadius::same(11), Stroke::new(1.0, alpha(pal.accent, 90)), StrokeKind::Inside);
    } else if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(11), alpha(pal.surface3, (hover * 190.0) as u8));
    }
    let provider = row.get("provider").and_then(Value::as_str).unwrap_or("");
    let id = row.get("id").and_then(Value::as_str).unwrap_or("");
    let name = row.get("name").and_then(Value::as_str).filter(|s| !s.is_empty()).unwrap_or(id);
    let tile = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.center().y - 15.0), Vec2::splat(30.0));
    ui.painter().rect_filled(tile, CornerRadius::same(9), alpha(pal.surface3, 220));
    ui.painter().rect_stroke(tile, CornerRadius::same(9), Stroke::new(1.0, pal.line), StrokeKind::Inside);
    paint_icon(ui.painter(), tile.shrink(7.0), widgets::provider_icon(provider), pal.accent2);
    let ng = ui.painter().layout_no_wrap(crate::pages::truncate(name, 38), FontId::new(12.8, egui::FontFamily::Proportional), pal.text);
    ui.painter().galley(Pos2::new(tile.right() + 10.0, rect.top() + 8.0), ng.clone(), pal.text);
    let role = row.get("role").and_then(Value::as_str).unwrap_or("");
    let x = tile.right() + 16.0 + ng.size().x;
    if !role.is_empty() && x + 70.0 < rect.right() - 88.0 {
        let g = ui.painter().layout_no_wrap(role.to_string(), FontId::new(9.6, egui::FontFamily::Proportional), pal.accent2);
        let w = g.size().x + 12.0;
        let r = Rect::from_min_size(Pos2::new(x, rect.top() + 8.0), Vec2::new(w, 17.0));
        ui.painter().rect_filled(r, CornerRadius::same(5), alpha(pal.accent, 22));
        ui.painter().galley(Pos2::new(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, pal.accent2);
    }
    let idg = ui.painter().layout_no_wrap(crate::pages::truncate(&format!("{provider}/{id}"), 50), pal.mono(10.2), pal.muted);
    ui.painter().galley(Pos2::new(tile.right() + 10.0, rect.top() + 30.0), idg, pal.muted);
    // Right meta
    let mut rx = rect.right() - 10.0;
    if current {
        paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rx - 14.0, rect.center().y - 7.0), Vec2::splat(14.0)), Icon::Check, pal.accent2);
        rx -= 20.0;
    }
    let thinking_len = row.get("thinking").and_then(Value::as_array).map(|a| a.len()).unwrap_or(0);
    let ctxw = row.get("contextWindow").and_then(Value::as_u64);
    let mut metas: Vec<String> = Vec::new();
    if row.get("overContext").and_then(Value::as_bool).unwrap_or(false) {
        metas.push(tr(lang, "Over context", "超出上下文", "超出上下文").into());
    }
    if thinking_len > 0 {
        metas.push(format!("{thinking_len} {}", tr(lang, "levels", "档", "檔")));
    }
    if let Some(c) = ctxw {
        metas.push(backend::format_compact(c));
    }
    if row.get("reasoning").and_then(Value::as_bool).unwrap_or(false) || thinking_len > 0 {
        metas.push(tr(lang, "Reasoning", "推理", "推理").into());
    }
    for m in metas {
        let g = ui.painter().layout_no_wrap(m, FontId::new(9.8, egui::FontFamily::Proportional), pal.muted);
        rx -= g.size().x + 14.0;
        let r = Rect::from_min_size(Pos2::new(rx, rect.center().y - 9.0), Vec2::new(g.size().x + 12.0, 18.0));
        ui.painter().rect_filled(r, CornerRadius::same(6), alpha(pal.surface3, 200));
        ui.painter().galley(Pos2::new(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, pal.muted);
        rx -= 5.0;
        if rx < rect.center().x + 60.0 {
            break;
        }
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn workspace_row(ui: &mut Ui, pal: &Palette, name: &str, path: &str, current: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 42.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    if current {
        ui.painter().rect_filled(rect, CornerRadius::same(9), alpha(pal.accent, 24));
        ui.painter().rect_stroke(rect, CornerRadius::same(9), Stroke::new(1.0, alpha(pal.accent, 80)), StrokeKind::Inside);
    } else if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(9), alpha(pal.surface3, (hover * 180.0) as u8));
    }
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 10.0, rect.top() + 9.0), Vec2::splat(14.0));
    paint_icon(ui.painter(), ir, Icon::Folder, pal.accent2);
    let ng = ui.painter().layout_no_wrap(name.to_string(), FontId::new(12.4, egui::FontFamily::Proportional), pal.text);
    ui.painter().galley(Pos2::new(rect.left() + 32.0, rect.top() + 5.0), ng, pal.text);
    let pg = ui.painter().layout_no_wrap(crate::pages::truncate(path, 48), FontId::new(10.0, egui::FontFamily::Proportional), pal.muted);
    ui.painter().galley(Pos2::new(rect.left() + 32.0, rect.top() + 22.0), pg, pal.muted);
    if current {
        paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.right() - 24.0, rect.center().y - 6.0), Vec2::splat(12.0)), Icon::Check, pal.accent2);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}


// ----------------------------------------------------------------------
// Extension UI modal rendering
// ----------------------------------------------------------------------

/// Handle one click on a `select` option. Single-choice selects (including tool approvals)
/// submit immediately; multi-choice selects toggle markable choices and submit action rows.
fn apply_select_pick(selected: &mut Vec<usize>, i: usize, multi: bool, markable: usize, total: usize) -> bool {
    if i >= total {
        return false;
    }
    let is_action = markable > 0 && i >= markable;
    if multi {
        if is_action {
            selected.clear();
            selected.push(i);
            true
        } else {
            if let Some(pos) = selected.iter().position(|x| *x == i) {
                selected.remove(pos);
            } else {
                selected.push(i);
            }
            false
        }
    } else {
        selected.clear();
        selected.push(i);
        true
    }
}

#[allow(clippy::too_many_arguments)]
fn render_ui_modal(
    ui: &mut Ui,
    pal: &Palette,
    lang: Lang,
    m: &mut UiModal,
    modal_w: f32,
    submit: &mut Option<Value>,
    close_id: &mut Option<String>,
    keep: &mut bool,
    stop_session: &mut bool,
) {
    let (icon, default_title) = match m.method.as_str() {
        "confirm" => (Icon::Info, "Confirm"),
        "select" => (if m.approval { Icon::Shield } else { Icon::Settings }, if m.approval { "Permission request" } else { "Choose an option" }),
        "input" => (if m.secret { Icon::Lock } else { Icon::Edit }, "Input"),
        "editor" => (Icon::Edit, "Editor"),
        "ask" => (Icon::Info, "Questions"),
        "form" => (Icon::Plan, "Form"),
        _ => (Icon::Info, "Request"),
    };
    let title = if m.title.is_empty() {
        match m.method.as_str() {
            "confirm" => tr(lang, "Confirm", "确认", "確認"),
            "select" => if m.approval { tr(lang, "Permission request", "权限请求", "權限請求") } else { tr(lang, "Choose an option", "请选择", "請選擇") },
            "input" => tr(lang, "Input", "输入", "輸入"),
            "editor" => tr(lang, "Editor", "编辑器", "編輯器"),
            "ask" => tr(lang, "Questions", "问题", "問題"),
            "form" => tr(lang, "Form", "表单", "表單"),
            _ => default_title,
        }
    } else {
        &m.title
    };
    let sub = match m.method.as_str() {
        "select" if m.approval => tr(lang, "omp needs your approval before running a tool.", "omp 需要你的批准后才能运行工具。", "omp 需要你的核准後才能執行工具。").to_string(),
        _ => String::new(),
    };
    modal_header(ui, pal, icon, title, &sub);
    ui.add_space(8.0);
    if let Some(err) = &m.error {
        egui::Frame::new()
            .fill(alpha(pal.red, 16))
            .stroke(Stroke::new(1.0, alpha(pal.red, 80)))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(Margin::symmetric(10, 6))
            .show(ui, |ui| {
                ui.set_width(modal_w - 36.0);
                ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
            });
        ui.add_space(6.0);
    }
    // badges
    let mut badge_row = false;
    if m.method == "select" {
        if m.approval {
            badge(ui, tr(lang, "Approval", "需要批准", "需要核准"), pal.amber);
            badge_row = true;
        }
        if m.plan_file.is_some() {
            badge(ui, tr(lang, "Plan approval", "计划审批", "計畫核准"), pal.blue);
            badge_row = true;
        }
        if m.multi {
            badge(ui, tr(lang, "Multiple choice", "可多选", "可多選"), pal.muted);
            badge_row = true;
        }
    }
    if badge_row {
        ui.add_space(6.0);
    }
    let approval_parts = if m.method == "select" && m.approval {
        Some(split_approval_message(&m.message))
    } else {
        None
    };
    if let Some((reason, command, other)) = approval_parts.filter(|(reason, command, other)| {
        reason.is_some() || command.is_some() || !other.trim().is_empty()
    }) {
        ui.add_space(2.0);
        if let Some(reason) = reason {
            widgets::eyebrow(ui, tr(lang, "REASON", "原因", "原因"), pal.dim);
            ui.add_space(4.0);
            ui.add(
                egui::Label::new(RichText::new(reason).size(12.5).color(pal.text2))
                    .wrap_mode(egui::TextWrapMode::Wrap)
                    .selectable(true),
            );
            ui.add_space(9.0);
        }
        if let Some(command) = command {
            widgets::eyebrow(ui, tr(lang, "COMMAND", "命令", "命令"), pal.amber);
            ui.add_space(5.0);
            egui::Frame::new()
                .fill(Color32::from_rgb(8, 7, 14))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(11, 9))
                .show(ui, |ui| {
                    ui.set_width((modal_w - 64.0).max(160.0));
                    ScrollArea::vertical()
                        .id_salt("nyx-approval-command")
                        .max_height(260.0)
                        .auto_shrink([false, true])
                        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                        .show(ui, |ui| {
                            let wrap_w = ui.available_width().max(140.0);
                            let mut job = crate::syntax::highlight(
                                &command,
                                SyntaxLang::Shell,
                                pal.mono(11.8),
                                18.0,
                                pal,
                            );
                            job.wrap.max_width = wrap_w;
                            ui.add(egui::Label::new(job).selectable(true));
                        });
                });
            ui.add_space(8.0);
        }
        if !other.trim().is_empty() {
            ui.add(
                egui::Label::new(RichText::new(other.trim()).size(12.5).color(pal.text2))
                    .wrap_mode(egui::TextWrapMode::Wrap)
                    .selectable(true),
            );
            ui.add_space(8.0);
        }
    } else if !m.message.trim().is_empty() && m.method != "form" && m.method != "ask" {
        ui.add_space(2.0);
        let looks_code = m.message.contains("Code:") || m.message.contains("Language:") || m.message.contains('\n');
        if looks_code {
            egui::Frame::new()
                .fill(Color32::from_rgb(10, 9, 16))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(11, 8))
                .show(ui, |ui| {
                    ui.set_width(modal_w - 56.0);
                    let job = crate::syntax::highlight(
                        m.message.trim(),
                        SyntaxLang::Shell,
                        pal.mono(11.8),
                        17.5,
                        pal,
                    );
                    ui.add(egui::Label::new(job).selectable(true));
                });
        } else {
            ui.add(egui::Label::new(RichText::new(&m.message).size(13.2).color(pal.text2)));
        }
        ui.add_space(6.0);
    }

    let mut submit_now = false;
    match m.method.as_str() {
        "confirm" => {
            if m.message.trim().is_empty() {
                ui.add(egui::Label::new(RichText::new(tr(lang, "Proceed?", "是否继续？", "是否繼續？")).size(13.0).color(pal.text2)));
            }
            submit_now = false;
        }
        "input" => {
            ui.memory_mut(|mem| mem.request_focus(Id::unique("nyx-ui-input")));
            egui::Frame::new()
                .fill(Color32::from_rgb(10, 9, 16))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(modal_w - 44.0);
                    ui.add(
                        TextEdit::singleline(&mut m.value)
                            .id(Id::unique("nyx-ui-input"))
                            .frame(egui::Frame::NONE)
                            .password(m.secret)
                            .font(if m.secret { pal.mono(12.6) } else { pal.body(13.4) })
                            .desired_width(f32::INFINITY)
                            .hint_text(RichText::new(&m.placeholder).color(pal.dim))
                            .text_color(pal.text),
                    );
                });
        }
        "editor" => {
            ui.memory_mut(|mem| mem.request_focus(Id::unique("nyx-ui-editor")));
            egui::Frame::new()
                .fill(Color32::from_rgb(10, 9, 16))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(10))
                .inner_margin(Margin::symmetric(10, 7))
                .show(ui, |ui| {
                    ui.set_width(modal_w - 44.0);
                    ui.add(
                        TextEdit::multiline(&mut m.value)
                            .id(Id::unique("nyx-ui-editor"))
                            .frame(egui::Frame::NONE)
                            .font(pal.mono(12.4))
                            .desired_rows(11)
                            .desired_width(f32::INFINITY)
                            .text_color(pal.text2),
                    );
                });
        }
        "select" => {
            if let Some(pf) = &m.plan_file {
                ui.add_space(4.0);
                egui::Frame::new()
                    .fill(Color32::from_rgb(10, 9, 16))
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::symmetric(10, 6))
                    .show(ui, |ui| {
                        ui.set_width(modal_w - 44.0);
                        ui.add(egui::Label::new(RichText::new(pf).font(pal.mono(11.0)).color(pal.text2)).selectable(true));
                    });
                ui.add_space(5.0);
            }
            let markable = m.markable.min(m.options.len());
            for (i, label) in m.options.iter().enumerate() {
                let selected = m.selected.contains(&i);
                let desc = m.option_descs.get(i).map(|s| s.as_str()).unwrap_or("");
                let resp = pop_option(ui, pal, if selected { Icon::Check } else { Icon::ChevronRight }, label, desc, selected, modal_w - 44.0);
                if resp.clicked() {
                    let action_row = markable > 0 && i >= markable;
                    let picked = apply_select_pick(&mut m.selected, i, m.multi, markable, m.options.len());
                    if !m.approval && !m.multi && !action_row {
                        m.custom.clear();
                    }
                    if picked && (m.approval || action_row) {
                        submit_now = true;
                    }
                }
            }
            if !m.multi && !m.approval {
                ui.add_space(6.0);
                let changed = egui::Frame::new()
                    .fill(Color32::from_rgb(10, 9, 16))
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(9, 5))
                    .show(ui, |ui| {
                        ui.set_width(modal_w - 54.0);
                        ui.add(
                            TextEdit::singleline(&mut m.custom)
                                .id(Id::unique("nyx-select-custom"))
                                .frame(egui::Frame::NONE)
                                .desired_width(f32::INFINITY)
                                .hint_text(RichText::new(tr(lang, "Or type your own reply…", "或输入自己的回复…", "或輸入自己的回覆…")).color(pal.dim))
                                .text_color(pal.text),
                        )
                        .changed()
                    })
                    .inner;
                if changed && !m.custom.trim().is_empty() {
                    m.selected.clear();
                }
            }
        }
        "ask" => {
            ScrollArea::vertical().id_salt("nyx-ui-ask").max_height(430.0).auto_shrink([false, false]).show(ui, |ui| {
                for (qi, q) in m.questions.iter_mut().enumerate() {
                    if qi > 0 {
                        ui.add_space(8.0);
                        ui.separator();
                        ui.add_space(8.0);
                    }
                    ui.horizontal(|ui| {
                        if !q.header.is_empty() {
                            badge(ui, &q.header, pal.muted);
                        }
                        if q.multi {
                            badge(ui, tr(lang, "Multiple choice", "可多选", "可多選"), pal.dim);
                        }
                    });
                    if !q.question.is_empty() {
                        ui.add_space(3.0);
                        ui.add(egui::Label::new(RichText::new(&q.question).size(13.4).color(pal.text)));
                        ui.add_space(4.0);
                    }
                    for (oi, opt) in q.options.iter().enumerate() {
                        let selected = q.selected.contains(&oi);
                        let resp = pop_option(ui, pal, if selected { Icon::Check } else { Icon::ChevronRight }, &opt.label, &opt.description, selected, modal_w - 50.0);
                        if resp.clicked() {
                            if q.multi {
                                if selected {
                                    if let Some(pos) = q.selected.iter().position(|x| *x == oi) {
                                        q.selected.remove(pos);
                                    }
                                } else {
                                    q.selected.push(oi);
                                }
                            } else {
                                q.selected = vec![oi];
                                q.custom.clear();
                            }
                        }
                        if !opt.preview.is_empty() && selected {
                            let pv = crate::pages::truncate(&opt.preview, 160);
                            ui.add(egui::Label::new(RichText::new(pv).font(pal.mono(10.4)).color(pal.muted)));
                            ui.add_space(2.0);
                        }
                    }
                    ui.add_space(4.0);
                    let custom_changed = egui::Frame::new()
                        .fill(Color32::from_rgb(10, 9, 16))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin::symmetric(9, 5))
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 60.0);
                            let custom_id = Id::unique(("nyx-ask-custom", qi));
                            ui.add(
                                TextEdit::singleline(&mut q.custom)
                                    .id(custom_id)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(RichText::new(tr(lang, "Or type your own reply…", "或输入自己的回复…", "或輸入自己的回覆…")).color(pal.dim))
                                    .text_color(pal.text),
                            )
                            .changed()
                        })
                        .inner;
                    if custom_changed && !q.custom.trim().is_empty() && !q.multi {
                        q.selected.clear();
                    }
                    ui.add_space(3.0);
                }
            });
        }
        "form" => {
            if m.fields.is_empty() {
                ui.add(egui::Label::new(RichText::new(tr(lang, "This form has no fields Nyx can render.", "这个表单没有可渲染的字段。", "這個表單沒有可呈現的欄位。")).size(12.2).color(pal.muted)));
            }
            ScrollArea::vertical().id_salt("nyx-ui-form").max_height(420.0).auto_shrink([false, false]).show(ui, |ui| {
                let mut i = 0usize;
                while i < m.fields.len() {
                    if m.fields[i].kind == FormKind::Radio {
                        // Group any radio fields sharing a name.
                        let group_name = m.fields[i].name.clone();
                        let indices: Vec<usize> = m
                            .fields
                            .iter()
                            .enumerate()
                            .filter(|(_, f)| f.kind == FormKind::Radio && f.name == group_name)
                            .map(|(idx, _)| idx)
                            .collect();
                        if let Some(first_idx) = indices.first() {
                            if *first_idx != i {
                                i += 1;
                                continue;
                            }
                        }
                        let mut label = {
                            let f = &m.fields[i];
                            if !f.group_title.is_empty() {
                                f.group_title.clone()
                            } else if f.label.is_empty() {
                                group_name.clone()
                            } else {
                                f.label.clone()
                            }
                        };
                        if indices.iter().any(|&idx| m.fields[idx].required) {
                            label.push_str(" *");
                        }
                        ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
                        ui.add_space(3.0);
                        let mut chosen = indices.iter().find(|&&idx| m.fields[idx].checked).copied();
                        let group_enabled = indices.iter().any(|&idx| !m.fields[idx].disabled);
                        for &idx in &indices {
                            let selected = chosen == Some(idx);
                            let olabel = m.fields[idx].label.clone();
                            if pop_option(ui, pal, if selected { Icon::Check } else { Icon::ChevronRight }, &olabel, "", selected, modal_w - 50.0).clicked()
                                && group_enabled
                            {
                                chosen = Some(idx);
                            }
                        }
                        if let Some(c) = chosen {
                            for &idx in &indices {
                                m.fields[idx].checked = idx == c;
                            }
                        }
                        ui.add_space(6.0);
                        i += 1;
                        continue;
                    }
                    let field = &mut m.fields[i];
                    let mut label = if field.label.is_empty() { field.name.clone() } else { field.label.clone() };
                    if field.required {
                        label.push_str(" *");
                    }
                    let editable = !field.disabled && !field.readonly;
                    match field.kind {
                        FormKind::Radio | FormKind::Hidden => {}
                        FormKind::Checkbox => {
                            let mut checked = field.checked;
                            if switch(ui, &mut checked, editable).changed() {
                                field.checked = checked;
                            }
                            let color = if editable { pal.text2 } else { pal.muted };
                            ui.add(egui::Label::new(RichText::new(label).size(12.2).color(color)));
                            ui.add_space(8.0);
                        }
                        FormKind::Select => {
                            ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
                            ui.add_space(3.0);
                            let current_label = field
                                .options
                                .iter()
                                .find(|(v, _)| v == &field.value)
                                .map(|(_, l)| l.clone())
                                .unwrap_or_else(|| field.value.clone());
                            ui.add_enabled_ui(editable, |ui| {
                                egui::ComboBox::from_id_salt(("nyx-form-select", i))
                                    .selected_text(current_label)
                                    .width(modal_w - 50.0)
                                    .show_ui(ui, |ui| {
                                        for (v, l) in &field.options {
                                            ui.selectable_value(&mut field.value, v.clone(), l);
                                        }
                                    });
                            });
                            ui.add_space(8.0);
                        }
                        FormKind::Range => {
                            ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
                            ui.add_space(3.0);
                            let min = field.min.trim().parse::<f64>().unwrap_or(0.0);
                            let max0 = field.max.trim().parse::<f64>().unwrap_or(100.0);
                            let max = if max0 > min { max0 } else { min + 100.0 };
                            let step = field.step.trim().parse::<f64>().ok().filter(|s| *s > 0.0).unwrap_or(1.0);
                            let mut value = field.value.trim().parse::<f64>().unwrap_or((min + max) / 2.0).clamp(min, max);
                            let slider = egui::Slider::new(&mut value, min..=max).step_by(step);
                            let resp = ui.add_enabled(editable, slider);
                            if resp.changed() {
                                field.value = format!("{value}");
                            }
                            ui.add_space(8.0);
                        }
                        FormKind::Color => {
                            ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
                            ui.add_space(3.0);
                            let mut rgb = parse_hex_color(&field.value).unwrap_or([0, 0, 0]);
                            let resp = ui.add_enabled_ui(editable, |ui| ui.color_edit_button_srgb(&mut rgb)).inner;
                            if resp.changed() {
                                field.value = format!("#{:02x}{:02x}{:02x}", rgb[0], rgb[1], rgb[2]);
                            }
                            ui.add_space(8.0);
                        }
                        FormKind::TextArea => {
                            ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
                            ui.add_space(3.0);
                            let placeholder = field.placeholder.clone();
                            egui::Frame::new()
                                .fill(Color32::from_rgb(10, 9, 16))
                                .stroke(Stroke::new(1.0, pal.line))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(9, 6))
                                .show(ui, |ui| {
                                    ui.set_width(modal_w - 50.0);
                                    ui.add(
                                        TextEdit::multiline(&mut field.value)
                                            .frame(egui::Frame::NONE)
                                            .desired_rows(3)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(RichText::new(placeholder).color(pal.dim))
                                            .interactive(editable)
                                            .text_color(pal.text),
                                    );
                                });
                            ui.add_space(8.0);
                        }
                        FormKind::Text | FormKind::Number | FormKind::Secret => {
                            ui.add(egui::Label::new(RichText::new(label).size(11.5).color(pal.muted)));
                            ui.add_space(3.0);
                            let placeholder = field.placeholder.clone();
                            egui::Frame::new()
                                .fill(Color32::from_rgb(10, 9, 16))
                                .stroke(Stroke::new(1.0, pal.line))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin::symmetric(9, 5))
                                .show(ui, |ui| {
                                    ui.set_width(modal_w - 50.0);
                                    ui.add(
                                        TextEdit::singleline(&mut field.value)
                                            .frame(egui::Frame::NONE)
                                            .password(field.kind == FormKind::Secret)
                                            .desired_width(f32::INFINITY)
                                            .hint_text(RichText::new(placeholder).color(pal.dim))
                                            .interactive(editable)
                                            .text_color(pal.text),
                                    );
                                });
                            ui.add_space(8.0);
                        }
                    }
                    i += 1;
                }
            });
        }
        _ => {}
    }

    ui.add_space(10.0);
    let approval_select = m.method == "select" && m.approval && !m.multi;
    let can_stop = matches!(m.method.as_str(), "select" | "ask");
    let confirm_label = tr(lang, "Confirm", "确认", "確認");
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let confirm_clicked = if approval_select {
                false
            } else {
                button(ui, confirm_label, ButtonKind::Primary, true).clicked()
            };
            let stop_clicked = can_stop
                && button(
                    ui,
                    tr(lang, "Stop session", "停止会话", "停止工作階段"),
                    ButtonKind::Danger,
                    true,
                )
                .clicked();
            if stop_clicked {
                *stop_session = true;
            }
            if confirm_clicked || submit_now {
                match m.method.as_str() {
                    "confirm" => {
                        *submit = Some(json!({"confirmed": true}));
                        *close_id = Some(m.id.clone());
                        *keep = false;
                    }
                    "input" | "editor" => {
                        *submit = Some(json!({"value": m.value.clone()}));
                        *close_id = Some(m.id.clone());
                        *keep = false;
                    }
                    "select" => {
                        let custom = m.custom.trim().to_string();
                        if !custom.is_empty() {
                            *submit = Some(json!({"value": custom}));
                            *close_id = Some(m.id.clone());
                            *keep = false;
                        } else if m.selected.is_empty() {
                            m.error = Some(tr(lang, "Choose an option.", "请选择一个选项。", "請選擇一個選項。").into());
                        } else {
                            let mut labels: Vec<String> = m.selected.iter().filter_map(|i| m.options.get(*i).cloned()).collect();
                            labels.sort_by_key(|l| m.options.iter().position(|o| o == l));
                            *submit = Some(json!({"value": labels.join(", ")}));
                            *close_id = Some(m.id.clone());
                            *keep = false;
                        }
                    }
                    "ask" => {
                        let mut out = Vec::new();
                        let mut error = None;
                        for q in &m.questions {
                            let mut labels: Vec<String> = q.selected.iter().filter_map(|i| q.options.get(*i).map(|o| o.label.clone())).collect();
                            labels.sort_by_key(|l| q.options.iter().position(|o| &o.label == l));
                            let custom = q.custom.trim().to_string();
                            if labels.is_empty() && custom.is_empty() && !q.multi {
                                error = Some(tr(lang, "Answer every question first.", "请先回答每个问题。", "請先回答每個問題。").into());
                                break;
                            }
                            let mut entry = Map::new();
                            entry.insert("id".into(), json!(q.id));
                            entry.insert("selectedOptions".into(), json!(labels));
                            if !custom.is_empty() {
                                entry.insert("customInput".into(), json!(custom));
                            }
                            out.push(Value::Object(entry));
                        }
                        if let Some(e) = error {
                            m.error = Some(e);
                        } else {
                            *submit = Some(json!({"answers": out}));
                            *close_id = Some(m.id.clone());
                            *keep = false;
                        }
                    }
                    "form" => {
                        let mut data = Map::new();
                        let mut error: Option<String> = None;
                        let mut seen_radios: HashSet<String> = HashSet::new();
                        for f in &m.fields {
                            let label = if f.label.is_empty() { f.name.as_str() } else { f.label.as_str() };
                            if f.kind == FormKind::Hidden {
                                if !f.disabled {
                                    data.insert(f.name.clone(), json!(f.value));
                                }
                                continue;
                            }
                            if f.kind == FormKind::Radio {
                                if !seen_radios.insert(f.name.clone()) {
                                    continue;
                                }
                                let group: Vec<&FormField> = m
                                    .fields
                                    .iter()
                                    .filter(|x| x.kind == FormKind::Radio && x.name == f.name)
                                    .collect();
                                match group.iter().find(|x| x.checked && !x.disabled) {
                                    Some(chosen) => {
                                        data.insert(f.name.clone(), json!(chosen.value));
                                    }
                                    None if group.iter().any(|x| x.required && !x.disabled) => {
                                        error.get_or_insert_with(|| {
                                            format!("{}: {label}", tr(lang, "Required field", "必填项", "必填欄位"))
                                        });
                                    }
                                    None => {}
                                }
                                continue;
                            }
                            if f.disabled {
                                continue;
                            }
                            if f.required {
                                let missing = match f.kind {
                                    FormKind::Checkbox => !f.checked,
                                    _ => f.value.trim().is_empty(),
                                };
                                if missing {
                                    error.get_or_insert_with(|| {
                                        format!("{}: {label}", tr(lang, "Required field", "必填项", "必填欄位"))
                                    });
                                    continue;
                                }
                            }
                            match f.kind {
                                FormKind::Checkbox => {
                                    if f.checked {
                                        let value = if f.value.is_empty() || f.value == "on" { json!(true) } else { json!(f.value) };
                                        data.insert(f.name.clone(), value);
                                    }
                                }
                                FormKind::Number | FormKind::Range => {
                                    let v = f.value.trim();
                                    if !v.is_empty() {
                                        if let Ok(n) = v.parse::<f64>() {
                                            data.insert(f.name.clone(), json!(n));
                                        } else {
                                            error.get_or_insert_with(|| {
                                                format!("{}: {label}", tr(lang, "Not a number", "不是有效数字", "不是有效數字"))
                                            });
                                        }
                                    }
                                }
                                _ => {
                                    if !f.value.is_empty() {
                                        data.insert(f.name.clone(), json!(f.value));
                                    }
                                }
                            }
                        }
                        if let Some(e) = error {
                            m.error = Some(e);
                        } else {
                            m.error = None;
                            *submit = Some(json!({"data": Value::Object(data)}));
                            *close_id = Some(m.id.clone());
                            *keep = false;
                        }
                    }
                    _ => {}
                }
            }
        });
    });
}

// ----------------------------------------------------------------------
// Extension UI request parsing
// ----------------------------------------------------------------------

fn str_field(req: &Value, keys: &[&str]) -> String {
    keys.iter()
        .find_map(|k| req.get(*k).and_then(Value::as_str))
        .unwrap_or("")
        .to_string()
}

/// Split omp's approval message (`Reason: …` + `Command: …`) into independently styled
/// sections. Any text that doesn't match those labels is kept in `other`.
fn split_approval_message(raw: &str) -> (Option<String>, Option<String>, String) {
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Section {
        Other,
        Reason,
        Command,
    }
    let mut reason: Vec<String> = Vec::new();
    let mut command: Vec<String> = Vec::new();
    let mut other: Vec<String> = Vec::new();
    let mut section = Section::Other;
    for raw_line in raw.lines() {
        let line = raw_line.trim_end();
        let trimmed = line.trim_start();
        if let Some(rest) = trimmed.strip_prefix("Reason:") {
            if let Some((r, c)) = rest.split_once(" Command:") {
                if !r.trim().is_empty() {
                    reason.push(r.trim().to_string());
                }
                if !c.trim().is_empty() {
                    command.push(c.trim().to_string());
                }
                section = Section::Command;
                continue;
            }
            section = Section::Reason;
            if !rest.trim().is_empty() {
                reason.push(rest.trim().to_string());
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("Command:") {
            section = Section::Command;
            if !rest.trim().is_empty() {
                command.push(rest.trim().to_string());
            }
            continue;
        }
        match section {
            Section::Other => other.push(line.to_string()),
            Section::Reason => {
                if !trimmed.is_empty() {
                    reason.push(trimmed.to_string());
                }
            }
            Section::Command => command.push(line.to_string()),
        }
    }
    let join = |parts: Vec<String>| {
        let joined = parts.join("\n");
        let trimmed = joined.trim().to_string();
        if trimmed.is_empty() { None } else { Some(trimmed) }
    };
    (join(reason), join(command), other.join("\n").trim().to_string())
}

/// Build the structured approval record that gets attached to the tool task it gates.
fn build_tool_approval(m: &UiModal, payload: &Value, lang: Lang) -> Option<ToolApproval> {
    if m.method != "select" || !m.approval {
        return None;
    }
    let stopped = payload.get("stopped").and_then(Value::as_bool).unwrap_or(false);
    let cancelled = payload.get("cancelled").and_then(Value::as_bool).unwrap_or(false);
    let selected: Vec<String> = m
        .selected
        .iter()
        .filter_map(|i| m.options.get(*i).cloned())
        .collect();
    let outcome = if stopped {
        ApprovalOutcome::Stopped
    } else if cancelled {
        ApprovalOutcome::Cancelled
    } else if selected.iter().any(|s| {
        let s = s.to_ascii_lowercase();
        s.contains("deny") || s.contains("reject") || s.contains("block") || s.contains("拒绝") || s.contains("拒絕")
    }) {
        ApprovalOutcome::Denied
    } else {
        ApprovalOutcome::Approved
    };
    let result = match outcome {
        ApprovalOutcome::Stopped => tr(lang, "Stopped session", "已停止会话", "已停止工作階段").to_string(),
        ApprovalOutcome::Cancelled => tr(lang, "Cancelled", "已取消", "已取消").to_string(),
        _ if selected.is_empty() => {
            payload.get("value").and_then(Value::as_str).unwrap_or("Approved").to_string()
        }
        _ => selected.join(", "),
    };
    let (reason, command, other) = split_approval_message(&m.message);
    let title = if m.title.trim().is_empty() {
        tr(lang, "Permission request", "权限请求", "權限請求").to_string()
    } else {
        m.title.trim().to_string()
    };
    let tool_name = title
        .strip_prefix("Allow tool:")
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("")
        .to_string();
    Some(ToolApproval {
        tool_name,
        title,
        reason,
        command,
        other,
        options: m.options.clone(),
        selected,
        result,
        outcome,
    })
}

/// Build the structured in-conversation card for non-approval omp UI interactions.
fn build_interaction_record(
    m: &UiModal,
    payload: &Value,
    lang: Lang,
) -> Option<InteractionRecord> {
    if m.approval {
        return None;
    }
    let stopped = payload.get("stopped").and_then(Value::as_bool).unwrap_or(false);
    let cancelled = payload.get("cancelled").and_then(Value::as_bool).unwrap_or(false);
    let title = if m.title.trim().is_empty() {
        match m.method.as_str() {
            "confirm" => tr(lang, "Confirm", "确认", "確認"),
            "select" => tr(lang, "Choose an option", "请选择", "請選擇"),
            "ask" => tr(lang, "Questions", "问题", "問題"),
            "input" => tr(lang, "Input", "输入", "輸入"),
            "editor" => tr(lang, "Editor", "编辑器", "編輯器"),
            "form" => tr(lang, "Form", "表单", "表單"),
            _ => tr(lang, "Interaction", "交互", "互動"),
        }
        .to_string()
    } else {
        m.title.trim().to_string()
    };
    let body = m.message.trim().to_string();
    if stopped {
        return Some(InteractionRecord {
            title,
            status: tr(lang, "Session stopped", "已停止会话", "已停止工作階段").to_string(),
            body,
            sections: vec![InteractionSection {
                question: String::new(),
                options: Vec::new(),
                answer: tr(lang, "Stopped session", "已停止会话", "已停止工作階段").to_string(),
            }],
            cancelled: true,
            stopped: true,
        });
    }
    let status = if cancelled {
        tr(lang, "Cancelled", "已取消", "已取消").to_string()
    } else {
        match m.method.as_str() {
            "select" => tr(lang, "Choice submitted", "已提交选择", "已提交選擇"),
            "ask" => tr(lang, "Answers submitted", "已提交回答", "已提交回答"),
            "confirm" => tr(lang, "Confirmation", "确认", "確認"),
            "input" | "editor" => tr(lang, "Input submitted", "已提交输入", "已提交輸入"),
            "form" => tr(lang, "Form submitted", "已提交表单", "已提交表單"),
            _ => tr(lang, "Interaction", "交互", "互動"),
        }
        .to_string()
    };
    let mut sections = Vec::new();
    match m.method.as_str() {
        "select" => {
            let options = m
                .options
                .iter()
                .enumerate()
                .map(|(i, label)| InteractionOption {
                    label: label.clone(),
                    selected: m.selected.contains(&i),
                })
                .collect();
            let chosen: Vec<String> = m
                .selected
                .iter()
                .filter_map(|i| m.options.get(*i).cloned())
                .collect();
            let custom = m.custom.trim();
            let answer = if cancelled {
                tr(lang, "Cancelled", "已取消", "已取消").to_string()
            } else if !custom.is_empty() {
                custom.to_string()
            } else if chosen.is_empty() {
                tr(lang, "No selection", "未选择", "未選擇").to_string()
            } else {
                chosen.join(", ")
            };
            sections.push(InteractionSection {
                question: String::new(),
                options,
                answer,
            });
        }
        "ask" => {
            for (qi, q) in m.questions.iter().enumerate() {
                let question = if q.question.trim().is_empty() {
                    format!("#{}", qi + 1)
                } else if q.header.trim().is_empty() {
                    q.question.trim().to_string()
                } else {
                    format!("{} · {}", q.header.trim(), q.question.trim())
                };
                let options = q
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, opt)| InteractionOption {
                        label: opt.label.clone(),
                        selected: q.selected.contains(&i),
                    })
                    .collect();
                let mut answers: Vec<String> = q
                    .selected
                    .iter()
                    .filter_map(|i| q.options.get(*i).map(|o| o.label.clone()))
                    .collect();
                if !q.custom.trim().is_empty() {
                    answers.push(q.custom.trim().to_string());
                }
                let answer = if cancelled {
                    tr(lang, "Cancelled", "已取消", "已取消").to_string()
                } else if answers.is_empty() {
                    tr(lang, "Skipped", "已跳过", "已略過").to_string()
                } else {
                    answers.join(", ")
                };
                sections.push(InteractionSection { question, options, answer });
            }
        }
        "confirm" => {
            let answer = if cancelled {
                tr(lang, "Cancelled", "已取消", "已取消").to_string()
            } else if payload.get("confirmed").and_then(Value::as_bool).unwrap_or(false) {
                tr(lang, "Confirmed", "已确认", "已確認").to_string()
            } else {
                tr(lang, "Declined", "已拒绝", "已拒絕").to_string()
            };
            sections.push(InteractionSection {
                question: String::new(),
                options: Vec::new(),
                answer,
            });
        }
        "input" | "editor" => {
            let value = payload.get("value").and_then(Value::as_str).unwrap_or("").trim();
            sections.push(InteractionSection {
                question: String::new(),
                options: Vec::new(),
                answer: if cancelled {
                    tr(lang, "Cancelled", "已取消", "已取消").to_string()
                } else {
                    value.to_string()
                },
            });
        }
        "form" => {
            let data = payload.get("data").cloned().unwrap_or(Value::Null);
            sections.push(InteractionSection {
                question: String::new(),
                options: Vec::new(),
                answer: if cancelled {
                    tr(lang, "Cancelled", "已取消", "已取消").to_string()
                } else {
                    serde_json::to_string_pretty(&data).unwrap_or_else(|_| "{}".into())
                },
            });
        }
        _ => return None,
    }
    Some(InteractionRecord {
        title,
        status,
        body,
        sections,
        cancelled,
        stopped: false,
    })
}

/// Build a compact transcript entry for a completed omp UI interaction (approval, choice or
/// question) so the conversation keeps a readable audit trail of what the user answered.
fn build_ui_record(m: &UiModal, payload: &Value, lang: Lang) -> Option<(String, String)> {
    let cancelled = payload.get("cancelled").and_then(Value::as_bool).unwrap_or(false);
    let stopped = payload.get("stopped").and_then(Value::as_bool).unwrap_or(false);
    let kind = if m.approval { "approval" } else { "interaction" };
    let title = if m.title.trim().is_empty() {
        match m.method.as_str() {
            "confirm" => tr(lang, "Confirm", "确认", "確認"),
            "select" if m.approval => tr(lang, "Permission request", "权限请求", "權限請求"),
            "select" => tr(lang, "Choose an option", "请选择", "請選擇"),
            "input" => tr(lang, "Input", "输入", "輸入"),
            "editor" => tr(lang, "Editor", "编辑器", "編輯器"),
            "ask" => tr(lang, "Questions", "问题", "問題"),
            "form" => tr(lang, "Form", "表单", "表單"),
            _ => tr(lang, "Interaction", "交互", "互動"),
        }
    } else {
        m.title.trim()
    };
    if stopped {
        return Some((
            format!(
                "{} · {title}\n{}: {}",
                tr(lang, "Session stopped", "已停止会话", "已停止工作階段"),
                tr(lang, "Result", "结果", "結果"),
                tr(lang, "Stopped session", "已停止会话", "已停止工作階段")
            ),
            kind.to_string(),
        ));
    }
    let mut out = String::new();
    match m.method.as_str() {
        "select" if m.approval => {
            out.push_str(&format!(
                "{} · {title}\n",
                if cancelled {
                    tr(lang, "Permission cancelled", "已取消权限请求", "已取消權限請求")
                } else {
                    tr(lang, "Permission approved", "已批准权限请求", "已核准權限請求")
                }
            ));
            let (reason, command, other) = split_approval_message(&m.message);
            if let Some(reason) = reason {
                out.push_str(&format!("{}: {reason}\n", tr(lang, "Reason", "原因", "原因")));
            }
            if let Some(command) = command {
                out.push_str(&format!("{}:\n{command}\n", tr(lang, "Command", "命令", "命令")));
            } else if !other.trim().is_empty() {
                out.push_str(&format!("{}\n", other.trim()));
            } else if !m.message.trim().is_empty() {
                out.push_str(&format!("{}\n", m.message.trim()));
            }
            if !m.options.is_empty() {
                let marks: Vec<String> = m
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, opt)| {
                        format!(
                            "{}{opt}",
                            if m.selected.contains(&i) { "● " } else { "○ " }
                        )
                    })
                    .collect();
                out.push_str(&format!("{}: {}\n", tr(lang, "Options", "选项", "選項"), marks.join("   ")));
            }
            let result = if cancelled {
                tr(lang, "Cancelled", "已取消", "已取消").to_string()
            } else {
                let chosen: Vec<String> = m
                    .selected
                    .iter()
                    .filter_map(|i| m.options.get(*i).cloned())
                    .collect();
                if chosen.is_empty() {
                    tr(lang, "Approved", "已批准", "已核准").to_string()
                } else {
                    chosen.join(", ")
                }
            };
            out.push_str(&format!("{}: {result}", tr(lang, "Result", "结果", "結果")));
        }
        "select" => {
            out.push_str(&format!(
                "{} · {title}\n",
                if cancelled {
                    tr(lang, "Choice cancelled", "已取消选择", "已取消選擇")
                } else {
                    tr(lang, "Choice submitted", "已提交选择", "已提交選擇")
                }
            ));
            if !m.message.trim().is_empty() {
                out.push_str(&format!("{}\n", m.message.trim()));
            }
            if !m.options.is_empty() {
                let marks: Vec<String> = m
                    .options
                    .iter()
                    .enumerate()
                    .map(|(i, opt)| {
                        format!(
                            "{}{opt}",
                            if m.selected.contains(&i) { "● " } else { "○ " }
                        )
                    })
                    .collect();
                out.push_str(&format!("{}: {}\n", tr(lang, "Options", "选项", "選項"), marks.join("   ")));
            }
            let chosen: Vec<String> = m
                .selected
                .iter()
                .filter_map(|i| m.options.get(*i).cloned())
                .collect();
            let custom = m.custom.trim();
            let result = if cancelled {
                tr(lang, "Cancelled", "已取消", "已取消").to_string()
            } else if !custom.is_empty() {
                custom.to_string()
            } else if chosen.is_empty() {
                tr(lang, "No selection", "未选择", "未選擇").to_string()
            } else {
                chosen.join(", ")
            };
            out.push_str(&format!("{}: {result}", tr(lang, "Result", "结果", "結果")));
        }
        "ask" => {
            out.push_str(&format!(
                "{} · {title}\n",
                if cancelled {
                    tr(lang, "Answers cancelled", "已取消回答", "已取消回答")
                } else {
                    tr(lang, "Answers submitted", "已提交回答", "已提交回答")
                }
            ));
            for (qi, q) in m.questions.iter().enumerate() {
                let question = if q.question.trim().is_empty() {
                    format!("#{}", qi + 1)
                } else {
                    q.question.trim().to_string()
                };
                out.push_str(&format!("{}: {question}\n", tr(lang, "Question", "问题", "問題")));
                if !q.options.is_empty() {
                    let marks: Vec<String> = q
                        .options
                        .iter()
                        .enumerate()
                        .map(|(i, opt)| {
                            format!(
                                "{}{}",
                                if q.selected.contains(&i) { "● " } else { "○ " },
                                opt.label
                            )
                        })
                        .collect();
                    out.push_str(&format!("  {}: {}\n", tr(lang, "Options", "选项", "選項"), marks.join("   ")));
                }
                let mut answers: Vec<String> = q
                    .selected
                    .iter()
                    .filter_map(|i| q.options.get(*i).map(|o| o.label.clone()))
                    .collect();
                if !q.custom.trim().is_empty() {
                    answers.push(q.custom.trim().to_string());
                }
                out.push_str(&format!(
                    "  {}: {}\n",
                    tr(lang, "Answer", "回答", "回答"),
                    if answers.is_empty() {
                        tr(lang, "Skipped", "已跳过", "已略過").to_string()
                    } else {
                        answers.join(", ")
                    }
                ));
            }
            while out.ends_with('\n') {
                out.pop();
            }
        }
        "confirm" => {
            let result = if cancelled {
                tr(lang, "Cancelled", "已取消", "已取消").to_string()
            } else if payload.get("confirmed").and_then(Value::as_bool).unwrap_or(false) {
                tr(lang, "Confirmed", "已确认", "已確認").to_string()
            } else {
                tr(lang, "Declined", "已拒绝", "已拒絕").to_string()
            };
            out.push_str(&format!(
                "{} · {title}\n{}\n{}: {result}",
                tr(lang, "Confirmation", "确认", "確認"),
                m.message.trim(),
                tr(lang, "Result", "结果", "結果")
            ));
        }
        "input" | "editor" => {
            let value = payload.get("value").and_then(Value::as_str).unwrap_or("").trim();
            out.push_str(&format!(
                "{} · {title}\n{}\n{}: {}\n{}: {value}",
                tr(lang, "Input submitted", "已提交输入", "已提交輸入"),
                m.message.trim(),
                tr(lang, "Prompt", "提示", "提示"),
                m.placeholder.trim(),
                tr(lang, "Value", "内容", "內容")
            ));
        }
        "form" => {
            let data = payload.get("data").cloned().unwrap_or(Value::Null);
            out.push_str(&format!(
                "{} · {title}\n{}\n{}",
                tr(lang, "Form submitted", "已提交表单", "已提交表單"),
                m.message.trim(),
                serde_json::to_string_pretty(&data).unwrap_or_else(|_| "{}".into())
            ));
        }
        _ => return None,
    }
    Some((out.trim().to_string(), kind.to_string()))
}

fn parse_ui_modal(req: Value) -> UiModal {
    let id = req.get("id").and_then(Value::as_str).unwrap_or("").to_string();
    let method = req.get("method").and_then(Value::as_str).unwrap_or("").to_string();
    let raw_title = str_field(&req, &["title"]);
    let (title, title_detail) = match raw_title.split_once('\n') {
        Some((first, rest)) => (first.trim().to_string(), rest.trim().to_string()),
        None => (raw_title, String::new()),
    };
    let mut message = str_field(&req, &["message", "body", "text"]);
    if message.is_empty() && method == "confirm" {
        message = str_field(&req, &["message", "text"]);
    }
    if !title_detail.is_empty() {
        message = if message.trim().is_empty() {
            title_detail
        } else {
            format!("{title_detail}\n\n{}", message.trim())
        };
    }
    let secret = req.get("secret").and_then(Value::as_bool).unwrap_or(false);
    let placeholder = str_field(&req, &["placeholder"]);
    let value = str_field(&req, &["prefill", "text", "value"]);
    let mut options = Vec::new();
    let mut option_descs = Vec::new();
    let mut selected = Vec::new();
    let mut multi = false;
    let mut markable = 0usize;
    let approval = req.get("approval").and_then(Value::as_bool).unwrap_or(false);
    let plan_file = req.get("planFilePath").and_then(Value::as_str).filter(|s| !s.is_empty()).map(str::to_string);
    let mut questions = Vec::new();
    let mut fields = Vec::new();

    match method.as_str() {
        "select" => {
            if let Some(arr) = req.get("options").and_then(Value::as_array) {
                for o in arr {
                    options.push(o.as_str().unwrap_or("").to_string());
                }
            }
            if let Some(arr) = req.get("optionDetails").and_then(Value::as_array) {
                for o in arr {
                    option_descs.push(o.get("description").and_then(Value::as_str).unwrap_or("").to_string());
                }
            }
            multi = req.get("selectionMarker").and_then(Value::as_str) == Some("checkbox");
            let total = options.len();
            markable = req
                .get("markableCount")
                .and_then(Value::as_u64)
                .map(|v| v as usize)
                .unwrap_or(total)
                .min(total);
            if let Some(arr) = req.get("checkedIndices").and_then(Value::as_array) {
                for v in arr {
                    if let Some(i) = v.as_u64() {
                        let i = i as usize;
                        if i < options.len() && !selected.contains(&i) {
                            selected.push(i);
                        }
                    }
                }
            } else if let Some(i) = req.get("initialIndex").and_then(Value::as_u64) {
                let i = i as usize;
                if i < options.len() {
                    selected.push(i);
                }
            }
        }
        "ask" => {
            if let Some(arr) = req.get("questions").and_then(Value::as_array) {
                for q in arr {
                    let qid = q.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                    let header = q.get("header").and_then(Value::as_str).unwrap_or("").to_string();
                    let question = q.get("question").and_then(Value::as_str).unwrap_or("").to_string();
                    let qmulti = q.get("multi").and_then(Value::as_bool).unwrap_or(false);
                    let mut opts = Vec::new();
                    if let Some(oa) = q.get("options").and_then(Value::as_array) {
                        for o in oa {
                            opts.push(AskOption {
                                label: o.get("label").and_then(Value::as_str).unwrap_or("").to_string(),
                                description: o.get("description").and_then(Value::as_str).unwrap_or("").to_string(),
                                preview: o.get("preview").and_then(Value::as_str).unwrap_or("").to_string(),
                            });
                        }
                    }
                    questions.push(AskDraft {
                        id: qid,
                        header,
                        question,
                        multi: qmulti,
                        options: opts,
                        selected: Vec::new(),
                        custom: String::new(),
                    });
                }
            }
        }
        "form" => {
            let html = req.get("html").and_then(Value::as_str).unwrap_or("");
            fields = parse_form_fields(html);
        }
        _ => {}
    }
    UiModal {
        req,
        id,
        method,
        title,
        message,
        secret,
        placeholder,
        value,
        options,
        option_descs,
        multi,
        markable,
        selected,
        custom: String::new(),
        approval,
        plan_file,
        questions,
        fields,
        error: None,
    }
}

fn attr_map(tag: &str) -> std::collections::HashMap<String, String> {
    let mut out = std::collections::HashMap::new();
    let bytes = tag.as_bytes();
    let mut i = 0usize;
    // Skip tag name.
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    while i < bytes.len() {
        while i < bytes.len() && (bytes[i].is_ascii_whitespace() || bytes[i] == b'/') {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        let start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' {
            i += 1;
        }
        let key = tag[start..i].to_ascii_lowercase();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut val = String::new();
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let vstart = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                val = tag[vstart..i].to_string();
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let vstart = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() {
                    i += 1;
                }
                val = tag[vstart..i].to_string();
            }
        }
        if !key.is_empty() {
            out.insert(key.clone(), html_unescape(&val));
        }
        // Boolean attr without '=' is still recorded as an empty string.
        if val.is_empty() && !key.is_empty() && !out.contains_key(&key) {
            out.insert(key, String::new());
        }
    }
    out
}

fn html_unescape(s: &str) -> String {
    s.replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#39;", "'")
        .replace("&apos;", "'")
        .replace("&nbsp;", " ")
}

fn extract_first_tag_text(html: &str, tag: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let open_pat = format!("<{tag}");
    let close_pat = format!("</{tag}");
    let Some(open) = lower.find(&open_pat) else { return String::new() };
    let Some(gt) = lower[open..].find('>') else { return String::new() };
    let start = open + gt + 1;
    let Some(close) = lower[start..].find(&close_pat) else { return String::new() };
    strip_tags(&html[start..start + close])
}

/// Labels wrap their controls; the control's own value text is not part of the label.
fn label_text_without_controls(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::new();
    let mut i = 0usize;
    while i < html.len() {
        let rest = &lower[i..];
        let ta = rest.find("<textarea");
        let sel = rest.find("<select");
        let next = match (ta, sel) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (Some(a), None) => Some(a),
            (None, Some(b)) => Some(b),
            (None, None) => None,
        };
        let Some(rel) = next else {
            out.push_str(&html[i..]);
            break;
        };
        let abs = i + rel;
        out.push_str(&html[i..abs]);
        let is_textarea = lower[abs..].starts_with("<textarea");
        let tag = if is_textarea { "textarea" } else { "select" };
        let Some(gt) = lower[abs..].find('>') else { break };
        let content_start = abs + gt + 1;
        let close_pat = format!("</{tag}>");
        if let Some(close) = lower[content_start..].find(&close_pat) {
            i = content_start + close + close_pat.len();
        } else {
            i = html.len();
        }
    }
    strip_tags(&out)
}

fn strip_tags(s: &str) -> String {
    let mut out = String::new();
    let mut in_tag = false;
    for ch in s.chars() {
        match ch {
            '<' => in_tag = true,
            '>' => in_tag = false,
            _ if !in_tag => out.push(ch),
            _ => {}
        }
    }
    html_unescape(out.split_whitespace().collect::<Vec<_>>().join(" ").trim())
}

fn field_from_input(attrs: &HashMap<String, String>, label_hint: &str) -> Option<FormField> {
    let ty = attrs.get("type").map(|s| s.to_ascii_lowercase()).unwrap_or_else(|| "text".into());
    if matches!(ty.as_str(), "submit" | "button" | "reset" | "image" | "file") {
        return None;
    }
    let name = attrs.get("name").cloned().unwrap_or_default();
    if name.is_empty() {
        return None;
    }
    let kind = match ty.as_str() {
        "hidden" => FormKind::Hidden,
        "number" => FormKind::Number,
        "password" => FormKind::Secret,
        "checkbox" => FormKind::Checkbox,
        "radio" => FormKind::Radio,
        "range" => FormKind::Range,
        "color" => FormKind::Color,
        _ => FormKind::Text,
    };
    let placeholder = attrs.get("placeholder").cloned().unwrap_or_default();
    let aria = attrs.get("aria-label").cloned().unwrap_or_default();
    let label = if !label_hint.trim().is_empty() {
        label_hint.trim().to_string()
    } else if !aria.trim().is_empty() {
        aria.trim().to_string()
    } else if !placeholder.trim().is_empty() {
        placeholder.trim().to_string()
    } else {
        name.clone()
    };
    let mut value = attrs.get("value").cloned().unwrap_or_default();
    if kind == FormKind::Range && value.is_empty() {
        let min = attrs.get("min").and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(0.0);
        let max = attrs.get("max").and_then(|s| s.trim().parse::<f64>().ok()).unwrap_or(100.0);
        value = format!("{}", (min + max) / 2.0);
    }
    if kind == FormKind::Color && value.is_empty() {
        value = "#000000".into();
    }
    let mut field = FormField::new(name, label, kind, value);
    field.checked = attrs.contains_key("checked");
    field.placeholder = placeholder;
    field.min = attrs.get("min").cloned().unwrap_or_default();
    field.max = attrs.get("max").cloned().unwrap_or_default();
    field.step = attrs.get("step").cloned().unwrap_or_default();
    field.required = attrs.contains_key("required");
    field.disabled = attrs.contains_key("disabled");
    field.readonly = attrs.contains_key("readonly");
    Some(field)
}

fn parse_hex_color(value: &str) -> Option<[u8; 3]> {
    let s = value.trim().trim_start_matches('#');
    if !s.is_ascii() {
        return None;
    }
    if s.len() == 3 {
        let r = u8::from_str_radix(&s[0..1], 16).ok()?;
        let g = u8::from_str_radix(&s[1..2], 16).ok()?;
        let b = u8::from_str_radix(&s[2..3], 16).ok()?;
        return Some([r * 17, g * 17, b * 17]);
    }
    if s.len() >= 6 {
        let r = u8::from_str_radix(&s[0..2], 16).ok()?;
        let g = u8::from_str_radix(&s[2..4], 16).ok()?;
        let b = u8::from_str_radix(&s[4..6], 16).ok()?;
        return Some([r, g, b]);
    }
    None
}

/// Labels declared with `<label for="id">…</label>` for controls rendered outside the label.
fn label_for_map(html: &str) -> HashMap<String, String> {
    let lower = html.to_ascii_lowercase();
    let mut out = HashMap::new();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("<label") {
        let start = cursor + rel;
        let Some(gt) = lower[start..].find('>') else { break };
        let tag_end = start + gt;
        let attrs = attr_map(&html[start + 1..tag_end]);
        let Some(target) = attrs.get("for").map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) else {
            cursor = tag_end + 1;
            continue;
        };
        let content_start = tag_end + 1;
        let Some(close_rel) = lower[content_start..].find("</label>") else { break };
        let text = strip_tags(&html[content_start..content_start + close_rel]);
        if !text.is_empty() {
            out.entry(target).or_insert(text);
        }
        cursor = content_start + close_rel + "</label>".len();
    }
    out
}

fn apply_form_attrs(field: &mut FormField, attrs: &HashMap<String, String>) {
    field.placeholder = attrs.get("placeholder").cloned().unwrap_or_default();
    field.min = attrs.get("min").cloned().unwrap_or_default();
    field.max = attrs.get("max").cloned().unwrap_or_default();
    field.step = attrs.get("step").cloned().unwrap_or_default();
    field.required = attrs.contains_key("required");
    field.disabled = attrs.contains_key("disabled");
    field.readonly = attrs.contains_key("readonly");
}

/// Forgiving HTML form extractor for extension forms. Handles labels wrapping controls,
/// external `<label for>`, legend, inputs (including range/color/hidden), textareas, selects
/// and options. No scripts or Web Components are executed.
fn parse_form_fields(html: &str) -> Vec<FormField> {
    let mut fields: Vec<FormField> = Vec::new();
    let clean = html.replace("\r\n", "\n");
    let lower = clean.to_ascii_lowercase();
    let bytes = clean.as_bytes();
    let mut consumed: Vec<(usize, usize)> = Vec::new();
    let mut search_from = 0usize;
    let legend = extract_first_tag_text(&clean, "legend");
    let labels_for = label_for_map(&clean);

    // Pass 1: <label>...</label> blocks (the common extension form markup).
    while let Some(rel) = lower[search_from..].find("<label") {
        let start = search_from + rel;
        let Some(gt_rel) = lower[start..].find('>') else { break };
        let content_start = start + gt_rel + 1;
        let Some(close_rel) = lower[content_start..].find("</label>") else {
            search_from = content_start;
            continue;
        };
        let content_end = content_start + close_rel;
        let close_end = content_end + "</label>".len();
        let inner = &clean[content_start..content_end];
        let inner_lower = &lower[content_start..content_end];
        let mut inner_cursor = 0usize;
        let text_before_all = label_text_without_controls(inner);
        let mut found_control = false;
        while let Some(ctrl_rel) = inner_lower[inner_cursor..].find('<') {
            let cstart = inner_cursor + ctrl_rel;
            let Some(cgt) = inner_lower[cstart..].find('>') else { break };
            let cend = cstart + cgt;
            let tag_text = &inner[cstart + 1..cend];
            let tag_lower = tag_text.to_ascii_lowercase();
            inner_cursor = cend + 1;
            if tag_lower.starts_with("input") || tag_lower.starts_with("textarea") || tag_lower.starts_with("select") {
                found_control = true;
                let attrs = attr_map(tag_text);
                if tag_lower.starts_with("input") {
                    if let Some(mut f) = field_from_input(&attrs, &text_before_all) {
                        if f.kind == FormKind::Radio && f.group_title.is_empty() && !legend.is_empty() {
                            f.group_title = legend.clone();
                        }
                        fields.push(f);
                    }
                } else if tag_lower.starts_with("textarea") {
                    let name = attrs.get("name").cloned().unwrap_or_default();
                    if !name.is_empty() {
                        let after = &inner[cend + 1..];
                        let al = after.to_ascii_lowercase();
                        let close = al.find("</textarea>").unwrap_or(after.len());
                        let label = if text_before_all.is_empty() { "Text" } else { text_before_all.as_str() };
                        let mut f = FormField::new(name, label, FormKind::TextArea, html_unescape(&after[..close]));
                        apply_form_attrs(&mut f, &attrs);
                        fields.push(f);
                    }
                } else if tag_lower.starts_with("select") {
                    let name = attrs.get("name").cloned().unwrap_or_default();
                    if !name.is_empty() {
                        let after = &inner[cend + 1..];
                        let al = after.to_ascii_lowercase();
                        let close = al.find("</select>").unwrap_or(after.len());
                        let options = parse_options(&after[..close]);
                        let value = attrs
                            .get("value")
                            .cloned()
                            .or_else(|| options.iter().find(|(_, _, sel)| *sel).map(|(v, _, _)| v.clone()))
                            .or_else(|| options.first().map(|(v, _, _)| v.clone()))
                            .unwrap_or_default();
                        let label = if text_before_all.is_empty() { "Select" } else { text_before_all.as_str() };
                        let mut f = FormField::new(name, label, FormKind::Select, value);
                        f.options = options.into_iter().map(|(v, l, _)| (v, l)).collect();
                        apply_form_attrs(&mut f, &attrs);
                        fields.push(f);
                    }
                }
            }
        }
        if found_control {
            consumed.push((start, close_end));
            search_from = close_end;
        } else {
            search_from = content_start;
        }
    }

    // Pass 2: standalone controls outside consumed label spans.
    let mut cursor = 0usize;
    while cursor < bytes.len() {
        let Some(lt_rel) = clean[cursor..].find('<') else { break };
        let start = cursor + lt_rel;
        let Some(gt_rel) = clean[start..].find('>') else { break };
        let end = start + gt_rel;
        let tag_text = &clean[start + 1..end];
        let tag_lower = tag_text.to_ascii_lowercase();
        cursor = end + 1;
        if consumed.iter().any(|(a, b)| start >= *a && start < *b) {
            continue;
        }
        if tag_lower.starts_with('/') || tag_lower.starts_with('!') {
            continue;
        }
        let name_end = tag_lower
            .find(|c: char| c.is_ascii_whitespace() || c == '/')
            .unwrap_or(tag_lower.len());
        let tag_name = &tag_lower[..name_end];
        match tag_name {
            "input" => {
                let attrs = attr_map(tag_text);
                let hint = attrs
                    .get("id")
                    .and_then(|id| labels_for.get(id.trim()))
                    .cloned()
                    .or_else(|| attrs.get("aria-label").cloned())
                    .or_else(|| attrs.get("placeholder").cloned())
                    .unwrap_or_default();
                if let Some(f) = field_from_input(&attrs, &hint) {
                    // Avoid duplicates if an input was already captured inside a label.
                    if !fields.iter().any(|x| x.name == f.name && x.value == f.value && x.label == f.label) {
                        fields.push(f);
                    }
                }
            }
            "textarea" => {
                let attrs = attr_map(tag_text);
                let name = attrs.get("name").cloned().unwrap_or_default();
                if !name.is_empty() {
                    let after = &clean[cursor..];
                    let al = after.to_ascii_lowercase();
                    let close = al.find("</textarea>").unwrap_or(after.len());
                    let label = attrs
                        .get("id")
                        .and_then(|id| labels_for.get(id.trim()))
                        .cloned()
                        .or_else(|| attrs.get("aria-label").cloned())
                        .or_else(|| attrs.get("placeholder").cloned())
                        .unwrap_or_else(|| "Text".into());
                    let mut f = FormField::new(name, label, FormKind::TextArea, html_unescape(&after[..close]));
                    apply_form_attrs(&mut f, &attrs);
                    fields.push(f);
                    cursor += close;
                }
            }
            "select" => {
                let attrs = attr_map(tag_text);
                let name = attrs.get("name").cloned().unwrap_or_default();
                if !name.is_empty() {
                    let after = &clean[cursor..];
                    let al = after.to_ascii_lowercase();
                    let close = al.find("</select>").unwrap_or(after.len());
                    let options = parse_options(&after[..close]);
                    let value = attrs
                        .get("value")
                        .cloned()
                        .or_else(|| options.iter().find(|(_, _, sel)| *sel).map(|(v, _, _)| v.clone()))
                        .or_else(|| options.first().map(|(v, _, _)| v.clone()))
                        .unwrap_or_default();
                    let label = attrs
                        .get("id")
                        .and_then(|id| labels_for.get(id.trim()))
                        .cloned()
                        .or_else(|| attrs.get("aria-label").cloned())
                        .unwrap_or_else(|| "Select".into());
                    let mut f = FormField::new(name, label, FormKind::Select, value);
                    f.options = options.into_iter().map(|(v, l, _)| (v, l)).collect();
                    apply_form_attrs(&mut f, &attrs);
                    fields.push(f);
                    cursor += close;
                }
            }
            _ => {}
        }
    }
    fields
}

fn parse_options(select_inner: &str) -> Vec<(String, String, bool)> {
    let mut out = Vec::new();
    let lower = select_inner.to_ascii_lowercase();
    let mut cursor = 0usize;
    while let Some(rel) = lower[cursor..].find("<option") {
        let start = cursor + rel;
        let Some(gt) = lower[start..].find('>') else { break };
        let tag_end = start + gt;
        let attrs = attr_map(&select_inner[start + 1..tag_end]);
        let after = &select_inner[tag_end + 1..];
        let after_lower = &lower[tag_end + 1..];
        let close = after_lower.find("</option>").unwrap_or(after.len());
        let text = strip_tags(&after[..close]);
        let value = attrs.get("value").cloned().filter(|s| !s.is_empty()).unwrap_or_else(|| text.clone());
        let selected = attrs.contains_key("selected");
        out.push((value, if text.is_empty() { "—".into() } else { text }, selected));
        cursor = tag_end + 1 + close + "</option>".len().min(select_inner.len().saturating_sub(tag_end + 1 + close));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn single_choice_select_approves_on_one_click() {
        let mut selected = vec![0];
        assert!(apply_select_pick(&mut selected, 2, false, 4, 4));
        assert_eq!(selected, vec![2]);
        assert!(!apply_select_pick(&mut selected, 9, false, 4, 4));
    }

    #[test]
    fn multi_choice_select_toggles_and_action_rows_submit() {
        let mut selected = Vec::new();
        assert!(!apply_select_pick(&mut selected, 0, true, 2, 4));
        assert!(!apply_select_pick(&mut selected, 1, true, 2, 4));
        assert_eq!(selected, vec![0, 1]);
        assert!(!apply_select_pick(&mut selected, 0, true, 2, 4));
        assert_eq!(selected, vec![1]);
        assert!(apply_select_pick(&mut selected, 3, true, 2, 4));
        assert_eq!(selected, vec![3]);
    }

    #[test]
    fn parses_extended_form_controls_and_preserves_case() {
        let html = r##"
            <fieldset><legend>Deploy</legend>
            <label for="svc">Service Name</label>
            <input id="svc" name="service" placeholder="my-svc" required>
            <label>Token <input type="password" name="token" value="SecretCase"></label>
            <select name="env">
                <option value="Dev">Development</option>
                <option value="Prod" selected>Production</option>
            </select>
            <input type="hidden" name="csrf" value="AbC">
            <input type="range" name="replicas" min="1" max="9" step="2">
            <input type="color" name="accent" value="#FF00AA">
            <input type="checkbox" name="dry_run" value="yes" checked disabled>
            </fieldset>
        "##;
        let fields = parse_form_fields(html);

        let service = fields.iter().find(|f| f.name == "service").expect("service field");
        assert_eq!(service.label, "Service Name");
        assert_eq!(service.placeholder, "my-svc");
        assert!(service.required);
        assert_eq!(service.kind, FormKind::Text);

        let token = fields.iter().find(|f| f.name == "token").expect("token field");
        assert_eq!(token.label, "Token");
        assert_eq!(token.value, "SecretCase");
        assert_eq!(token.kind, FormKind::Secret);

        let env = fields.iter().find(|f| f.name == "env").expect("select field");
        assert_eq!(env.value, "Prod");
        assert_eq!(env.options, vec![("Dev".into(), "Development".into()), ("Prod".into(), "Production".into())]);

        let csrf = fields.iter().find(|f| f.name == "csrf").expect("hidden field");
        assert_eq!(csrf.kind, FormKind::Hidden);
        assert_eq!(csrf.value, "AbC");

        let replicas = fields.iter().find(|f| f.name == "replicas").expect("range field");
        assert_eq!(replicas.kind, FormKind::Range);
        assert_eq!(replicas.value, "5");
        assert_eq!((replicas.min.as_str(), replicas.max.as_str(), replicas.step.as_str()), ("1", "9", "2"));

        let accent = fields.iter().find(|f| f.name == "accent").expect("color field");
        assert_eq!(accent.kind, FormKind::Color);
        assert_eq!(accent.value, "#FF00AA");

        let dry = fields.iter().find(|f| f.name == "dry_run").expect("checkbox field");
        assert!(dry.checked);
        assert!(dry.disabled);
        assert_eq!(dry.value, "yes");
    }

    #[test]
    fn parses_short_hex_colors() {
        assert_eq!(parse_hex_color("#abc"), Some([170, 187, 204]));
        assert_eq!(parse_hex_color("FF00AA"), Some([255, 0, 170]));
        assert_eq!(parse_hex_color("nope"), None);
    }

    #[test]
    fn splits_approval_reason_and_command() {
        let raw = "Reason: Prompt required by bash pattern: *;*\nCommand: echo 'hi;there'; curl -sS https://example.com";
        let (reason, command, other) = split_approval_message(raw);
        assert_eq!(reason.as_deref(), Some("Prompt required by bash pattern: *;*"));
        assert_eq!(command.as_deref(), Some("echo 'hi;there'; curl -sS https://example.com"));
        assert!(other.is_empty());
    }

    #[test]
    fn approval_record_lists_options_and_result() {
        let modal = UiModal {
            req: Value::Null,
            id: "ui-1".into(),
            method: "select".into(),
            title: "Allow tool: bash".into(),
            message: "Reason: Prompt required by bash pattern: *;*\nCommand: echo hi".into(),
            secret: false,
            placeholder: String::new(),
            value: String::new(),
            options: vec!["Allow once".into(), "Always allow".into(), "Deny".into()],
            option_descs: Vec::new(),
            multi: false,
            markable: 3,
            selected: vec![0],
            custom: String::new(),
            approval: true,
            plan_file: None,
            questions: Vec::new(),
            fields: Vec::new(),
            error: None,
        };
        let (text, kind) = build_ui_record(&modal, &json!({"value": "Allow once"}), Lang::En).expect("record");
        assert_eq!(kind, "approval");
        assert!(text.contains("Permission approved"));
        assert!(text.contains("Command:"));
        assert!(text.contains("echo hi"));
        assert!(text.contains("Allow once"));
        assert!(text.contains("Deny"));
        assert!(text.contains("Result: Allow once"));

        let approval = build_tool_approval(&modal, &json!({"value": "Allow once"}), Lang::En).expect("tool approval");
        assert_eq!(approval.tool_name, "bash");
        assert_eq!(approval.command.as_deref(), Some("echo hi"));
        assert_eq!(approval.outcome, ApprovalOutcome::Approved);
        assert_eq!(approval.selected, vec!["Allow once"]);

        let stopped = build_tool_approval(&modal, &json!({"cancelled": true, "stopped": true}), Lang::En).expect("stopped approval");
        assert_eq!(stopped.outcome, ApprovalOutcome::Stopped);
        assert_eq!(stopped.result, "Stopped session");
        assert!(build_interaction_record(&modal, &json!({"value": "Allow once"}), Lang::En).is_none());
    }

    #[test]
    fn choice_interaction_record_keeps_options_and_selection() {
        let modal = UiModal {
            req: Value::Null,
            id: "ui-2".into(),
            method: "select".into(),
            title: "Pick a target".into(),
            message: "Which file should be updated?".into(),
            secret: false,
            placeholder: String::new(),
            value: String::new(),
            options: vec!["README.md".into(), "CHANGELOG.md".into()],
            option_descs: Vec::new(),
            multi: false,
            markable: 2,
            selected: vec![1],
            custom: String::new(),
            approval: false,
            plan_file: None,
            questions: Vec::new(),
            fields: Vec::new(),
            error: None,
        };
        let record = build_interaction_record(&modal, &json!({"value": "CHANGELOG.md"}), Lang::En)
            .expect("interaction record");
        assert_eq!(record.title, "Pick a target");
        assert_eq!(record.status, "Choice submitted");
        assert_eq!(record.body, "Which file should be updated?");
        assert_eq!(record.sections.len(), 1);
        let section = &record.sections[0];
        assert_eq!(section.options.len(), 2);
        assert!(!section.options[0].selected);
        assert!(section.options[1].selected);
        assert_eq!(section.answer, "CHANGELOG.md");
    }
}
