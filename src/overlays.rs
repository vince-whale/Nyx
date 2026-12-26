//! Interview-style overlays: popovers (model / thinking / approval / goal / workspace),
//! modals, extension UI requests, and toasts.
use crate::app::{
    AskDraft, AskOption, ConfirmAction, FilePickerModal, FormField, FormKind, Modal, NyxApp, PaletteAction, PaletteModal, PickerMode, PopoverKind, PromptAction, Toast, ToastKind, UiModal,
};
use crate::backend::{self};
use crate::i18n::{approval_desc, approval_label, thinking_label, tr, Lang};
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
use std::path::PathBuf;
use std::time::{Duration, Instant};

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
        self.modal = Some(Modal::Ui(modal));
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
        };

        let mut close = false;
        let mut pick_model: Option<(String, String, String, Option<String>, Option<String>)> = None;
        let mut pick_thinking: Option<String> = None;
        let mut pick_approval: Option<String> = None;
        let mut pick_goal: Option<GoalAction> = None;
        let mut pick_menu: Option<MenuAction> = None;
        let mut pick_ws: Option<String> = None;
        let mut pick_lang: Option<Lang> = None;
        let mut retry_picker = false;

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
                                .inner_margin(Margin { left: 10, right: 10, top: 8, bottom: 4 })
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
                                if pop_option(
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
                                if pop_option(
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
                                if pop_option(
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
                self.open_file_picker(PickerMode::NewWorker, self.home.clone());
            } else if ws == "__browse__" {
                self.open_file_picker(PickerMode::Workspace, self.session_cwd.clone());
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
        let mut run_palette: Option<PaletteAction> = None;
        let mut open_ws: Option<(PickerMode, String)> = None;
        let mut attach_path: Option<PathBuf> = None;
        let mut mention_path: Option<PathBuf> = None;
        let mut open_url: Option<String> = None;

        // Width and title by variant.
        let (modal_w, pad): (f32, f32) = match &modal {
            Modal::Confirm(_) => (500.0, 20.0),
            Modal::Prompt(_) => (510.0, 20.0),
            Modal::Ui(u) if u.method == "ask" || u.method == "form" => (680.0, 20.0),
            Modal::Ui(_) => (540.0, 20.0),
            Modal::Workspace(_) => (640.0, 18.0),
            Modal::Palette(_) => (620.0, 12.0),
            Modal::Link(_) => (540.0, 20.0),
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
                            .inner_margin(if m.multiline {
                                Margin::symmetric(10, 8)
                            } else {
                                Margin { left: 10, right: 10, top: 10, bottom: 6 }
                            })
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
                        render_ui_modal(ui, &pal, lang, m, modal_w, &mut ui_submit_payload, &mut ui_close, &mut keep);
                    }
                    Modal::Workspace(m) => {
                        let title = match m.mode {
                            PickerMode::Workspace => tr(lang, "Choose workspace", "选择工作区", "選擇工作區"),
                            PickerMode::NewWorker => tr(lang, "New worker — choose workspace", "新建工作进程 — 选择工作区", "新增工作程序 — 選擇工作區"),
                            PickerMode::Attach => tr(lang, "Attach an image", "添加图片", "附加圖片"),
                            PickerMode::Mention => tr(lang, "Mention a file", "提及文件", "提及檔案"),
                        };
                        modal_header(ui, &pal, if m.mode == PickerMode::Mention { Icon::File } else { Icon::Folder }, title, "");
                        ui.add_space(8.0);
                        // Path row
                        ui.horizontal(|ui| {
                            if button_icon(ui, Some(Icon::ArrowUp), tr(lang, "Up", "上一级", "上一層"), ButtonKind::Secondary, m.path.parent().is_some()).clicked() {
                                if let Some(parent) = m.path.parent() {
                                    navigate_dir(m, parent.to_path_buf());
                                }
                            }
                            egui::Frame::new()
                                .fill(Color32::from_rgb(10, 9, 16))
                                .stroke(Stroke::new(1.0, pal.line))
                                .corner_radius(CornerRadius::same(9))
                                .inner_margin(Margin { left: 9, right: 9, top: 7, bottom: 3 })
                                .show(ui, |ui| {
                                    ui.set_width(modal_w - 190.0);
                                    ui.add(TextEdit::singleline(&mut m.input).frame(egui::Frame::NONE).desired_width(f32::INFINITY).font(pal.mono(11.2)).text_color(pal.text2));
                                });
                            if button(ui, tr(lang, "Go", "前往", "前往"), ButtonKind::Secondary, true).clicked() {
                                let p = expand_home(&m.input, &self.home);
                                navigate_dir(m, p);
                            }
                        });
                        ui.add_space(6.0);
                        if let Some(err) = &m.error {
                            ui.add(egui::Label::new(RichText::new(err).size(11.5).color(pal.red)));
                            ui.add_space(4.0);
                        }
                        let entries = m.entries.clone();
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(11))
                            .inner_margin(Margin::symmetric(6, 6))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 32.0);
                                ScrollArea::vertical().id_salt("ws-list").max_height(320.0).auto_shrink([false, false]).show(ui, |ui| {
                                    let mut shown = 0usize;
                                    // Directories first.
                                    for e in entries.iter().filter(|e| e.is_dir) {
                                        if file_row(ui, &pal, lang, e, true, modal_w - 44.0).clicked() {
                                            navigate_dir(m, e.path.clone());
                                        }
                                        shown += 1;
                                        if shown > 400 {
                                            break;
                                        }
                                    }
                                    if m.mode == PickerMode::Attach || m.mode == PickerMode::Mention {
                                        let mut files_shown = 0usize;
                                        for e in entries.iter().filter(|e| !e.is_dir) {
                                            if m.mode == PickerMode::Attach {
                                                let ext = e.path.extension().and_then(|x| x.to_str()).unwrap_or("").to_ascii_lowercase();
                                                if !matches!(ext.as_str(), "png" | "jpg" | "jpeg" | "gif" | "webp") {
                                                    continue;
                                                }
                                            }
                                            if file_row(ui, &pal, lang, e, false, modal_w - 44.0).clicked() {
                                                match m.mode {
                                                    PickerMode::Attach => attach_path = Some(e.path.clone()),
                                                    PickerMode::Mention => {
                                                        mention_path = Some(e.path.clone());
                                                        keep = false;
                                                    }
                                                    PickerMode::Workspace | PickerMode::NewWorker => {}
                                                }
                                            }
                                            files_shown += 1;
                                            if files_shown > 400 {
                                                break;
                                            }
                                        }
                                    }
                                });
                            });
                        ui.add_space(12.0);
                        ui.horizontal(|ui| {
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                match m.mode {
                                    PickerMode::Workspace | PickerMode::NewWorker => {
                                        if button_icon(ui, Some(Icon::Folder), tr(lang, "Use this folder", "使用此文件夹", "使用此資料夾"), ButtonKind::Primary, true).clicked() {
                                            open_ws = Some((m.mode, m.path.to_string_lossy().to_string()));
                                            keep = false;
                                        }
                                    }
                                    PickerMode::Attach => {
                                        ui.add(egui::Label::new(RichText::new(tr(lang, "Click an image to attach it", "点击图片即可添加", "點擊圖片即可附加")).size(11.2).color(pal.muted)));
                                    }
                                    PickerMode::Mention => {
                                        ui.add(egui::Label::new(RichText::new(tr(lang, "Click a file to insert @path", "点击文件即可插入 @路径", "點擊檔案即可插入 @路徑")).size(11.2).color(pal.muted)));
                                    }
                                }
                                if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Ghost, true).clicked() {
                                    keep = false;
                                }
                            });
                        });
                    }
                    Modal::Palette(m) => {
                        self.render_palette_modal(ui, ctx, &pal, lang, m, modal_w, &mut run_palette, &mut keep);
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
                }
            });

        // Keep modal open while drawing; Esc is handled at frame start and clicks outside Modal are blocked.
        let _ = modal_resp;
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
        if let Some(payload) = ui_submit_payload {
            if let Some(id) = ui_close.take() {
                self.send_ui_response(&id, payload);
            }
            self.ui_active_id = None;
            self.ui_deadline = None;
        } else if let Some(id) = ui_close {
            self.send_ui_response(&id, json!({"cancelled": true}));
            self.ui_active_id = None;
            self.ui_deadline = None;
        }
        if let Some(action) = run_palette {
            self.run_palette_action(ctx, action);
        }
        if let Some((mode, ws)) = open_ws {
            if mode == PickerMode::NewWorker {
                self.create_worker(ctx, PathBuf::from(ws));
                self.view = crate::app::View::Chat;
            } else {
                self.switch_workspace(ctx, ws);
            }
        }
        if let Some(p) = attach_path {
            if self.attachments.len() >= 4 {
                self.toast(tr(lang, "At most 4 images per message", "每条消息最多 4 张图片", "每則訊息最多 4 張圖片"), ToastKind::Warning);
            } else {
                match backend::read_attachment(&p) {
                    Ok(a) => self.attachments.push(a),
                    Err(e) => self.toast(e, ToastKind::Error),
                }
            }
        }
        if let Some(p) = mention_path {
            let rel = p.strip_prefix(&self.session_cwd).ok().filter(|r| !r.as_os_str().is_empty()).unwrap_or(&p);
            let rel = rel.to_string_lossy().replace('\\', "/");
            let token = format!("@{rel} ");
            let chars: Vec<char> = self.composer.chars().collect();
            let pos = self.composer_cursor.min(chars.len());
            let mut next: String = chars[..pos].iter().collect();
            next.push_str(&token);
            next.extend(chars[pos..].iter());
            self.composer = next;
            let new_pos = pos + token.chars().count();
            self.composer_cursor = new_pos;
            self.focus_composer = true;
            let id = Id::unique("nyx-composer-input");
            if let Some(mut state) = egui::TextEdit::load_state(ctx, id) {
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(new_pos))));
                state.store(ctx, id);
            } else {
                let mut state = egui::text_edit::TextEditState::default();
                state.cursor.set_char_range(Some(egui::text::CCursorRange::one(egui::text::CCursor::new(new_pos))));
                egui::TextEdit::store_state(ctx, id, state);
            }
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
        egui::Frame::new().inner_margin(Margin { left: 4, right: 4, top: 6, bottom: 2 }).show(ui, |ui| {
            ui.set_width(modal_w - 8.0);
            ui.horizontal(|ui| {
                paint_icon(ui.painter(), Rect::from_min_size(ui.cursor().min, Vec2::splat(16.0)), Icon::Search, pal.accent2);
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
                if resp.changed() {
                    m.index = 0;
                }
                if m.query.is_empty() {
                    ui.memory_mut(|mem| mem.request_focus(Id::unique("nyx-palette-input")));
                }
            });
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
        // Keep the toast stack in the corner; nudge repaint while animating in/out.
        let _ = ctx;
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
    let mut x = tile.right() + 16.0 + ng.size().x;
    for label in [role] {
        if !label.is_empty() && x + 70.0 < rect.right() - 88.0 {
            let g = ui.painter().layout_no_wrap(label.to_string(), FontId::new(9.6, egui::FontFamily::Proportional), pal.accent2);
            let w = g.size().x + 12.0;
            let r = Rect::from_min_size(Pos2::new(x, rect.top() + 8.0), Vec2::new(w, 17.0));
            ui.painter().rect_filled(r, CornerRadius::same(5), alpha(pal.accent, 22));
            ui.painter().galley(Pos2::new(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, pal.accent2);
            x += w + 5.0;
        }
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

fn navigate_dir(m: &mut FilePickerModal, path: PathBuf) {
    let path = std::fs::canonicalize(&path).unwrap_or(path);
    if !path.is_dir() {
        m.error = Some(format!("Not a folder: {}", path.display()));
        return;
    }
    match backend::list_dir(&path) {
        Ok(entries) => {
            m.entries = entries;
            m.input = path.to_string_lossy().to_string();
            m.path = path;
            m.error = None;
        }
        Err(e) => m.error = Some(e),
    }
}

fn expand_home(input: &str, home: &std::path::Path) -> PathBuf {
    let raw = input.trim();
    if raw.is_empty() || raw == "~" {
        home.to_path_buf()
    } else if let Some(rest) = raw.strip_prefix("~/").or_else(|| raw.strip_prefix("~\\")) {
        home.join(rest)
    } else {
        PathBuf::from(raw)
    }
}

fn file_row(ui: &mut Ui, pal: &Palette, lang: Lang, e: &backend::FileEntry, dir: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 32.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.surface3, (hover * 180.0) as u8));
    }
    let ir = Rect::from_min_size(Pos2::new(rect.left() + 8.0, rect.center().y - 7.0), Vec2::splat(14.0));
    paint_icon(ui.painter(), ir, if dir { Icon::Folder } else { Icon::File }, if dir { pal.accent2 } else { pal.muted });
    let g = ui.painter().layout_no_wrap(e.name.clone(), FontId::new(12.2, egui::FontFamily::Proportional), if dir { pal.text } else { pal.text2 });
    ui.painter().galley(Pos2::new(rect.left() + 30.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
    if dir {
        paint_icon(ui.painter(), Rect::from_min_size(Pos2::new(rect.right() - 20.0, rect.center().y - 6.0), Vec2::splat(12.0)), Icon::ChevronRight, pal.dim);
    } else {
        let _ = lang;
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

// ----------------------------------------------------------------------
// Extension UI modal rendering
// ----------------------------------------------------------------------

fn render_ui_modal(
    ui: &mut Ui,
    pal: &Palette,
    lang: Lang,
    m: &mut UiModal,
    modal_w: f32,
    submit: &mut Option<Value>,
    close_id: &mut Option<String>,
    keep: &mut bool,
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
            badge(ui, &tr(lang, "Approval", "需要批准", "需要核准"), pal.amber);
            badge_row = true;
        }
        if m.plan_file.is_some() {
            badge(ui, &tr(lang, "Plan approval", "计划审批", "計畫核准"), pal.blue);
            badge_row = true;
        }
        if m.multi {
            badge(ui, &tr(lang, "Multiple choice", "可多选", "可多選"), pal.muted);
            badge_row = true;
        }
    }
    if badge_row {
        ui.add_space(6.0);
    }
    if !m.message.trim().is_empty() && m.method != "form" && m.method != "ask" {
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
                    ui.add(
                        egui::Label::new(
                            RichText::new(m.message.trim())
                                .font(pal.mono(11.8))
                                .color(pal.text2),
                        )
                        .selectable(true),
                    );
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
                .inner_margin(Margin { left: 10, right: 10, top: 9, bottom: 5 })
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
                let is_markable = i < markable;
                let resp = pop_option(ui, pal, if selected { Icon::Check } else { Icon::ChevronRight }, label, desc, selected, modal_w - 44.0);
                if resp.clicked() {
                    if is_markable || markable == 0 {
                        if m.multi {
                            if selected {
                                if let Some(pos) = m.selected.iter().position(|x| *x == i) {
                                    m.selected.remove(pos);
                                }
                            } else {
                                m.selected.push(i);
                            }
                        } else {
                            m.selected = vec![i];
                        }
                        if !m.multi && markable > 0 && i >= markable.saturating_sub(1) && markable < m.options.len() {
                            // action items below markableCount submit immediately
                        }
                    } else {
                        // Action option: choose and submit.
                        m.selected = vec![i];
                        submit_now = true;
                    }
                }
                if !is_markable && selected {
                    submit_now = true;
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
                            badge(ui, &tr(lang, "Multiple choice", "可多选", "可多選"), pal.dim);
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
                            }
                        }
                        if !opt.preview.is_empty() && selected {
                            let pv = crate::pages::truncate(&opt.preview, 160);
                            ui.add(egui::Label::new(RichText::new(pv).font(pal.mono(10.4)).color(pal.muted)));
                            ui.add_space(2.0);
                        }
                    }
                    ui.add_space(4.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgb(10, 9, 16))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(9))
                        .inner_margin(Margin { left: 9, right: 9, top: 7, bottom: 3 })
                        .show(ui, |ui| {
                            ui.set_width(modal_w - 60.0);
                            let custom_id = Id::unique(("nyx-ask-custom", qi));
                            ui.add(
                                TextEdit::singleline(&mut q.custom)
                                    .id(custom_id)
                                    .frame(egui::Frame::NONE)
                                    .desired_width(f32::INFINITY)
                                    .hint_text(RichText::new(tr(lang, "Custom answer…", "自定义回答…", "自訂回答…")).color(pal.dim))
                                    .text_color(pal.text),
                            );
                        });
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
                                .inner_margin(Margin { left: 9, right: 9, top: 7, bottom: 3 })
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
    let confirm_label = match m.method.as_str() {
        "confirm" => tr(lang, "Confirm", "确认", "確認"),
        "select" if m.approval => tr(lang, "Continue", "继续", "繼續"),
        "select" => tr(lang, "Submit", "提交", "送出"),
        "form" => tr(lang, "Submit", "提交", "送出"),
        "ask" => tr(lang, "Submit", "提交", "送出"),
        _ => tr(lang, "Continue", "继续", "繼續"),
    };
    ui.horizontal(|ui| {
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            let confirm_clicked = button(ui, confirm_label, ButtonKind::Primary, true).clicked();
            if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Ghost, true).clicked() {
                *close_id = Some(m.id.clone());
                *keep = false;
                *submit = Some(json!({"cancelled": true}));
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
                        if m.selected.is_empty() {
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
}
