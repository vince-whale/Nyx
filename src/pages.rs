//! Sessions, Models and Usage pages.
use crate::app::{Modal, NyxApp, RpcKind, ToastKind};
use crate::backend::{
    self, format_compact, format_cost, format_int, format_size, Catalog, ModelInfo, SessionInfo,
};
use crate::config::pretty_path;
use crate::i18n::{tr, Lang};
use crate::protocol::pretty_json;
use crate::syntax::SyntaxLang;
use crate::theme::{alpha, Palette};
use crate::widgets::{
    self, badge, button, button_icon, chip, empty_state, icon_button, paint_icon, stat_card, ButtonKind, Icon,
};
use crate::smooth_text::SmoothTextEdit as TextEdit;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Margin, RichText, ScrollArea, Sense, Stroke,
    StrokeKind, Ui, Vec2,
};
use serde_json::Value;
use std::path::Path;

#[derive(Default)]
pub struct SessionsState {
    pub items: Vec<SessionInfo>,
    pub loading: bool,
    pub loaded: bool,
    pub error: Option<String>,
    pub query: String,
}

#[derive(Default)]
pub struct ModelsState {
    pub catalog: Option<Catalog>,
    pub loading: bool,
    pub refreshing: bool,
    pub error: Option<String>,
    pub query: String,
    pub provider_filter: Option<String>,
    pub login_providers: Vec<Value>,
    pub accounts: Vec<Value>,
    pub login_loading: bool,
    pub login_loaded: bool,
    pub login_error: Option<String>,
    pub login_pending: Option<String>,
    pub login_query: String,
}

#[derive(Default)]
pub struct UsageState {
    pub usage: Option<Value>,
    pub stats: Option<Value>,
    pub errors: Vec<String>,
    pub fetched_at: u64,
    pub loading: bool,
    pub loaded: bool,
    /// Plain-text listing from `omp usage reset` (saved Codex/Claude rate-limit resets).
    pub reset_text: Option<String>,
    pub reset_loading: bool,
    pub reset_error: Option<String>,
    pub reset_no_accounts: bool,
}

pub fn page_column(ui: &mut Ui, max_w: f32, add: impl FnOnce(&mut Ui)) {
    let avail = (ui.available_width() - 48.0).max(320.0);
    ui.vertical_centered(|ui| {
        ui.allocate_ui_with_layout(Vec2::new(avail.min(max_w), 0.0), egui::Layout::top_down(Align::Min), |ui| {
            ui.set_width(avail.min(max_w));
            add(ui);
        });
    });
}

impl NyxApp {
    // ------------------------------------------------------------------
    // Sessions
    // ------------------------------------------------------------------
    pub(crate) fn render_sessions_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        let mut action: Option<SessionAction> = None;
        let items = self.sessions.items.clone();
        let loading = self.sessions.loading;
        let error = self.sessions.error.clone();
        let active_file = self.active_file();
        let query = self.sessions.query.clone();
        let mut new_query = query.clone();
        let mut refresh = false;
        let mut new_session = false;

        ScrollArea::vertical().id_salt("sessions-page").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(26.0);
            page_column(ui, 1140.0, |ui| {
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((header_w - 250.0).max(240.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Sessions", "会话", "工作階段")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(ui, tr(lang, "Saved conversations from ~/.omp — reopen any of them with full tool history.", "来自 ~/.omp 的已保存对话——可连同完整工具历史一起恢复。", "來自 ~/.omp 的已儲存對話——可連同完整工具歷史一起恢復。"), 13.2, pal.muted, 820.0);
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(ui, Some(Icon::Refresh), tr(lang, "Refresh", "刷新", "重新整理"), ButtonKind::Secondary, !loading).clicked() {
                            refresh = true;
                        }
                        if button_icon(ui, Some(Icon::Plus), tr(lang, "New session", "新建会话", "新增工作階段"), ButtonKind::Primary, true).clicked() {
                            new_session = true;
                        }
                    });
                });
                ui.add_space(16.0);
                // Search row: the field owns the full row width, with only the count pill beside it.
                let head_avail = ui.available_width();
                let shown = items
                    .iter()
                    .filter(|s| session_matches(s, &new_query))
                    .count();
                let badge_w = if shown >= 1000 || items.len() >= 1000 { 78.0 } else { 62.0 };
                let search_w = (head_avail - badge_w - 12.0).max(200.0);
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 26.0;
                        egui::Frame::new()
                            .fill(Color32::from_rgb(11, 10, 18))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(11, 5))
                            .show(ui, |ui| {
                                ui.set_width(search_w - 22.0);
                                ui.horizontal(|ui| {
                                    widgets::icon(ui, Icon::Search, 15.0, pal.muted);
                                    ui.add_space(1.0);
                                    ui.add(TextEdit::singleline(&mut new_query).frame(egui::Frame::NONE).desired_width(search_w - 60.0).font(pal.body(13.4)).hint_text(RichText::new(tr(lang, "Search sessions…", "搜索会话…", "搜尋工作階段…")).size(13.2).color(pal.dim)).text_color(pal.text));
                                });
                            });
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(25, 23, 37, 190))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(9, 5))
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(format!("{shown} / {}", items.len())).font(pal.mono(11.2)).color(pal.text2)));
                            });
                    });
                });
                ui.add_space(12.0);

                if let Some(err) = &error {
                    egui::Frame::new()
                        .fill(alpha(pal.red, 14))
                        .stroke(Stroke::new(1.0, alpha(pal.red, 70)))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                paint_icon(ui.painter(), egui::Rect::from_min_size(ui.cursor().min, Vec2::splat(16.0)), Icon::Alert, pal.red);
                                ui.add_space(20.0);
                                ui.add(egui::Label::new(RichText::new(err).size(12.5).color(pal.red)));
                            });
                        });
                    ui.add_space(10.0);
                }
                if loading && items.is_empty() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(50.0);
                        widgets::spinner(ui, 28.0);
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Scanning saved sessions…", "正在扫描已保存的会话…", "正在掃描已儲存的工作階段…")).size(12.5).color(pal.muted)));
                        ui.add_space(50.0);
                    });
                    return;
                }
                let filtered: Vec<&SessionInfo> = items.iter().filter(|s| session_matches(s, &new_query)).collect();
                if filtered.is_empty() {
                    egui::Frame::new()
                        .fill(alpha(pal.surface, 190))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(16))
                        .inner_margin(Margin::same(20))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            empty_state(
                                ui,
                                Icon::Sessions,
                                if items.is_empty() {
                                    tr(lang, "No saved sessions yet", "还没有保存的会话", "還沒有儲存的工作階段")
                                } else {
                                    tr(lang, "No sessions match", "没有匹配的会话", "沒有符合的工作階段")
                                },
                                tr(lang, "Start a conversation and it will appear here.", "开始一次对话后，会话会出现在这里。", "開始一次對話後，工作階段會出現在這裡。"),
                            );
                        });
                    return;
                }
                for s in filtered {
                    let active = active_file.as_deref() == Some(s.path.as_str());
                    let resp = session_card(ui, &pal, lang, s, active, loading);
                    if let Some(a) = resp {
                        action = Some(a);
                    }
                    ui.add_space(8.0);
                }
                ui.add_space(18.0);
            });
        });

        if new_query != query {
            self.sessions.query = new_query;
        }
        if refresh {
            self.spawn_sessions(ctx);
        }
        if new_session {
            self.new_session(ctx);
        }
        if let Some(act) = action {
            match act {
                SessionAction::Open(s) => {
                    self.resume_session(ctx, s.path, s.cwd);
                }
                SessionAction::Delete(s) => {
                    let title = s.title.clone();
                    self.open_confirm(
                        ctx,
                        tr(lang, "Delete this session?", "删除这个会话？", "刪除這個工作階段？"),
                        &format!("{}: {}\n{}", tr(lang, "This removes the transcript and its local artifacts", "这会删除对话记录及其本地附件", "這會刪除對話記錄及其本機附件"), title, s.path),
                        tr(lang, "Delete", "删除", "刪除"),
                        crate::app::ConfirmAction::DeleteSession { path: s.path, title: s.title },
                        true,
                    );
                }
            }
        }
    }

    // ------------------------------------------------------------------
    // Models
    // ------------------------------------------------------------------
    pub(crate) fn render_models_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if !self.settings.omp_loaded && !self.settings.omp_loading && self.settings.omp_error.is_none() {
            self.spawn_omp_config(ctx);
        }
        if self.chat.ready && !self.chat.closed && !self.models.login_loaded && !self.models.login_loading && !self.chat.initialized {
            // wait until bootstrap completes
        } else if self.chat.ready && !self.chat.closed && !self.models.login_loaded && !self.models.login_loading {
            self.load_login_providers(ctx);
        }
        if self.models.catalog.is_none() && !self.models.loading && self.models.error.is_none() {
            self.spawn_models(ctx);
        }

        let mut model_pick: Option<(String, String, String)> = None;
        let mut provider_pick: Option<String> = None;
        let mut provider_login: Option<(String, String)> = None;
        let mut account_logout: Option<(String, Value)> = None;
        let mut refresh_catalog = false;
        let mut custom_provider_open = false;
        let query = self.models.query.clone();
        let mut new_query = query.clone();
        let provider_filter = self.models.provider_filter.clone();
        let catalog = self.models.catalog.clone();
        let loading = self.models.loading;
        let refreshing = self.models.refreshing;
        let error = self.models.error.clone();
        let login_providers = self.models.login_providers.clone();
        let accounts = self.models.accounts.clone();
        let login_loading = self.models.login_loading;
        let login_error = self.models.login_error.clone();
        let login_pending = self.models.login_pending.clone();
        let current_model = self.chat.model.clone();
        let mut login_query = self.models.login_query.clone();
        let login_query_before = login_query.clone();

        ScrollArea::vertical().id_salt("models-page").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(26.0);
            page_column(ui, 1140.0, |ui| {
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((header_w - 190.0).max(240.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Models", "模型", "模型")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(ui, tr(lang, "The live catalog omp resolved from your config, credentials, and gateways.", "omp 根据你的配置、凭据和网关解析出的实时模型目录。", "omp 根據你的設定、憑證與閘道解析出的即時模型目錄。"), 13.2, pal.muted, 820.0);
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(
                            ui,
                            Some(Icon::Refresh),
                            if refreshing { tr(lang, "Refreshing…", "刷新中…", "重新整理中…") } else { tr(lang, "Refresh catalog", "刷新目录", "重新整理目錄") },
                            ButtonKind::Secondary,
                            !refreshing && !loading,
                        ).clicked() {
                            refresh_catalog = true;
                        }
                    });
                });
                ui.add_space(15.0);

                let total = catalog.as_ref().map(|c| c.total).unwrap_or(0);
                let provider_count = catalog.as_ref().map(|c| c.providers.len()).unwrap_or(0);
                let reasoning = catalog.as_ref().map(|c| c.models.iter().filter(|m| m.reasoning).count()).unwrap_or(0);
                let cur_name = current_model.as_ref().map(|m| m.label()).unwrap_or_else(|| tr(lang, "No model", "无模型", "無模型").into());
                let cur_name = crate::pages::truncate(&cur_name, 24);
                let avail = ui.available_width();
                let cw = ((avail - 62.0) / 4.0).max(140.0);
                ui.horizontal(|ui| {
                    stat_card(ui, cw, tr(lang, "MODEL CATALOG", "模型目录", "模型目錄"), &if catalog.is_some() { format_int(total as u64) } else { "—".into() }, tr(lang, "models", "个模型", "個模型"), true);
                    ui.add_space(10.0);
                    stat_card(ui, cw, tr(lang, "PROVIDERS", "提供商", "供應商"), &if catalog.is_some() { provider_count.to_string() } else { "—".into() }, "", false);
                    ui.add_space(10.0);
                    stat_card(ui, cw, tr(lang, "REASONING", "推理模型", "推理模型"), &if catalog.is_some() { reasoning.to_string() } else { "—".into() }, "", false);
                    ui.add_space(10.0);
                    stat_card(ui, cw, tr(lang, "MODEL", "当前模型", "目前模型"), &cur_name, "", false);
                });
                ui.add_space(16.0);

                if let Some(err) = &error {
                    error_card(ui, &pal, tr(lang, "Catalog error", "目录加载失败", "目錄載入失敗"), err, &mut refresh_catalog);
                    ui.add_space(10.0);
                }

                // Two equal-height panels. The catalog gets the remaining width; provider
                // sign-in is searchable and scrolls independently. Stack in narrow windows.
                let stacked = avail < 840.0;
                let right_w = if stacked { avail } else { 372.0 };
                let left_w = if stacked { avail } else { (avail - right_w - 14.0).max(420.0) };
                let panel_h = (ctx.content_rect().height() - 370.0).clamp(400.0, 540.0);
                ui.with_layout(
                    if stacked {
                        egui::Layout::top_down(Align::Min)
                    } else {
                        egui::Layout::left_to_right(Align::Min)
                    },
                    |ui| {
                        // Catalog panel.
                        ui.allocate_ui_with_layout(
                            Vec2::new(left_w, panel_h),
                            egui::Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(left_w);
                                egui::Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 232))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(15))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        let inner_w = (left_w - 32.0).max(240.0);
                                        ui.set_width(inner_w);
                                        ui.set_min_height((panel_h - 32.0).max(180.0));
                                        let inner_top = ui.cursor().top();
                                        ui.add(egui::Label::new(RichText::new(tr(lang, "Model catalog", "模型目录", "模型目錄")).font(pal.display(17.5)).color(pal.text)));
                                        ui.add_space(4.0);
                                        widgets::paragraph(ui, tr(lang, "Click a model to switch the active session to it.", "点击模型即可将当前会话切换到该模型。", "點擊模型即可將目前工作階段切換至該模型。"), 12.2, pal.muted, (inner_w - 4.0).max(160.0));
                                        ui.add_space(8.0);
                                        ui.scope(|ui| {
                                            ui.spacing_mut().interact_size.y = 24.0;
                                            egui::Frame::new()
                                                .fill(Color32::from_rgb(11, 10, 18))
                                                .stroke(Stroke::new(1.0, pal.line))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::symmetric(11, 6))
                                                .show(ui, |ui| {
                                                    ui.set_width((inner_w - 22.0).max(120.0));
                                                    ui.horizontal(|ui| {
                                                        widgets::icon(ui, Icon::Search, 15.0, pal.muted);
                                                        ui.add_space(1.0);
                                                        let edit_w = (ui.available_width() - 4.0).max(80.0);
                                                        ui.add(TextEdit::singleline(&mut new_query).frame(egui::Frame::NONE).desired_width(edit_w).font(pal.body(13.4)).hint_text(RichText::new(tr(lang, "Filter provider or model…", "筛选提供商或模型…", "篩選供應商或模型…")).size(13.2).color(pal.dim)).text_color(pal.text));
                                                    });
                                                });
                                        });
                                        ui.add_space(7.0);
                                        // Provider chips.
                                        ui.horizontal_wrapped(|ui| {
                                            let all_lbl = format!("{} {}", tr(lang, "All", "全部", "全部"), catalog.as_ref().map(|c| c.total).unwrap_or(0));
                                            if chip(ui, Icon::Models, &all_lbl, provider_filter.is_none(), false, true, "").clicked() {
                                                provider_pick = Some(String::new());
                                            }
                                            if let Some(cat) = &catalog {
                                                let mut provs: Vec<(&String, &usize)> = cat.providers.iter().collect();
                                                provs.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
                                                for (p, count) in provs.into_iter().take(8) {
                                                    let label = format!("{p} {count}");
                                                    if chip(ui, Icon::Models, &label, provider_filter.as_deref() == Some(p.as_str()), false, true, "").clicked() {
                                                        provider_pick = Some(p.clone());
                                                    }
                                                }
                                            }
                                        });
                                        ui.add_space(6.0);
                                        if loading && catalog.is_none() {
                                            ui.vertical_centered(|ui| {
                                                ui.add_space(40.0);
                                                widgets::spinner(ui, 26.0);
                                                ui.add_space(6.0);
                                                ui.add(egui::Label::new(RichText::new(tr(lang, "Loading models from omp…", "正在从 omp 加载模型…", "正在從 omp 載入模型…")).size(12.0).color(pal.muted)));
                                                ui.add_space(40.0);
                                            });
                                        } else if let Some(cat) = &catalog {
                                            let q = new_query.trim().to_ascii_lowercase();
                                            let filtered: Vec<&ModelInfo> = cat
                                                .models
                                                .iter()
                                                .filter(|m| {
                                                    if let Some(pf) = &provider_filter {
                                                        if !pf.is_empty() && &m.provider != pf {
                                                            return false;
                                                        }
                                                    }
                                                    q.is_empty()
                                                        || m.name.to_ascii_lowercase().contains(&q)
                                                        || m.id.to_ascii_lowercase().contains(&q)
                                                        || m.provider.to_ascii_lowercase().contains(&q)
                                                })
                                                .collect();
                                            let list_h = (inner_top + panel_h - 32.0 - ui.cursor().top() - 2.0).max(160.0);
                                            if filtered.is_empty() {
                                                ui.vertical_centered(|ui| {
                                                    ui.add_space((list_h * 0.35).min(80.0));
                                                    ui.add(egui::Label::new(RichText::new(tr(lang, "No model matches this filter.", "没有匹配的模型。", "沒有符合的模型。")).size(12.5).color(pal.muted)));
                                                });
                                            } else {
                                                let row_w = (inner_w - 10.0).max(200.0);
                                                ScrollArea::vertical()
                                                    .id_salt("catalog-list")
                                                    .max_height(list_h)
                                                    .min_scrolled_height(list_h)
                                                    .auto_shrink([false, false])
                                                    .show(ui, |ui| {
                                                        ui.set_width(row_w);
                                                        for m in filtered {
                                                            let is_cur = current_model
                                                                .as_ref()
                                                                .map(|c| c.provider == m.provider && c.id == m.id)
                                                                .unwrap_or(false);
                                                            if model_row(ui, &pal, lang, m, is_cur, row_w).clicked() {
                                                                model_pick = Some((m.provider.clone(), m.id.clone(), m.display_name()));
                                                            }
                                                            ui.add_space(4.0);
                                                        }
                                                    });
                                            }
                                        }
                                    });
                            },
                        );
                        if stacked {
                            ui.add_space(12.0);
                        } else {
                            ui.add_space(14.0);
                        }
                        // Provider sign-in panel.
                        ui.allocate_ui_with_layout(
                            Vec2::new(right_w, panel_h),
                            egui::Layout::top_down(Align::Min),
                            |ui| {
                                ui.set_width(right_w);
                                egui::Frame::new()
                                    .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 232))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(15))
                                    .inner_margin(Margin::same(16))
                                    .show(ui, |ui| {
                                        let inner_w = (right_w - 32.0).max(220.0);
                                        ui.set_width(inner_w);
                                        ui.set_min_height((panel_h - 32.0).max(180.0));
                                        let inner_top = ui.cursor().top();
                                        ui.add(egui::Label::new(RichText::new(tr(lang, "Provider sign-in", "厂商登录", "供應商登入")).font(pal.display(17.5)).color(pal.text)));
                                        ui.add_space(4.0);
                                        widgets::paragraph(ui, tr(lang, "Sign in to gateways and accounts omp can use. Browser, OAuth and key prompts appear as dialogs.", "登录 omp 可用的网关与账号。浏览器、OAuth 与密钥输入会以对话框呈现。", "登入 omp 可用的閘道與帳號。瀏覽器、OAuth 與金鑰輸入會以對話框呈現。"), 12.1, pal.muted, (inner_w - 4.0).max(160.0));
                                        ui.add_space(8.0);
                                        if button_icon(
                                            ui,
                                            Some(Icon::Plus),
                                            tr(lang, "Custom provider", "自定义提供商", "自訂供應商"),
                                            ButtonKind::Secondary,
                                            true,
                                        )
                                        .clicked()
                                        {
                                            custom_provider_open = true;
                                        }
                                        ui.add_space(7.0);
                                        ui.scope(|ui| {
                                            ui.spacing_mut().interact_size.y = 24.0;
                                            egui::Frame::new()
                                                .fill(Color32::from_rgb(11, 10, 18))
                                                .stroke(Stroke::new(1.0, pal.line))
                                                .corner_radius(CornerRadius::same(10))
                                                .inner_margin(Margin::symmetric(11, 6))
                                                .show(ui, |ui| {
                                                    ui.set_width((inner_w - 22.0).max(120.0));
                                                    ui.horizontal(|ui| {
                                                        widgets::icon(ui, Icon::Search, 15.0, pal.muted);
                                                        ui.add_space(1.0);
                                                        let edit_w = (ui.available_width() - 4.0).max(80.0);
                                                        ui.add(TextEdit::singleline(&mut login_query).frame(egui::Frame::NONE).desired_width(edit_w).font(pal.body(13.4)).hint_text(RichText::new(tr(lang, "Search providers…", "搜索厂商…", "搜尋供應商…")).size(13.2).color(pal.dim)).text_color(pal.text));
                                                    });
                                                });
                                        });
                                        ui.add_space(7.0);
                                        if let Some(pending) = &login_pending {
                                            ui.horizontal(|ui| {
                                                widgets::spinner(ui, 14.0);
                                                ui.add(egui::Label::new(RichText::new(format!("{} {pending}…", tr(lang, "Waiting for sign-in", "等待登录", "等待登入"))).size(11.5).color(pal.amber)));
                                            });
                                            ui.add_space(4.0);
                                        }
                                        if let Some(err) = &login_error {
                                            ui.add(egui::Label::new(RichText::new(err).size(11.3).color(pal.red)));
                                            ui.add_space(4.0);
                                            if button(ui, tr(lang, "Retry", "重试", "重試"), ButtonKind::Secondary, true).clicked() {
                                                self.models.login_loaded = false;
                                            }
                                        }
                                        let list_h = (inner_top + panel_h - 32.0 - ui.cursor().top() - 2.0).max(140.0);
                                        if login_loading && login_providers.is_empty() {
                                            ui.vertical_centered(|ui| {
                                                ui.add_space(40.0);
                                                widgets::spinner(ui, 24.0);
                                                ui.add_space(6.0);
                                                ui.add(egui::Label::new(RichText::new(tr(lang, "Loading providers…", "正在加载提供商…", "正在載入供應商…")).size(11.5).color(pal.muted)));
                                            });
                                        } else {
                                            let q = login_query.trim().to_ascii_lowercase();
                                            ScrollArea::vertical()
                                                .id_salt("provider-signin-list")
                                                .max_height(list_h)
                                                .min_scrolled_height(list_h)
                                                .auto_shrink([false, false])
                                                .show(ui, |ui| {
                                                    ui.set_width((inner_w - 10.0).max(160.0));
                                                    let mut provs = login_providers.clone();
                                                    provs.sort_by(|a, b| {
                                                        let aa = a.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
                                                        let ba = b.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
                                                        ba.cmp(&aa).then_with(|| {
                                                            let an = a.get("name").or_else(|| a.get("id")).and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                                                            let bn = b.get("name").or_else(|| b.get("id")).and_then(Value::as_str).unwrap_or("").to_ascii_lowercase();
                                                            an.cmp(&bn)
                                                        })
                                                    });
                                                    provs.retain(|p| {
                                                        p.get("available").and_then(Value::as_bool).unwrap_or(true)
                                                            && (q.is_empty()
                                                                || p.get("name").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase().contains(&q)
                                                                || p.get("id").and_then(Value::as_str).unwrap_or("").to_ascii_lowercase().contains(&q))
                                                    });
                                                    if provs.is_empty() {
                                                        ui.vertical_centered(|ui| {
                                                            ui.add_space(30.0);
                                                            ui.add(egui::Label::new(RichText::new(tr(lang, "No providers match this search.", "没有匹配的厂商。", "沒有符合的供應商。")).size(12.0).color(pal.muted)));
                                                            ui.add_space(30.0);
                                                        });
                                                    } else {
                                                        for p in &provs {
                                                            let id = p.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                                                            let name = p.get("name").and_then(Value::as_str).unwrap_or(&id).to_string();
                                                            let authed = p.get("authenticated").and_then(Value::as_bool).unwrap_or(false);
                                                            if provider_row(ui, &pal, lang, &id, &name, authed, login_pending.is_none()).clicked() {
                                                                provider_login = Some((id, name));
                                                            }
                                                            ui.add_space(4.0);
                                                        }
                                                    }
                                                    if !accounts.is_empty() {
                                                        ui.add_space(6.0);
                                                        ui.separator();
                                                        ui.add_space(4.0);
                                                        widgets::eyebrow(ui, tr(lang, "ACCOUNTS", "已登录账号", "已登入帳號"), pal.dim);
                                                        ui.add_space(4.0);
                                                        for a in &accounts {
                                                            ui.horizontal(|ui| {
                                                                let label = a
                                                                    .get("label")
                                                                    .or_else(|| a.get("providerName"))
                                                                    .or_else(|| a.get("provider"))
                                                                    .and_then(Value::as_str)
                                                                    .unwrap_or("account")
                                                                    .to_string();
                                                                ui.add(egui::Label::new(RichText::new(label).size(12.0).color(pal.text)));
                                                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                                                    if button(ui, tr(lang, "Sign out", "退出登录", "登出"), ButtonKind::Ghost, true).clicked() {
                                                                        let provider = a.get("provider").and_then(Value::as_str).unwrap_or("").to_string();
                                                                        let cred = a.get("credentialId").cloned().unwrap_or(Value::Null);
                                                                        account_logout = Some((provider, cred));
                                                                    }
                                                                });
                                                            });
                                                        }
                                                    }
                                                });
                                        }
                                    });
                            },
                        );
                    },
                );
                ui.add_space(20.0);
            });
        });

        if new_query != query {
            self.models.query = new_query;
        }
        if login_query != login_query_before {
            self.models.login_query = login_query;
        }
        if let Some(f) = provider_pick {
            self.models.provider_filter = if f.is_empty() { None } else { Some(f) };
        }
        if refresh_catalog {
            self.spawn_models_refresh(ctx);
        }
        if custom_provider_open {
            self.modal = Some(Modal::CustomProvider(Box::default()));
        }
        if let Some((provider, id, name)) = model_pick {
            self.send_rpc(
                ctx,
                serde_json::json!({"type": "set_model", "provider": provider, "modelId": id}),
                RpcKind::SetModel { provider, id, name },
                30000,
            );
        }
        if let Some((id, name)) = provider_login {
            if self.models.login_pending.is_some() {
                self.toast(tr(lang, "A sign-in is already in progress", "已有登录正在进行", "已有登入正在進行"), ToastKind::Info);
            } else if self.session.is_none() || self.chat.closed {
                self.toast(tr(lang, "No active omp session", "没有活动的 omp 会话", "沒有作用中的 omp 工作階段"), ToastKind::Warning);
            } else {
                self.models.login_pending = Some(name.clone());
                self.models.login_error = None;
                self.toast(format!("{} {name}…", tr(lang, "Waiting for sign-in", "等待登录", "等待登入")), ToastKind::Info);
                self.send_rpc(ctx, serde_json::json!({"type": "login", "providerId": id}), RpcKind::Login { provider_name: name }, 0);
            }
        }
        if let Some((provider, cred)) = account_logout {
            self.send_rpc(ctx, serde_json::json!({"type": "logout", "providerId": provider, "credentialId": cred}), RpcKind::Logout, 20000);
        }
    }

    // ------------------------------------------------------------------
    // Usage
    // ------------------------------------------------------------------
    pub(crate) fn render_usage_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if !self.usage.loaded && !self.usage.loading {
            self.spawn_usage(ctx);
        }
        let mut refresh = false;
        let mut refresh_resets = false;
        let usage = self.usage.usage.clone();
        let stats = self.usage.stats.clone();
        let errors = self.usage.errors.clone();
        let loading = self.usage.loading;
        let fetched_at = self.usage.fetched_at;

        ScrollArea::vertical().id_salt("usage-page").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(26.0);
            page_column(ui, 1140.0, |ui| {
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((header_w - 150.0).max(240.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Usage", "用量", "用量")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(ui, tr(lang, "Token spend, request history and provider limits reported by omp.", "omp 报告的 Token 花费、请求记录与提供商额度。", "omp 回報的 Token 花費、請求記錄與供應商額度。"), 13.2, pal.muted, 820.0);
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(ui, Some(Icon::Refresh), tr(lang, "Refresh", "刷新", "重新整理"), ButtonKind::Secondary, !loading).clicked() {
                            refresh = true;
                        }
                    });
                });
                ui.add_space(15.0);

                for e in &errors {
                    error_card(ui, &pal, tr(lang, "Usage report error", "用量报告错误", "用量報告錯誤"), e, &mut refresh);
                    ui.add_space(8.0);
                }
                if loading && usage.is_none() && stats.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(50.0);
                        widgets::spinner(ui, 28.0);
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Asking omp for usage and stats…", "正在向 omp 查询用量与统计…", "正在向 omp 查詢用量與統計…")).size(12.5).color(pal.muted)));
                        ui.add_space(50.0);
                    });
                    return;
                }

                let overall = stats.as_ref().and_then(|s| s.get("overall")).and_then(Value::as_object);
                let by_model: Vec<Value> = stats
                    .as_ref()
                    .and_then(|s| s.get("byModel"))
                    .and_then(Value::as_array)
                    .cloned()
                    .unwrap_or_default();
                if let Some(o) = overall {
                    let f = |k: &str| o.get(k).and_then(Value::as_f64).unwrap_or(0.0);
                    let input = f("totalInputTokens");
                    let output = f("totalOutputTokens");
                    let total_tok = input + output;
                    let cache_save = o.get("cacheSavings").and_then(Value::as_f64).unwrap_or(f("cacheRate"));
                    let avail = ui.available_width();
                    let cw = ((avail - 62.0) / 4.0).max(140.0);
                    ui.horizontal(|ui| {
                        stat_card(ui, cw, tr(lang, "SPEND", "花费", "花費"), &format_cost(f("totalCost")), "", true);
                        ui.add_space(10.0);
                        let req = o.get("totalRequests").and_then(Value::as_u64).unwrap_or(0);
                        let failed = o.get("failedRequests").and_then(Value::as_u64).unwrap_or(0);
                        stat_card(ui, cw, tr(lang, "REQUESTS", "请求数", "請求數"), &format_int(req), &format!("{} {failed}", tr(lang, "failed", "失败", "失敗")), false);
                        ui.add_space(10.0);
                        let cache_read = o.get("totalCacheReadTokens").and_then(Value::as_u64).unwrap_or(0);
                        stat_card(ui, cw, tr(lang, "TOKENS", "Token", "Token"), &format_compact(total_tok as u64), &format!("cache {}", format_compact(cache_read)), false);
                        ui.add_space(10.0);
                        stat_card(ui, cw, tr(lang, "CACHE SAVINGS", "缓存节省", "快取節省"), &format!("{:.1}%", cache_save * 100.0), "", false);
                    });
                    ui.add_space(18.0);
                } else if !loading {
                    egui::Frame::new()
                        .fill(alpha(pal.surface, 190))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(15))
                        .inner_margin(Margin::same(16))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            empty_state(ui, Icon::Usage, tr(lang, "No stats yet", "还没有统计数据", "還沒有統計資料"), tr(lang, "Run a few prompts and omp will record request and token totals here.", "运行几次提问后，omp 会在这里记录请求与 Token 统计。", "執行幾次提問後，omp 會在這裡記錄請求與 Token 統計。"));
                        });
                    ui.add_space(14.0);
                }

                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(tr(lang, "Provider limits", "提供商额度", "供應商額度")).font(pal.display(20.0)).color(pal.text)));
                    if let Some(g) = usage.as_ref().and_then(|u| u.get("generatedAt")).and_then(Value::as_u64) {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(backend::rel_time(g, lang)).size(10.8).color(pal.dim)));
                    }
                });
                ui.add_space(2.0);
                widgets::paragraph(
                    ui,
                    tr(
                        lang,
                        "Quota windows reported by omp for each connected account. API-key providers expose their own upstream windows when available.",
                        "omp 为每个已连接账号返回的额度窗口。使用 API Key 的 provider 会在上游支持时显示各自的额度窗口。",
                        "omp 為每個已連線帳號回傳的額度視窗。使用 API Key 的 provider 會在上游支援時顯示各自的額度視窗。",
                    ),
                    12.0,
                    pal.muted,
                    ui.available_width(),
                );
                ui.add_space(10.0);
                report_section(ui, &pal, lang, usage.as_ref(), self.omp_caps.usage_credits());

                ui.add_space(18.0);
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(tr(lang, "Stats by model", "按模型统计", "依模型統計")).font(pal.display(20.0)).color(pal.text)));
                    if let Some(ts) = overall.and_then(|o| o.get("lastTimestamp")).and_then(Value::as_u64) {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(backend::rel_time(ts, lang)).size(10.8).color(pal.dim)));
                    }
                });
                ui.add_space(10.0);
                model_stats_section(ui, &pal, lang, &by_model);

                if usage.is_some() || stats.is_some() {
                    ui.add_space(16.0);
                    ui.add(egui::Label::new(RichText::new(tr(lang, "Raw data", "原始数据", "原始資料")).font(pal.display(20.0)).color(pal.text)));
                    ui.add_space(6.0);
                    if let Some(u) = &usage {
                        raw_json_block(ui, &pal, lang, "usage", u);
                    }
                    if let Some(st) = &stats {
                        raw_json_block(ui, &pal, lang, "stats", st);
                    }
                }
                if fetched_at > 0 {
                    ui.add_space(4.0);
                    ui.add(egui::Label::new(RichText::new(format!("{} · {}", tr(lang, "Fetched", "获取于", "取得於"), backend::rel_time(fetched_at, lang))).size(10.8).color(pal.dim)));
                }
                ui.add_space(16.0);
                // Per-account saved usage resets (`omp usage reset`).
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(tr(lang, "Saved usage resets", "已保存的用量重置", "已儲存的用量重設")).font(pal.display(18.0)).color(pal.text)));
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(ui, Some(Icon::Refresh), tr(lang, "List resets", "刷新重置", "重新整理重設"), ButtonKind::Secondary, !self.usage.reset_loading).clicked() {
                            refresh_resets = true;
                        }
                    });
                });
                ui.add_space(6.0);
                widgets::paragraph(
                    ui,
                    tr(
                        lang,
                        "Codex and Claude accounts can bank rate-limit resets. Spend one from here with `omp usage reset`.",
                        "Codex 与 Claude 账号可以储备限流重置。在这里通过 `omp usage reset` 使用。",
                        "Codex 與 Claude 帳號可以儲備限流重設。在這裡透過 `omp usage reset` 使用。",
                    ),
                    11.8,
                    pal.muted,
                    ui.available_width(),
                );
                ui.add_space(6.0);
                if self.usage.reset_loading {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui, 14.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Listing saved resets…", "正在列出已保存的重置…", "正在列出已儲存的重設…")).size(11.8).color(pal.muted)));
                    });
                }
                if let Some(err) = self.usage.reset_error.clone() {
                    ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
                }
                if self.usage.reset_no_accounts {
                    widgets::paragraph(
                        ui,
                        tr(
                            lang,
                            "No OAuth subscription account is signed in. API-key providers don't need a login for usage or reset checks — only Codex / Claude / Stencil subscription reset credits use `/login` accounts.",
                            "当前未登录 OAuth 订阅账号。使用 API Key 的 provider 无需登录即可查询用量或重置；只有 Codex / Claude / Stencil 订阅账号的重置额度需要通过 `/login` 登录。",
                            "目前未登入 OAuth 訂閱帳號。使用 API Key 的 provider 無需登入即可查詢用量或重設；只有 Codex / Claude / Stencil 訂閱帳號的重設額度需要透過 `/login` 登入。",
                        ),
                        11.8,
                        pal.muted,
                        ui.available_width(),
                    );
                } else if let Some(text) = self.usage.reset_text.clone() {
                    let accounts = parse_reset_accounts(&text);
                    if accounts.is_empty() {
                        let msg = text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("");
                        let shown = if msg.is_empty() {
                            tr(lang, "No saved resets reported.", "没有报告已保存的重置。", "沒有回報已儲存的重設。").to_string()
                        } else {
                            msg.to_string()
                        };
                        ui.add(egui::Label::new(RichText::new(shown).size(12.0).color(pal.muted)));
                    }
                    for (label, target, detail, spendable) in accounts {
                        egui::Frame::new()
                            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(12))
                            .inner_margin(Margin::symmetric(14, 10))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.vertical(|ui| {
                                        ui.add(egui::Label::new(RichText::new(format!("{label} · {target}")).size(12.8).color(pal.text)).truncate());
                                        ui.add(egui::Label::new(RichText::new(detail).size(11.2).color(pal.muted)).truncate());
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                        if button(ui, tr(lang, "Spend reset", "使用重置", "使用重設"), ButtonKind::Secondary, spendable).clicked() {
                                            self.usage.reset_error = None;
                                            self.spawn_cli_action(ctx, "usage_reset_action", vec!["usage".into(), "reset".into(), target.clone()]);
                                        }
                                    });
                                });
                            });
                        ui.add_space(6.0);
                    }
                }
                ui.add_space(20.0);
            });
        });
        if refresh {
            self.usage.loaded = false;
            self.spawn_usage(ctx);
        }
        if refresh_resets {
            self.usage.reset_loading = true;
            self.usage.reset_error = None;
            self.spawn_cli_text(ctx, "usage_resets", vec!["usage".into(), "reset".into()], 30);
        }
    }
}

/// Parse `omp usage reset` listing lines into (label, target, detail, spendable).
fn parse_reset_accounts(text: &str) -> Vec<(String, String, String, bool)> {
    let mut out = Vec::new();
    for line in text.lines() {
        let t = line.trim();
        let Some(rest) = t.strip_prefix("- ") else { continue };
        let Some(open) = rest.find('[') else { continue };
        let Some(close_rel) = rest[open..].find(']') else { continue };
        let close = open + close_rel;
        let inside = &rest[open + 1..close];
        let Some(target) = inside.rsplit('·').next().map(str::trim) else { continue };
        if !target.contains('/') {
            continue;
        }
        let label = rest[..open].trim().trim_end_matches(" (active)").trim().to_string();
        let detail = rest[close + 1..].trim().trim_start_matches(':').trim().to_string();
        let spendable = detail.contains("usable now") && !detail.contains("0 usable now");
        out.push((label, target.to_string(), detail, spendable));
    }
    out
}

pub(crate) fn session_matches(s: &SessionInfo, query: &str) -> bool {
    let q = query.trim().to_ascii_lowercase();
    q.is_empty()
        || s.title.to_ascii_lowercase().contains(&q)
        || s.preview.to_ascii_lowercase().contains(&q)
        || s.cwd.to_ascii_lowercase().contains(&q)
        || s.model.to_ascii_lowercase().contains(&q)
}

enum SessionAction {
    Open(SessionInfo),
    Delete(SessionInfo),
}

fn session_card(
    ui: &mut Ui,
    pal: &Palette,
    lang: Lang,
    s: &SessionInfo,
    active: bool,
    busy: bool,
) -> Option<SessionAction> {
    let mut act: Option<SessionAction> = None;
    let w = ui.available_width();
    let fill = if active { Color32::from_rgb(18, 15, 29) } else { Color32::from_rgba_unmultiplied(14, 13, 22, 225) };
    let stroke = if active { Stroke::new(1.0, alpha(pal.accent, 110)) } else { Stroke::new(1.0, pal.line) };
    egui::Frame::new()
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(13))
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(w - 34.0);
            ui.horizontal(|ui| {
                ui.vertical(|ui| {
                    ui.set_width(w - 220.0);
                    ui.horizontal(|ui| {
                        ui.add(
                            egui::Label::new(RichText::new(truncate(&s.title, 54)).size(14.0).color(pal.text))
                                .truncate(),
                        );
                        if active {
                            badge(ui, tr(lang, "CURRENT", "当前", "目前"), pal.accent2);
                        }
                    });
                    if !s.preview.is_empty() {
                        ui.add_space(2.0);
                        ui.add(egui::Label::new(RichText::new(truncate(&s.preview, 150)).size(11.8).color(pal.muted)).truncate());
                    }
                    ui.add_space(5.0);
                    let meta = format!(
                        "{} · {} · {} · {}",
                        if s.cwd.is_empty() { "—".to_string() } else { pretty_path(Path::new(&s.cwd)) },
                        if s.model.is_empty() { tr(lang, "unknown model", "未知模型", "未知模型") } else { &s.model },
                        backend::rel_time(s.updated, lang),
                        format_size(s.size)
                    );
                    ui.add(egui::Label::new(RichText::new(meta).size(10.8).color(pal.dim)).truncate());
                });
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if icon_button(ui, Icon::Trash, false, !busy, tr(lang, "Delete session", "删除会话", "刪除工作階段")).clicked() {
                        act = Some(SessionAction::Delete(s.clone()));
                    }
                    if button_icon(ui, Some(Icon::ChevronRight), tr(lang, "Open", "打开", "開啟"), ButtonKind::Secondary, !busy).clicked() {
                        act = Some(SessionAction::Open(s.clone()));
                    }
                });
            });
        });
    act
}

fn fit_galley(painter: &egui::Painter, text: &str, font: egui::FontId, color: Color32, max_w: f32) -> std::sync::Arc<egui::Galley> {
    let full = painter.layout_no_wrap(text.to_owned(), font.clone(), color);
    if full.size().x <= max_w || text.is_empty() {
        return full;
    }
    let chars: Vec<char> = text.chars().collect();
    let mut lo = 0usize;
    let mut hi = chars.len();
    let mut best = painter.layout_no_wrap("…".to_owned(), font.clone(), color);
    while lo < hi {
        let mid = (lo + hi).div_ceil(2);
        let mut s: String = chars[..mid].iter().collect();
        s.push('…');
        let g = painter.layout_no_wrap(s, font.clone(), color);
        if g.size().x <= max_w {
            best = g;
            lo = mid;
        } else {
            hi = mid - 1;
        }
    }
    best
}

fn model_row(ui: &mut Ui, pal: &Palette, lang: Lang, m: &ModelInfo, selected: bool, width: f32) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 56.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.1);
    let fill = if selected {
        alpha(pal.accent, 20)
    } else if hover > 0.0 {
        Color32::from_rgb(20, 18, 32)
    } else {
        Color32::from_rgba_unmultiplied(17, 16, 27, 150)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(11), fill);
    ui.painter().rect_stroke(rect, CornerRadius::same(11), Stroke::new(1.0, if selected { alpha(pal.accent, 90) } else { alpha(pal.line, 180) }), StrokeKind::Inside);
    let tile = egui::Rect::from_min_size(egui::Pos2::new(rect.left() + 10.0, rect.center().y - 15.0), Vec2::splat(30.0));
    ui.painter().rect_filled(tile, CornerRadius::same(9), alpha(pal.surface3, 220));
    ui.painter().rect_stroke(tile, CornerRadius::same(9), Stroke::new(1.0, pal.line), StrokeKind::Inside);
    paint_icon(ui.painter(), tile.shrink(7.0), widgets::provider_icon(&m.provider), pal.accent2);
    let mut badges: Vec<(std::sync::Arc<egui::Galley>, Color32)> = Vec::new();
    if selected {
        badges.push((
            ui.painter().layout_no_wrap(tr(lang, "ACTIVE", "当前", "目前").to_string(), FontId::new(10.0, egui::FontFamily::Proportional), pal.accent2),
            pal.accent2,
        ));
    }
    if let Some(cw) = m.context_window {
        badges.push((
            ui.painter().layout_no_wrap(format_compact(cw), FontId::new(10.0, egui::FontFamily::Proportional), pal.muted),
            pal.muted,
        ));
    }
    if m.reasoning {
        badges.push((
            ui.painter().layout_no_wrap(tr(lang, "Reasoning", "推理", "推理").to_string(), FontId::new(10.0, egui::FontFamily::Proportional), pal.accent2),
            pal.accent2,
        ));
    }
    let mut media: Vec<&str> = Vec::new();
    if m.image {
        media.push("image");
    }
    if m.audio {
        media.push("audio");
    }
    if m.video {
        media.push("video");
    }
    if !media.is_empty() {
        badges.push((
            ui.painter().layout_no_wrap(media.join("+"), FontId::new(10.0, egui::FontFamily::Proportional), pal.blue),
            pal.blue,
        ));
    }
    if !m.thinking_levels.is_empty() {
        badges.push((
            ui.painter().layout_no_wrap(
                format!("{} {}", m.thinking_levels.len(), tr(lang, "levels", "档", "檔")),
                FontId::new(10.0, egui::FontFamily::Proportional),
                pal.muted,
            ),
            pal.muted,
        ));
    }
    let mut x = rect.right() - 10.0;
    for (g, color) in badges {
        let w = g.size().x + 14.0;
        x -= w;
        let r = egui::Rect::from_min_size(egui::Pos2::new(x, rect.center().y - 9.0), Vec2::new(w, 18.0));
        ui.painter().rect_filled(r, CornerRadius::same(6), alpha(color, 20));
        ui.painter().rect_stroke(r, CornerRadius::same(6), Stroke::new(1.0, alpha(color, 60)), StrokeKind::Inside);
        ui.painter().galley(egui::Pos2::new(r.center().x - g.size().x / 2.0, r.center().y - g.size().y / 2.0), g, color);
        x -= 6.0;
    }
    let text_x = tile.right() + 10.0;
    let text_w = (x - 4.0 - text_x).max(40.0);
    let name = m.display_name();
    let ng = fit_galley(ui.painter(), &name, FontId::new(13.0, egui::FontFamily::Proportional), pal.text, text_w);
    ui.painter().galley(egui::Pos2::new(text_x, rect.top() + 10.0), ng, pal.text);
    let idg = fit_galley(ui.painter(), &m.selector(), pal.mono(10.5), pal.muted, text_w);
    ui.painter().galley(egui::Pos2::new(text_x, rect.top() + 31.0), idg, pal.muted);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn provider_row(
    ui: &mut Ui,
    pal: &Palette,
    lang: Lang,
    id: &str,
    name: &str,
    authed: bool,
    enabled: bool,
) -> egui::Response {
    let width = ui.available_width();
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 42.0), if enabled { Sense::click() } else { Sense::hover() });
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered() && enabled, 0.1);
    let fill = if authed {
        alpha(pal.accent, if hover > 0.0 { 28 } else { 16 })
    } else if hover > 0.0 {
        Color32::from_rgb(20, 18, 32)
    } else {
        Color32::from_rgba_unmultiplied(17, 16, 27, 150)
    };
    ui.painter().rect_filled(rect, CornerRadius::same(10), fill);
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(10),
        Stroke::new(1.0, if authed { alpha(pal.accent, 62) } else { alpha(pal.line, 170) }),
        StrokeKind::Inside,
    );
    let tile = egui::Rect::from_min_size(egui::Pos2::new(rect.left() + 8.0, rect.center().y - 14.0), Vec2::splat(28.0));
    ui.painter().rect_filled(tile, CornerRadius::same(8), alpha(pal.surface3, 210));
    ui.painter().rect_stroke(tile, CornerRadius::same(8), Stroke::new(1.0, pal.line), StrokeKind::Inside);
    let icon_key = if id.is_empty() { name } else { id };
    paint_icon(ui.painter(), tile.shrink(6.5), widgets::provider_icon(icon_key), pal.accent2);
    let color = if enabled { pal.accent2 } else { pal.muted };
    let badge_text = if authed {
        tr(lang, "Signed in", "已登录", "已登入")
    } else {
        tr(lang, "Sign in", "登录", "登入")
    };
    let g = ui
        .painter()
        .layout_no_wrap(badge_text.to_string(), FontId::new(10.5, egui::FontFamily::Proportional), color);
    let badge_w = g.size().x + 30.0;
    let badge_rect = egui::Rect::from_min_size(
        egui::Pos2::new(rect.right() - 8.0 - badge_w, rect.center().y - 10.0),
        Vec2::new(badge_w, 20.0),
    );
    ui.painter().rect_filled(badge_rect, CornerRadius::same(7), alpha(color, 16));
    ui.painter().rect_stroke(badge_rect, CornerRadius::same(7), Stroke::new(1.0, alpha(color, 55)), StrokeKind::Inside);
    paint_icon(
        ui.painter(),
        egui::Rect::from_min_size(egui::Pos2::new(badge_rect.left() + 7.0, badge_rect.center().y - 5.5), Vec2::splat(11.0)),
        if authed { Icon::Check } else { Icon::Plus },
        color,
    );
    ui.painter().galley(
        egui::Pos2::new(badge_rect.left() + 22.0, badge_rect.center().y - g.size().y / 2.0),
        g,
        color,
    );
    let text_x = tile.right() + 9.0;
    let text_w = (badge_rect.left() - 8.0 - text_x).max(36.0);
    let ng = fit_galley(ui.painter(), name, FontId::new(12.6, egui::FontFamily::Proportional), if enabled { pal.text } else { pal.muted }, text_w);
    ui.painter().galley(egui::Pos2::new(text_x, rect.center().y - ng.size().y / 2.0), ng, if enabled { pal.text } else { pal.muted });
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp.on_hover_text(if id.is_empty() || id == name { name.to_string() } else { format!("{name}\n{id}") })
}

fn error_card(ui: &mut Ui, pal: &Palette, title: &str, body: &str, _retry: &mut bool) {
    egui::Frame::new()
        .fill(alpha(pal.red, 14))
        .stroke(Stroke::new(1.0, alpha(pal.red, 70)))
        .corner_radius(CornerRadius::same(12))
        .inner_margin(Margin::same(12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                paint_icon(ui.painter(), egui::Rect::from_min_size(ui.cursor().min, Vec2::splat(16.0)), Icon::Alert, pal.red);
                ui.add_space(20.0);
                ui.vertical(|ui| {
                    ui.add(egui::Label::new(RichText::new(title).size(12.5).color(pal.red)));
                    ui.add(egui::Label::new(RichText::new(body).size(11.8).color(pal.text2)));
                });
            });
        });
}

#[derive(Clone, Debug, Default)]
struct LimitInfo {
    label: String,
    ratio: f32,
    detail: String,
    reset: Option<String>,
    status: Option<String>,
    notes: Vec<String>,
}

fn json_f64(v: &Value, key: &str) -> Option<f64> {
    v.get(key).and_then(|x| x.as_f64().or_else(|| x.as_str().and_then(|s| s.parse().ok())))
}

fn parse_limit(item: &Value) -> LimitInfo {
    let amount = item.get("amount").unwrap_or(item);
    let unit = amount.get("unit").or_else(|| item.get("unit")).and_then(Value::as_str).unwrap_or("");
    let used = json_f64(amount, "used").or_else(|| json_f64(item, "used"));
    let limit = json_f64(amount, "limit").or_else(|| json_f64(item, "limit"));
    let remaining = json_f64(amount, "remaining").or_else(|| json_f64(item, "remaining"));
    let used_fraction = json_f64(amount, "usedFraction")
        .or_else(|| json_f64(item, "usedFraction"))
        .or_else(|| json_f64(item, "usedPercent").map(|p| p / 100.0))
        .or_else(|| if unit == "percent" { used.map(|u| u / 100.0) } else { None })
        .or_else(|| match (used, limit) {
            (Some(u), Some(l)) if l > 0.0 => Some(u / l),
            _ => None,
        })
        .or_else(|| json_f64(amount, "remainingFraction").or_else(|| json_f64(item, "remainingFraction")).map(|r| 1.0 - r))
        .or_else(|| match (remaining, limit) {
            (Some(r), Some(l)) if l > 0.0 => Some(1.0 - r / l),
            _ => None,
        });
    let status = item.get("status").and_then(Value::as_str).map(str::to_string);
    let exhausted = matches!(status.as_deref(), Some("exhausted" | "rate-limited"));
    let ratio = used_fraction.unwrap_or(if exhausted { 1.0 } else { 0.0 }).clamp(0.0, 1.5) as f32;

    let detail = if unit == "percent" || item.get("usedPercent").is_some() || json_f64(amount, "usedFraction").is_some() {
        let pct = used
            .or_else(|| json_f64(item, "usedPercent"))
            .map(|u| u.round())
            .unwrap_or_else(|| (used_fraction.unwrap_or(0.0) * 100.0).round());
        let left = json_f64(amount, "remainingFraction")
            .or_else(|| json_f64(item, "remainingFraction"))
            .map(|r| (r * 100.0).round())
            .unwrap_or_else(|| (100.0 - pct).max(0.0));
        format!("{pct:.0}% used · {left:.0}% left")
    } else {
        match (used, limit, remaining) {
            (Some(u), Some(l), _) => format!("{u:.1} / {l:.1} {unit}"),
            (_, Some(l), Some(r)) => format!("{r:.1} / {l:.1} {unit} left"),
            (Some(u), _, _) => format!("{u:.1} {unit} used"),
            (_, _, Some(r)) => format!("{r:.1} {unit} left"),
            _ => String::new(),
        }
    };

    let notes = item
        .get("notes")
        .and_then(Value::as_array)
        .map(|arr| arr.iter().filter_map(Value::as_str).map(str::to_string).collect())
        .unwrap_or_default();
    LimitInfo {
        label: item
            .get("label")
            .or_else(|| item.get("name"))
            .or_else(|| item.get("title"))
            .or_else(|| item.get("windowType"))
            .and_then(Value::as_str)
            .unwrap_or("window")
            .to_string(),
        ratio,
        detail,
        reset: limit_reset_text(item),
        status,
        notes,
    }
}

fn limit_reset_text(item: &Value) -> Option<String> {
    let value = item
        .get("resetsAt")
        .or_else(|| item.get("resetAt"))
        .or_else(|| item.get("window").and_then(|w| w.get("resetsAt")))
        .or_else(|| item.get("resetsIn"))?;
    if let Some(ms) = value.as_u64() {
        let ms = if ms < 100_000_000_000 { ms * 1000 } else { ms };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if ms <= now {
            return Some("resets now".into());
        }
        let mins = (ms - now) / 60_000;
        let text = if mins < 1 {
            "<1m".to_string()
        } else if mins < 60 {
            format!("{mins}m")
        } else if mins < 24 * 60 {
            format!("{}h {}m", mins / 60, mins % 60)
        } else {
            format!("{}d {}h", mins / (24 * 60), (mins % (24 * 60)) / 60)
        };
        return Some(format!("resets in {text}"));
    }
    value.as_str().map(|s| format!("resets {s}"))
}

fn model_stats_section(ui: &mut Ui, pal: &Palette, lang: Lang, by_model: &[Value]) {
    if by_model.is_empty() {
        egui::Frame::new()
            .fill(alpha(pal.surface, 190))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(15))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                empty_state(
                    ui,
                    Icon::Usage,
                    tr(lang, "No model spend yet", "还没有模型花费", "還沒有模型花費"),
                    tr(lang, "omp stats will list per-model cost here.", "omp stats 会在这里列出各模型的费用。", "omp stats 會在這裡列出各模型的費用。"),
                );
            });
        return;
    }
    let mut sorted = by_model.to_vec();
    sorted.sort_by(|a, b| {
        let ac = a.get("totalCost").and_then(Value::as_f64).unwrap_or(0.0);
        let bc = b.get("totalCost").and_then(Value::as_f64).unwrap_or(0.0);
        bc.partial_cmp(&ac).unwrap_or(std::cmp::Ordering::Equal)
    });
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 232))
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(16))
        .inner_margin(Margin::symmetric(18, 6))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            for (idx, m) in sorted.iter().take(24).enumerate() {
                let model = m.get("model").and_then(Value::as_str).unwrap_or("unknown");
                let provider = m.get("provider").and_then(Value::as_str).unwrap_or("");
                let req = m.get("totalRequests").and_then(Value::as_u64).unwrap_or(0);
                let cache = m.get("cacheRate").and_then(Value::as_f64).unwrap_or(0.0) * 100.0;
                let tok = m.get("totalInputTokens").and_then(Value::as_u64).unwrap_or(0)
                    + m.get("totalOutputTokens").and_then(Value::as_u64).unwrap_or(0);
                let cost = m.get("totalCost").and_then(Value::as_f64).unwrap_or(0.0);
                if idx > 0 {
                    ui.separator();
                }
                ui.add_space(8.0);
                let row_w = ui.available_width();
                let right_w = (row_w * 0.28).clamp(92.0, 148.0);
                let left_w = (row_w - right_w - 12.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), egui::Layout::top_down(Align::Min), |ui| {
                        ui.set_width(left_w);
                        ui.add(egui::Label::new(RichText::new(model).size(13.4).color(pal.text)).truncate());
                        let req_label = tr(lang, "{n} req", "{n} 次请求", "{n} 次請求").replace("{n}", &req.to_string());
                        ui.add(egui::Label::new(RichText::new(format!("{provider} · {req_label} · cache {cache:.0}%")).size(11.0).color(pal.muted)).truncate());
                    });
                    ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), egui::Layout::top_down(Align::Max), |ui| {
                        ui.set_width(right_w);
                        ui.add(egui::Label::new(RichText::new(format_cost(cost)).size(13.0).color(pal.text)));
                        ui.add(egui::Label::new(RichText::new(format!("{} tok", format_compact(tok))).size(10.8).color(pal.muted)));
                    });
                });
                ui.add_space(8.0);
            }
        });
}

/// Purchased credit balance/funding introduced by omp 19.8.16 (`UsageReport.credits`).
fn render_credits_row(ui: &mut Ui, pal: &Palette, lang: Lang, credits: &Value) {
    let Some(obj) = credits.as_object() else { return };
    let unlimited = obj.get("unlimited").and_then(Value::as_bool).unwrap_or(false);
    let has_credits = obj.get("hasCredits").and_then(Value::as_bool);
    let balance = obj.get("balance").and_then(|v| {
        v.as_str()
            .filter(|s| !s.trim().is_empty())
            .map(str::to_string)
            .or_else(|| v.as_f64().map(|n| format!("{n}")))
    });
    let funding = obj.get("funding").and_then(Value::as_str).unwrap_or("");
    let spend_cap = obj.get("spendCapReached").and_then(Value::as_bool).unwrap_or(false);
    let overage_cap = obj.get("overageLimitReached").and_then(Value::as_bool).unwrap_or(false);

    let value = if unlimited {
        tr(lang, "Unlimited", "无限", "無限").to_string()
    } else if let Some(balance) = balance {
        format!("{balance} credits")
    } else if has_credits == Some(false) {
        tr(lang, "None available", "无可用额度", "無可用額度").to_string()
    } else {
        tr(lang, "Balance unavailable", "余额未知", "餘額未知").to_string()
    };
    let (status, color) = if spend_cap {
        (tr(lang, "Spend cap reached — credits cannot fund requests", "已达支出上限——额度无法抵扣请求", "已達支出上限——額度無法抵扣請求").to_string(), pal.amber)
    } else if overage_cap {
        (tr(lang, "Overage cap reached — credits cannot fund requests", "已达超额上限——额度无法抵扣请求", "已達超額上限——額度無法抵扣請求").to_string(), pal.amber)
    } else if funding == "blocked" {
        (tr(lang, "Credits cannot fund requests", "额度无法抵扣请求", "額度無法抵扣請求").to_string(), pal.red)
    } else if funding == "credits" {
        (tr(lang, "Paying requests with purchased credits", "正在使用已购额度抵扣请求", "正在使用已購額度抵扣請求").to_string(), pal.accent2)
    } else if funding == "included" {
        (tr(lang, "Included plan allowance active", "当前由套餐额度覆盖", "目前由方案額度涵蓋").to_string(), pal.muted)
    } else {
        (String::new(), pal.muted)
    };

    ui.add_space(7.0);
    egui::Frame::new()
        .fill(alpha(color, 10))
        .stroke(Stroke::new(1.0, alpha(color, 55)))
        .corner_radius(CornerRadius::same(9))
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.add(egui::Label::new(RichText::new(tr(lang, "Purchased credits", "已购额度", "已購額度")).size(11.4).color(pal.muted)));
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    ui.add(egui::Label::new(RichText::new(value).font(pal.mono(11.4)).color(if funding == "blocked" { pal.red } else { pal.text2 })));
                });
            });
            if !status.is_empty() {
                ui.add_space(2.0);
                ui.add(egui::Label::new(RichText::new(status).size(10.6).color(color)).wrap());
            }
        });
}

fn report_section(ui: &mut Ui, pal: &Palette, lang: Lang, usage: Option<&Value>, show_credits: bool) {
    let reports: Vec<Value> = usage
        .and_then(|u| u.get("reports"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if reports.is_empty() {
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(15))
            .inner_margin(Margin::same(16))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                empty_state(
                    ui,
                    Icon::Usage,
                    tr(lang, "No provider limits", "没有提供商额度报告", "沒有供應商額度報告"),
                    tr(lang, "omp returned no quota windows for the connected accounts.", "omp 没有为已连接账号返回额度窗口。", "omp 沒有為已連線帳號回傳額度視窗。"),
                );
            });
    }
    for rep in &reports {
        let title = rep
            .get("title")
            .or_else(|| rep.get("providerName"))
            .or_else(|| rep.get("name"))
            .or_else(|| rep.get("provider"))
            .and_then(Value::as_str)
            .unwrap_or("omp");
        let account = rep
            .get("account")
            .or_else(|| rep.get("email"))
            .or_else(|| rep.get("metadata").and_then(|m| m.get("email")))
            .and_then(Value::as_str)
            .unwrap_or("");
        let plan = rep
            .get("metadata")
            .and_then(|m| m.get("subscriptionPlan").or_else(|| m.get("planType")))
            .and_then(Value::as_str)
            .unwrap_or("");
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 238))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(16))
            .inner_margin(Margin::symmetric(18, 14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.spacing_mut().item_spacing.y = 4.0;
                ui.horizontal(|ui| {
                    ui.add(egui::Label::new(RichText::new(title).size(15.0).color(pal.text)));
                    if !plan.is_empty() {
                        badge(ui, plan, pal.accent2);
                    }
                    if !account.is_empty() {
                        badge(ui, account, pal.muted);
                    }
                });
                if show_credits {
                    if let Some(credits) = rep.get("credits") {
                        render_credits_row(ui, pal, lang, credits);
                    }
                }
                let mut items: Vec<Value> = Vec::new();
                for key in ["windows", "limits", "usage", "buckets", "windowsUsage", "quotas"] {
                    if let Some(arr) = rep.get(key).and_then(Value::as_array) {
                        items.extend(arr.iter().cloned());
                    }
                }
                if items.is_empty() {
                    ui.add_space(6.0);
                    let compact = pretty_json(rep, 800);
                    ui.add(egui::Label::new(RichText::new(compact).font(pal.mono(10.8)).color(pal.muted)).selectable(true));
                }
                for item in &items {
                    let info = parse_limit(item);
                    ui.add_space(8.0);
                    ui.horizontal(|ui| {
                        ui.add(egui::Label::new(RichText::new(&info.label).size(13.0).color(pal.text)));
                        if let Some(status) = info.status.as_deref() {
                            if status == "exhausted" || status == "rate-limited" {
                                badge(ui, tr(lang, "Limit reached", "已达上限", "已達上限"), pal.red);
                            } else if status == "warning" {
                                badge(ui, tr(lang, "Near limit", "接近上限", "接近上限"), pal.amber);
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if !info.detail.is_empty() {
                                ui.add(egui::Label::new(RichText::new(&info.detail).font(pal.mono(11.2)).color(if info.ratio >= 0.9 { pal.red } else { pal.text2 })));
                            }
                        });
                    });
                    ui.add_space(5.0);
                    let color = if info.ratio > 0.9 { pal.red } else if info.ratio > 0.7 { pal.amber } else { pal.accent };
                    widgets::progress_bar(ui, ui.available_width(), info.ratio, color);
                    if info.reset.is_some() || !info.notes.is_empty() {
                        ui.add_space(3.0);
                        ui.horizontal_wrapped(|ui| {
                            if let Some(reset) = &info.reset {
                                let label = if let Some(rest) = reset.strip_prefix("resets in ") {
                                    match lang {
                                        Lang::En => format!("resets in {rest}"),
                                        Lang::ZhCn => format!("{rest} 后重置"),
                                        Lang::ZhTw => format!("{rest} 後重設"),
                                    }
                                } else if reset == "resets now" {
                                    tr(lang, "resets now", "即将重置", "即將重設").to_string()
                                } else if let Some(rest) = reset.strip_prefix("resets ") {
                                    format!("{} {rest}", tr(lang, "resets", "重置", "重設"))
                                } else {
                                    reset.clone()
                                };
                                ui.add(egui::Label::new(RichText::new(label).size(10.2).color(pal.dim)));
                            }
                            for note in &info.notes {
                                ui.add(egui::Label::new(RichText::new(note).size(10.2).color(pal.dim)));
                            }
                        });
                    }
                }
                if let Some(notes) = rep.get("notes").and_then(Value::as_array) {
                    for note in notes.iter().filter_map(Value::as_str) {
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(note).size(10.8).color(pal.muted)));
                    }
                }
            });
        ui.add_space(10.0);
    }

    let unreported = usage
        .and_then(|u| u.get("accountsWithoutUsage"))
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !unreported.is_empty() {
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(14))
            .inner_margin(Margin::symmetric(18, 12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(tr(lang, "Accounts without usage data", "暂无用量数据的账号", "暫無用量資料的帳號")).size(12.2).color(pal.text2)));
                for a in &unreported {
                    let provider = a.get("provider").and_then(Value::as_str).unwrap_or("account");
                    let ident = a.get("email").or_else(|| a.get("accountId")).and_then(Value::as_str).unwrap_or("");
                    ui.add(egui::Label::new(RichText::new(if ident.is_empty() { provider.to_string() } else { format!("{provider} · {ident}") }).size(11.4).color(pal.muted)));
                }
            });
        ui.add_space(8.0);
    }
}

fn raw_json_block(ui: &mut Ui, pal: &Palette, lang: Lang, label: &str, value: &Value) {
    let text = pretty_json(value, 60000);
    ui.add_space(6.0);
    // `page_column` allocates its child with zero desired height; a nested ScrollArea therefore
    // inherits a zero available height unless we size and floor it explicitly here.
    let viewer_h = (ui.ctx().content_rect().height() * 0.58).clamp(300.0, 620.0);
    // Short payloads size to their own lines (and show no scrollbar); long payloads cap at viewer_h.
    let lines = text.lines().count().max(1) as f32;
    let box_h = (lines * 17.5 + 20.0).clamp(72.0, viewer_h);
    egui::CollapsingHeader::new(RichText::new(format!("{} JSON · {label}", tr(lang, "Raw", "原始", "原始"))).size(12.0).color(pal.text2))
        .id_salt(("raw", label))
        .show(ui, |ui| {
            egui::Frame::new()
                .fill(Color32::from_rgb(10, 9, 16))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(12))
                .show(ui, |ui| {
                    let w = ui.available_width().max(240.0);
                    ui.allocate_ui_with_layout(
                        Vec2::new(w, box_h),
                        egui::Layout::top_down(Align::Min),
                        |ui| {
                            ui.set_width(w);
                            ui.set_min_height(box_h);
                            ScrollArea::both()
                                .id_salt(("raw-scroll", label))
                                .max_height(box_h)
                                .min_scrolled_height(box_h)
                                .auto_shrink([false, false])
                                .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                                .show(ui, |ui| {
                                    ui.set_width(w);
                                    ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Extend);
                                    let job = crate::syntax::highlight(
                                        &text,
                                        SyntaxLang::Json,
                                        pal.mono(12.0),
                                        17.5,
                                        pal,
                                    );
                                    ui.add(egui::Label::new(job).selectable(true));
                                });
                        },
                    );
                });
        });
}

pub fn truncate(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}


#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn parses_opencode_go_nested_amount() {
        let item = json!({
            "id": "rolling-5h",
            "label": "5 Hour limit",
            "amount": {
                "used": 45,
                "usedFraction": 0.45,
                "remainingFraction": 0.55,
                "unit": "percent"
            },
            "status": "ok",
            "window": {"id": "5h", "label": "5 Hour", "resetsAt": 4102444800000u64}
        });
        let info = parse_limit(&item);
        assert_eq!(info.label, "5 Hour limit");
        assert!((info.ratio - 0.45).abs() < 1e-5);
        assert_eq!(info.detail, "45% used · 55% left");
        assert!(info.reset.unwrap().starts_with("resets in "));
    }

    #[test]
    fn exhausted_status_forces_full_bar() {
        let item = json!({"label": "Weekly limit", "amount": {"unit": "percent"}, "status": "exhausted"});
        let info = parse_limit(&item);
        assert_eq!(info.ratio, 1.0);
    }

    #[test]
    fn parses_flat_legacy_limit_fields() {
        let item = json!({"name": "5h", "used": 30, "limit": 120, "resetsAt": "2026-12-26T00:00:00Z"});
        let info = parse_limit(&item);
        assert_eq!(info.label, "5h");
        assert!((info.ratio - 0.25).abs() < 1e-5);
        assert_eq!(info.detail, "30.0 / 120.0 ");
    }
}
