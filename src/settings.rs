//! Settings surface: Nyx preferences, all omp settings (searchable, grouped), raw files, shortcuts.
use crate::app::{NyxApp, ToastKind, BgEvent};
use crate::backend::{self, EDITABLE_OMP_FILES};
use crate::config::pretty_path;
use crate::i18n::{tr, Lang};
use crate::theme::{alpha, Palette};
use crate::widgets::{
    self, badge, button, button_icon, empty_state, icon_button, kbd, paint_icon,
    switch, ButtonKind, Icon, UiPalette,
};
use crate::smooth_text::SmoothTextEdit as TextEdit;
use eframe::egui::{
    self, Align, Color32, CornerRadius, FontId, Key, Layout, Margin, Pos2, RichText, ScrollArea,
    Sense, Stroke, StrokeKind, Ui, Vec2,
};
use serde_json::Value;
use std::collections::{BTreeMap, HashMap, HashSet};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum SettingsTab {
    #[default]
    General,
    Omp,
    Files,
    Shortcuts,
    Updates,
}

impl SettingsTab {
    pub fn from_name(name: &str) -> Option<Self> {
        match name.to_ascii_lowercase().as_str() {
            "general" => Some(Self::General),
            "omp" => Some(Self::Omp),
            "files" | "config" => Some(Self::Files),
            "shortcuts" | "keys" => Some(Self::Shortcuts),
            "updates" | "update" => Some(Self::Updates),
            _ => None,
        }
    }
}

#[derive(Clone)]
pub struct OmpRow {
    pub key: String,
    pub group: String,
    pub ty: String,
    pub desc: String,
    pub value: Value,
    pub changed: bool,
    pub redacted: bool,
}

#[derive(Default)]
pub struct SettingsState {
    pub tab: SettingsTab,
    pub omp_all: BTreeMap<String, Value>,
    pub omp_global: BTreeMap<String, Value>,
    pub omp_enums: HashMap<String, Vec<String>>,
    pub omp_rows: Vec<OmpRow>,
    pub omp_loaded: bool,
    pub omp_loading: bool,
    pub omp_error: Option<String>,
    pub omp_query: String,
    pub omp_only_changed: bool,
    pub omp_open: HashSet<String>,
    pub omp_drafts: HashMap<String, String>,
    pub omp_saving: HashSet<String>,
    /// Keys whose JSON (array/record) value is expanded into the inline editor.
    pub omp_json_open: HashSet<String>,
    pub file_name: String,
    pub file_doc: Option<backend::FileDoc>,
    pub file_content: String,
    pub file_original: String,
    /// Bumped on every read so editor scroll/cursor state starts fresh for the loaded text.
    pub file_rev: u64,
    pub file_loading: bool,
    pub file_error: Option<String>,
    pub file_saving: bool,
    /// In-file search state for the raw omp config editor.
    pub file_search_open: bool,
    pub file_search_query: String,
    pub file_search_index: usize,
    pub file_search_focus: bool,
    pub file_search_scroll: bool,
    pub omp_update_busy: bool,
    pub omp_update_status: Option<String>,
    pub omp_update_error: bool,
    /// Generic `omp <args>` runner for CLI-only omp subcommands (worktree, gc, browser-relay, …).
    pub cli_args: String,
    pub cli_running: bool,
    pub cli_output: Option<String>,
    pub cli_error: Option<String>,
    /// True while the native folder picker is open for the speech model directory.
    pub model_dir_picking: bool,
    /// Persistent text buffer for the model-directory input (egui edits a buffer frame to frame).
    pub model_dir_draft: String,
    /// Whether that input currently owns keyboard focus.
    pub model_dir_has_focus: bool,
    /// Native folder picker state for the update temp directory.
    pub temp_dir_picking: bool,
    pub temp_dir_draft: String,
    pub temp_dir_has_focus: bool,
    /// Cached result of the OS proxy probe shown in the Updates tab.
    pub update_proxy_checked: bool,
    pub update_proxy_detected: Option<String>,
}

impl SettingsState {
    pub fn rebuild_rows(&mut self) {
        self.omp_rows.clear();
        for (key, meta) in &self.omp_all {
            let obj = meta.as_object();
            let ty = obj.and_then(|o| o.get("type")).and_then(Value::as_str).unwrap_or("string").to_string();
            let desc = obj.and_then(|o| o.get("description")).and_then(Value::as_str).unwrap_or("").to_string();
            let value = obj.and_then(|o| o.get("value")).cloned().unwrap_or(Value::Null);
            let redacted = obj.and_then(|o| o.get("redacted")).and_then(Value::as_bool).unwrap_or(false);
            let group = key.split_once('.').map(|(g, _)| g.to_string()).unwrap_or_else(|| "general".into());
            self.omp_rows.push(OmpRow {
                key: key.clone(),
                group,
                ty,
                desc,
                value,
                changed: self.omp_global.contains_key(key),
                redacted,
            });
        }
        self.omp_rows.sort_by(|a, b| {
            group_priority(&a.group)
                .cmp(&group_priority(&b.group))
                .then(a.group.cmp(&b.group))
                .then(a.key.cmp(&b.key))
        });
    }

    pub fn visible_rows(&self, lang: Lang) -> Vec<OmpRow> {
        let q = self.omp_query.trim().to_lowercase();
        self.omp_rows
            .iter()
            .filter(|r| {
                if self.omp_only_changed && !r.changed {
                    return false;
                }
                if q.is_empty() {
                    return true;
                }
                let value_str = match &r.value {
                    Value::String(s) => s.clone(),
                    Value::Null => String::new(),
                    v => v.to_string(),
                };
                let localized = crate::omp_i18n::desc(lang, &r.key, &r.desc);
                let group = crate::omp_i18n::group(lang, &r.group);
                format!("{} {} {} {} {} {}", r.key, r.desc, localized, group, r.ty, value_str)
                    .to_lowercase()
                    .contains(&q)
            })
            .cloned()
            .collect()
    }
}

fn group_priority(group: &str) -> usize {
    match group {
        "general" => 0,
        "tools" => 1,
        "models" | "modelRoles" => 2,
        "ui" => 3,
        "compaction" => 4,
        "providers" => 5,
        "tui" => 20,
        _ => 10,
    }
}

fn display_omp_version(version: Option<&str>) -> String {
    version
        .map(|v| v.strip_prefix("omp/").unwrap_or(v).to_string())
        .filter(|v| !v.is_empty())
        .unwrap_or_else(|| "—".into())
}

/// Warning shown instead of omp's self-updater when Homebrew owns the omp binary.
fn homebrew_omp_notice(ui: &mut Ui, pal: &Palette, lang: Lang) {
    egui::Frame::new()
        .fill(alpha(pal.amber, 20))
        .stroke(Stroke::new(1.0, alpha(pal.amber, 110)))
        .corner_radius(CornerRadius::same(10))
        .inner_margin(Margin::symmetric(11, 9))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.add(
                egui::Label::new(
                    RichText::new(tr(
                        lang,
                        "This omp was installed with Homebrew. Run `brew update` to refresh sources, then `brew upgrade omp`; do not run `omp update`.",
                        "检测到通过 Homebrew 安装的 omp。请使用 `brew update` 更新源，然后用 `brew upgrade omp` 更新 omp，切勿使用 `omp update`。",
                        "偵測到透過 Homebrew 安裝的 omp。請使用 `brew update` 更新來源，然後用 `brew upgrade omp` 更新 omp，切勿使用 `omp update`。",
                    ))
                    .size(11.6)
                    .color(pal.amber),
                )
                .wrap(),
            );
        });
}

pub fn value_to_input(v: &Value, ty: &str) -> String {
    match v {
        Value::Null => String::new(),
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        other if ty == "array" || ty == "record" => other.to_string(),
        other => other.to_string(),
    }
}

fn parsed_bool(v: &Value) -> bool {
    match v {
        Value::Bool(b) => *b,
        Value::String(s) => s == "true",
        Value::Number(n) => n.as_f64().unwrap_or(0.0) != 0.0,
        _ => false,
    }
}

impl NyxApp {
    /// Open the native folder picker for the speech-model directory.
    pub fn pick_model_dir(&mut self, ctx: &egui::Context) {
        if self.settings.model_dir_picking {
            return;
        }
        self.settings.model_dir_picking = true;
        let start = crate::model_store::resolve_model_dir(&self.cfg.model_dir);
        let start = if start.is_dir() { start } else { self.home.clone() };
        let title = tr(self.lang, "Choose speech model directory", "选择语音模型目录", "選擇語音模型目錄").to_string();
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .set_directory(start)
                .pick_folder();
            let _ = tx.send(BgEvent::ModelDirPicked(picked));
            repaint.request_repaint();
        });
    }

    /// Open the native folder picker for the update temp directory.
    pub fn pick_temp_dir(&mut self, ctx: &egui::Context) {
        if self.settings.temp_dir_picking {
            return;
        }
        self.settings.temp_dir_picking = true;
        let start = crate::config::resolve_temp_dir(&self.cfg.temp_dir);
        let start = if start.is_dir() { start } else { self.home.clone() };
        let title = tr(self.lang, "Choose update temp directory", "选择更新临时目录", "選擇更新暫存目錄").to_string();
        let tx = self.bg_tx.clone();
        let repaint = ctx.clone();
        std::thread::spawn(move || {
            let picked = rfd::FileDialog::new()
                .set_title(title)
                .set_directory(start)
                .pick_folder();
            let _ = tx.send(BgEvent::TempDirPicked(picked));
            repaint.request_repaint();
        });
    }

    /// Persist a new update temp directory.
    pub fn set_temp_dir(&mut self, raw: String) {
        let raw = raw.trim().to_string();
        let resolved = crate::config::resolve_temp_dir(&raw);
        if let Err(e) = std::fs::create_dir_all(&resolved) {
            self.toast(
                format!(
                    "{}: {e}",
                    tr(self.lang, "Temporary directory", "临时目录", "暫存目錄")
                ),
                ToastKind::Error,
            );
            return;
        }
        if self.cfg.temp_dir != raw {
            self.cfg.temp_dir = raw;
            self.save_cfg();
        }
        self.settings.temp_dir_draft = self.cfg.temp_dir.clone();
        self.settings.temp_dir_has_focus = false;
        self.toast(
            format!(
                "{}: {}",
                tr(self.lang, "Temporary directory", "临时目录", "暫存目錄"),
                crate::model_store::display_path(&resolved)
            ),
            ToastKind::Success,
        );
    }

    /// Apply a new speech-model directory, migrate existing files, and persist the setting.
    pub fn set_model_dir(&mut self, ctx: &egui::Context, raw: String) {
        if self.dictation.model_setup_active || self.dictation.active || self.dictation.transcribing {
            self.toast(
                tr(self.lang, "Finish dictation before changing the model directory", "请先结束语音输入再修改模型目录", "請先結束語音輸入再修改模型目錄"),
                ToastKind::Warning,
            );
            return;
        }
        let raw = raw.trim().to_string();
        let resolved = crate::model_store::resolve_model_dir(&raw);
        if let Err(e) = crate::model_store::ensure_links(&self.agent_dir, &resolved) {
            self.toast(
                format!("{}: {e}", tr(self.lang, "Speech model directory", "语音模型目录", "語音模型目錄")),
                ToastKind::Error,
            );
            return;
        }
        if self.cfg.model_dir != raw {
            self.cfg.model_dir = raw;
            self.save_cfg();
        }
        self.settings.model_dir_draft = self.cfg.model_dir.clone();
        self.settings.model_dir_has_focus = false;
        self.dictation.model_path = crate::model_store::display_path(&resolved);
        self.toast(
            format!(
                "{}: {}",
                tr(self.lang, "Speech models", "语音模型", "語音模型"),
                crate::model_store::display_path(&resolved)
            ),
            ToastKind::Success,
        );
        ctx.request_repaint();
    }

    pub(crate) fn render_settings_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if self.settings.file_name.is_empty() {
            self.settings.file_name = "config.yml".into();
        }
        ui.add_space(22.0);
        // Header + tabs share a column.
        let avail = (ui.available_width() - 48.0).max(320.0);
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(
                Vec2::new(avail.min(1080.0), 0.0),
                egui::Layout::top_down(Align::Min),
                |ui| {
                    ui.set_width(avail.min(1080.0));
                    // Constrain the header to the column so narrow windows wrap the description
                    // instead of letting a fixed 780px measure run past the right edge.
                    ui.vertical(|ui| {
                        ui.set_max_width(avail.min(1080.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Settings", "设置", "設定")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(
                            ui,
                            tr(lang, "Preferences live in ~/.nyx/config.json. omp keeps its own settings in ~/.omp/agent, untouched until you edit them.", "客户端偏好保存在 ~/.nyx/config.json；omp 的设置独立保存在 ~/.omp/agent，只有你修改时才会改变。", "用戶端偏好儲存在 ~/.nyx/config.json；omp 的設定獨立儲存在 ~/.omp/agent，只有你修改時才會改變。"),
                            13.2,
                            pal.muted,
                            780.0,
                        );
                    });
                    ui.add_space(18.0);
                    ui.horizontal(|ui| {
                        for (tab, en, cn, tw) in [
                            (SettingsTab::General, "General", "通用", "一般"),
                            (SettingsTab::Omp, "omp settings", "omp 设置", "omp 設定"),
                            (SettingsTab::Files, "Config files", "配置文件", "設定檔案"),
                            (SettingsTab::Shortcuts, "Shortcuts", "快捷键", "快速鍵"),
                            (SettingsTab::Updates, "Updates", "更新", "更新"),
                        ] {
                            let active = self.settings.tab == tab;
                            if tab_button(ui, &pal, tr(lang, en, cn, tw), active).clicked() {
                                self.settings.tab = tab;
                                self.on_view_enter(ctx);
                            }
                        }
                    });
                    ui.add_space(14.0);
                },
            );
        });

        match self.settings.tab {
            SettingsTab::General => self.render_general_tab(ui, ctx),
            SettingsTab::Omp => self.render_omp_tab(ui, ctx),
            SettingsTab::Files => self.render_files_tab(ui, ctx, lang),
            SettingsTab::Shortcuts => self.render_shortcuts_tab(ui, lang),
            SettingsTab::Updates => self.render_updates_tab(ui, ctx),
        }
    }

    fn render_general_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        let avail = (ui.available_width() - 48.0).max(320.0);
        ScrollArea::vertical().id_salt("settings-general").auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(avail.min(1080.0), 0.0), egui::Layout::top_down(Align::Min), |ui| {
                    ui.set_width(avail.min(1080.0));
                    ui.add_space(4.0);

                    settings_card(ui, &pal, tr(lang, "Language", "语言", "語言"), tr(lang, "Interface language. English is the default.", "界面语言，默认英文。", "介面語言，預設英文。"), |ui| {
                        ui.horizontal(|ui| {
                            for l in [Lang::En, Lang::ZhCn, Lang::ZhTw] {
                                let active = self.lang == l;
                                if segment_button(ui, &pal, l.native_name(), active).clicked() {
                                    self.set_language(l);
                                }
                            }
                        });
                    });

                    settings_card(ui, &pal, tr(lang, "Appearance", "外观", "外觀"), tr(lang, "Black ground, white type, one violet light. Everything applies live.", "以黑色为底、白色文字与紫色高亮，所有更改即时生效。", "以黑色為底、白色文字與紫色高亮，所有變更即時生效。"), |ui| {
                        setting_line(ui, &pal, tr(lang, "Accent", "强调色", "強調色"), tr(lang, "Controls highlights, active states and the glow.", "控制高亮、选中态与背景光晕。", "控制高亮、選取狀態與背景光暈。"), |ui| {
                            for (id, label) in [("violet", tr(lang, "Violet", "紫罗兰", "紫羅蘭")), ("orchid", tr(lang, "Orchid", "兰花紫", "蘭花紫")), ("plasma", tr(lang, "Plasma", "等离子", "電漿"))] {
                                let color = Palette::new(id, &self.cfg.background).accent;
                                if swatch(ui, &pal, color, label, self.cfg.accent == id).clicked() {
                                    self.cfg.accent = id.to_string();
                                    self.save_cfg();
                                }
                            }
                        });
                        setting_line(ui, &pal, tr(lang, "Background", "背景", "背景"), tr(lang, "Constellation draws a quiet star map; Aurora blends drifting colour fields.", "星图绘制安静的星座；极光混合流动的色彩光场。", "星圖繪製安靜的星座；極光混合流動的色彩光場。"), |ui| {
                            for (id, en, cn, tw) in [("constellation", "Constellation", "星图", "星圖"), ("aurora", "Aurora", "极光", "極光"), ("plain", "Plain", "纯黑", "純黑")] {
                                if segment_button(ui, &pal, tr(lang, en, cn, tw), self.cfg.background == id).clicked() {
                                    self.cfg.background = id.to_string();
                                    self.save_cfg();
                                }
                            }
                        });
                        setting_line(ui, &pal, tr(lang, "Motion", "动态效果", "動態效果"), tr(lang, "Animate the background, streaming indicators and caret. Reducing motion freezes the scene.", "开启动画、流式指示与光标缓动。减少动态效果会冻结背景。", "開啟動畫、串流指示與游標緩動。減少動態效果會凍結背景。"), |ui| {
                            ui.vertical(|ui| {
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let mut motion = self.cfg.bg_motion;
                                    if switch(ui, &mut motion, true).changed() {
                                        self.cfg.bg_motion = motion;
                                        self.save_cfg();
                                    }
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Background animation", "背景动画", "背景動畫")).size(11.2).color(pal.muted)));
                                });
                                ui.add_space(4.0);
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    let mut reduce = self.cfg.reduce_motion;
                                    if switch(ui, &mut reduce, true).changed() {
                                        self.cfg.reduce_motion = reduce;
                                        self.save_cfg();
                                    }
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Reduce motion", "减少动态效果", "減少動態效果")).size(11.2).color(pal.muted)));
                                });
                            });
                        });
                        setting_line(ui, &pal, tr(lang, "Type scale", "字号", "字級"), tr(lang, "Scale interface text from 85% to 125%.", "在 85% 到 125% 之间缩放界面文字。", "在 85% 到 125% 之間縮放介面文字。"), |ui| {
                            let mut scale = (self.cfg.font_scale * 100.0).round();
                            let resp = ui.add(egui::Slider::new(&mut scale, 85.0..=125.0).show_value(true).custom_formatter(|v, _| format!("{v:.0}%")));
                            if resp.changed() {
                                self.cfg.font_scale = scale / 100.0;
                                self.save_cfg();
                            }
                        });
                        setting_line(ui, &pal, tr(lang, "Density", "密度", "密度"), tr(lang, "Compact trims spacing for smaller windows.", "紧凑模式减少间距，适合较小窗口。", "緊湊模式減少間距，適合較小視窗。"), |ui| {
                            for (id, en, cn, tw) in [("comfortable", "Comfortable", "舒适", "舒適"), ("compact", "Compact", "紧凑", "緊湊")] {
                                if segment_button(ui, &pal, tr(lang, en, cn, tw), self.cfg.density == id).clicked() {
                                    self.cfg.density = id.to_string();
                                    self.save_cfg();
                                }
                            }
                        });
                    });

                    settings_card(ui, &pal, tr(lang, "Window", "窗口", "視窗"), tr(lang, "How the main window opens on the next launch.", "控制下次启动时主窗口的打开方式。", "控制下次啟動時主視窗的開啟方式。"), |ui| {
                        setting_line(
                            ui,
                            &pal,
                            tr(lang, "Remember size and position", "记录窗口大小和位置", "記住視窗大小與位置"),
                            tr(
                                lang,
                                "Restore the last normal window bounds and maximized state. Stored in ~/.nyx/config.json; --size overrides the restored size.",
                                "启动时恢复上次普通窗口的大小、位置与最大化状态，保存在 ~/.nyx/config.json；--size 会覆盖恢复的大小。",
                                "啟動時還原上次一般視窗的大小、位置與最大化狀態，儲存在 ~/.nyx/config.json；--size 會覆寫還原的大小。",
                            ),
                            |ui| {
                                let mut remember = self.cfg.remember_window;
                                if switch(ui, &mut remember, true).changed() {
                                    self.set_remember_window(remember);
                                }
                            },
                        );
                    });

                    settings_card(ui, &pal, tr(lang, "Conversation", "对话", "對話"), tr(lang, "How the composer sends, queues and renders omp's transcript.", "控制输入框的发送、排队方式以及对话记录的显示。", "控制輸入框的傳送、排隊方式以及對話記錄的顯示。"), |ui| {
                        setting_line(ui, &pal, tr(lang, "Send key", "发送快捷键", "傳送快速鍵"), tr(lang, "Enter sends; Shift+Enter always inserts a newline.", "Enter 发送；Shift+Enter 始终换行。", "Enter 傳送；Shift+Enter 始終換行。"), |ui| {
                            for (id, label) in [("enter", "Enter"), ("mod-enter", "Ctrl+Enter")] {
                                if segment_button(ui, &pal, label, self.cfg.send_key == id).clicked() {
                                    self.cfg.send_key = id.to_string();
                                    self.save_cfg();
                                }
                            }
                        });
                        setting_line(ui, &pal, tr(lang, "While omp is busy", "omp 忙碌时", "omp 忙碌時"), tr(lang, "Steer interrupts the current plan at the next step; Follow up waits for the turn to finish.", "引导会在下一步插入当前计划；后续会等待当前回合结束。", "引導會在下一步插入目前計畫；後續會等待目前回合結束。"), |ui| {
                            for (id, en, cn, tw) in [("steer", "Steer", "引导", "引導"), ("follow-up", "Follow up", "后续", "後續")] {
                                if segment_button(ui, &pal, tr(lang, en, cn, tw), self.cfg.queue_mode == id).clicked() {
                                    self.cfg.queue_mode = id.to_string();
                                    self.save_cfg();
                                }
                            }
                        });
                        for (field, en, cn, tw, desc_en, desc_cn, desc_tw) in [
                            (ToggleField::ShowThinking, "Show thinking blocks", "显示思考过程", "顯示思考過程", "Render collapsible reasoning cards when the model exposes them.", "当模型返回思考内容时，显示可折叠的思考卡片。", "當模型回傳思考內容時，顯示可摺疊的思考卡片。"),
                            (ToggleField::Welcome, "Welcome screen", "欢迎页", "歡迎頁", "Show the hero and starter prompts in an empty session.", "在空会话中显示欢迎页与示例提示词。", "在空白工作階段中顯示歡迎頁與範例提示詞。"),
                        ] {
                            setting_line(ui, &pal, tr(lang, en, cn, tw), tr(lang, desc_en, desc_cn, desc_tw), |ui| {
                                let mut v = self.toggle_value(field);
                                if switch(ui, &mut v, true).changed() {
                                    self.set_toggle(field, v);
                                }
                            });
                        }
                        setting_line(
                            ui,
                            &pal,
                            tr(lang, "Expand tool calls by default", "默认展开工具调用", "預設展開工具呼叫"),
                            tr(
                                lang,
                                "Open tool cards automatically so their approval, input and output logs are visible. Stored as expandTools in ~/.nyx/config.json.",
                                "自动展开工具卡片，直接显示批准、输入与输出日志。对应 ~/.nyx/config.json 中的 expandTools。",
                                "自動展開工具卡片，直接顯示核准、輸入與輸出紀錄。對應 ~/.nyx/config.json 中的 expandTools。",
                            ),
                            |ui| {
                                let mut v = self.cfg.expand_tools;
                                if switch(ui, &mut v, true).changed() {
                                    self.cfg.expand_tools = v;
                                    self.save_cfg();
                                }
                            },
                        );
                    });

                    if self.omp_supports_config("stt.enabled") {
                        if !self.settings.model_dir_has_focus
                            && self.settings.model_dir_draft != self.cfg.model_dir
                        {
                            self.settings.model_dir_draft = self.cfg.model_dir.clone();
                        }
                        let resolved_model_dir = crate::model_store::resolve_model_dir(&self.cfg.model_dir);
                        let mut apply_model_dir: Option<String> = None;
                        let mut browse_model_dir = false;
                        settings_card(
                            ui,
                            &pal,
                            tr(lang, "Speech models", "语音模型", "語音模型"),
                            tr(
                                lang,
                                "Speech models and speech runtime are stored in a Nyx-managed folder. The default is ~/.nyx/models; changing it moves existing files and applies to the next dictation.",
                                "语音模型与语音运行时会保存在 Nyx 管理的目录中，默认是 ~/.nyx/models。修改目录会迁移现有文件，并在下一次语音输入时生效。",
                                "語音模型與語音執行時期會儲存在 Nyx 管理的目錄中，預設是 ~/.nyx/models。修改目錄會遷移現有檔案，並在下一次語音輸入時生效。",
                            ),
                            |ui| {
                                ui.horizontal(|ui| {
                                    let field_w = (ui.available_width() - 190.0).clamp(180.0, 430.0);
                                    let mut lost_focus = false;
                                    let mut has_focus = self.settings.model_dir_has_focus;
                                    egui::Frame::new()
                                        .fill(Color32::from_rgb(10, 9, 16))
                                        .stroke(Stroke::new(1.0, pal.line))
                                        .corner_radius(CornerRadius::same(10))
                                        .inner_margin(Margin::symmetric(10, 6))
                                        .show(ui, |ui| {
                                            ui.set_width(field_w);
                                            let resp = ui.add(
                                                TextEdit::singleline(&mut self.settings.model_dir_draft)
                                                    .frame(egui::Frame::NONE)
                                                    .desired_width((field_w - 20.0).max(100.0))
                                                    .hint_text(RichText::new(tr(lang, "Default: ~/.nyx/models", "默认：~/.nyx/models", "預設：~/.nyx/models")).color(pal.dim))
                                                    .text_color(pal.text),
                                            );
                                            let enter = resp.has_focus()
                                                && ui.input(|i| i.key_pressed(Key::Enter));
                                            lost_focus = resp.lost_focus() || enter;
                                            has_focus = resp.has_focus() && !enter;
                                            if enter {
                                                resp.surrender_focus();
                                            }
                                        });
                                    self.settings.model_dir_has_focus = has_focus;
                                    if button(
                                        ui,
                                        if self.settings.model_dir_picking {
                                            tr(lang, "Choosing…", "选择中…", "選擇中…")
                                        } else {
                                            tr(lang, "Browse…", "浏览…", "瀏覽…")
                                        },
                                        ButtonKind::Secondary,
                                        !self.settings.model_dir_picking,
                                    )
                                    .clicked()
                                    {
                                        browse_model_dir = true;
                                    }
                                    if button(
                                        ui,
                                        tr(lang, "Reset", "重置", "重設"),
                                        ButtonKind::Ghost,
                                        !self.cfg.model_dir.trim().is_empty(),
                                    )
                                    .clicked()
                                    {
                                        apply_model_dir = Some(String::new());
                                    }
                                    if lost_focus
                                        && apply_model_dir.is_none()
                                        && !browse_model_dir
                                        && self.settings.model_dir_draft.trim() != self.cfg.model_dir.trim()
                                    {
                                        apply_model_dir = Some(self.settings.model_dir_draft.clone());
                                    }
                                });
                                ui.add_space(5.0);
                                ui.horizontal_wrapped(|ui| {
                                    ui.add(egui::Label::new(
                                        RichText::new(tr(lang, "Current folder:", "当前目录：", "目前目錄："))
                                            .size(10.8)
                                            .color(pal.muted),
                                    ));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(crate::model_store::display_path(&resolved_model_dir))
                                                .font(pal.mono(10.8))
                                                .color(pal.text2),
                                        )
                                        .selectable(true),
                                    );
                                });
                            },
                        );
                        if let Some(raw) = apply_model_dir {
                            self.set_model_dir(ctx, raw);
                        }
                        if browse_model_dir {
                            self.pick_model_dir(ctx);
                        }
                    }

                    let homebrew_omp = crate::config::is_homebrew_omp(&self.omp);
                    settings_card(ui, &pal, tr(lang, "omp integration", "omp 集成", "omp 整合"), tr(lang, "Nyx launches the real omp RPC worker found here. Leave empty to auto-detect.", "Nyx 会启动此处解析到的真实 omp RPC 工作进程。留空则自动检测。", "Nyx 會啟動此處解析到的真實 omp RPC 工作程序。留空則自動偵測。"), |ui| {
                        let mut path_input = self.cfg.omp_path.clone();
                        ui.horizontal(|ui| {
                            let field_w = (ui.available_width() - 96.0).clamp(180.0, 430.0);
                            egui::Frame::new()
                                .fill(Color32::from_rgb(10, 9, 16))
                                .stroke(Stroke::new(1.0, pal.line))
                                .corner_radius(CornerRadius::same(10))
                                .inner_margin(Margin::symmetric(10, 6))
                                .show(ui, |ui| {
                                    ui.set_width(field_w);
                                    ui.add(TextEdit::singleline(&mut path_input).frame(egui::Frame::NONE).desired_width((field_w - 20.0).max(100.0)).hint_text(RichText::new(tr(lang, "Auto-detect (omp on PATH)", "自动检测（PATH 中的 omp）", "自動偵測（PATH 中的 omp）")).color(pal.dim)).text_color(pal.text));
                                });
                            if button(ui, tr(lang, "Apply", "应用", "套用"), ButtonKind::Primary, true).clicked() {
                                self.cfg.omp_path = path_input.trim().to_string();
                                self.save_cfg();
                                let home = self.home.clone();
                                let cfg_path = self.cfg.omp_path.clone();
                                let tx = self.bg_tx.clone();
                                let ctx2 = ctx.clone();
                                std::thread::spawn(move || {
                                    let (omp, agent_dir, version) = backend::omp_binary_info(&cfg_path, &home);
                                    let _ = tx.send(BgEvent::OmpPath { omp, agent_dir, version });
                                    ctx2.request_repaint();
                                });
                            }
                        });
                        ui.add_space(8.0);
                        egui::Frame::new()
                            .fill(alpha(pal.surface2, 150))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(12, 9))
                            .show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                for (label, value) in [
                                    (tr(lang, "binary", "可执行文件", "可執行檔"), self.omp.clone()),
                                    (
                                        tr(lang, "version", "版本", "版本"),
                                        self.omp_version
                                            .as_deref()
                                            .map(|v| display_omp_version(Some(v)))
                                            .unwrap_or_else(|| tr(lang, "not found", "未找到", "未找到").into()),
                                    ),
                                    (tr(lang, "agent dir", "配置目录", "設定目錄"), pretty_path(&self.agent_dir)),
                                    (tr(lang, "preferences", "客户端偏好", "用戶端偏好"), pretty_path(&crate::config::nyx_config_path())),
                                ] {
                                    ui.horizontal(|ui| {
                                        ui.add(egui::Label::new(RichText::new(label).size(11.2).color(pal.muted)));
                                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                            ui.add(egui::Label::new(RichText::new(value).font(pal.mono(10.8)).color(pal.text2)).selectable(true));
                                        });
                                    });
                                }
                                ui.add_space(8.0);
                                ui.horizontal(|ui| {
                                    if button(
                                        ui,
                                        tr(lang, "Check omp update", "检查 omp 更新", "檢查 omp 更新"),
                                        ButtonKind::Secondary,
                                        !self.settings.omp_update_busy && !homebrew_omp,
                                    )
                                    .clicked()
                                    {
                                        self.settings.omp_update_busy = true;
                                        self.settings.omp_update_status = None;
                                        self.settings.omp_update_error = false;
                                        self.spawn_cli_text(ctx, "omp_update_check", vec!["update".into(), "--check".into()], 40);
                                    }
                                    if button(
                                        ui,
                                        tr(lang, "Update omp", "更新 omp", "更新 omp"),
                                        ButtonKind::Primary,
                                        !self.settings.omp_update_busy && !homebrew_omp,
                                    )
                                    .clicked()
                                    {
                                        self.settings.omp_update_busy = true;
                                        self.settings.omp_update_status = None;
                                        self.settings.omp_update_error = false;
                                        self.spawn_cli_text(ctx, "omp_update_install", vec!["update".into()], 600);
                                    }
                                    if self.settings.omp_update_busy {
                                        widgets::spinner(ui, 14.0);
                                    }
                                });
                                if homebrew_omp {
                                    ui.add_space(8.0);
                                    homebrew_omp_notice(ui, &pal, lang);
                                } else if let Some(status) = self.settings.omp_update_status.clone() {
                                    ui.add_space(4.0);
                                    let color = if self.settings.omp_update_error { pal.red } else { pal.text2 };
                                    ui.add(egui::Label::new(RichText::new(status).size(11.0).color(color)).wrap());
                                }
                            });
                    });
                    settings_card(
                        ui,
                        &pal,
                        tr(lang, "omp command line", "omp 命令行", "omp 命令列"),
                        tr(
                            lang,
                            "Run any non-interactive omp subcommand directly through Nyx (for example `worktree list --json`, `gc --json`, `browser-relay install`, `setup speech --check`). Interactive TUIs such as `omp git` and `omp shell` still need a terminal.",
                            "通过 Nyx 直接运行任意非交互式 omp 子命令（例如 `worktree list --json`、`gc --json`、`browser-relay install`、`setup speech --check`）。`omp git`、`omp shell` 等交互式 TUI 仍需要终端。",
                            "透過 Nyx 直接執行任意非互動式 omp 子命令（例如 `worktree list --json`、`gc --json`、`browser-relay install`、`setup speech --check`）。`omp git`、`omp shell` 等互動式 TUI 仍需要終端機。",
                        ),
                        |ui| {
                            ui.horizontal(|ui| {
                                let field_w = (ui.available_width() - 110.0).clamp(180.0, 520.0);
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(10, 9, 16))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(field_w);
                                        ui.add(
                                            TextEdit::singleline(&mut self.settings.cli_args)
                                                .frame(egui::Frame::NONE)
                                                .desired_width((field_w - 20.0).max(80.0))
                                                .font(pal.mono(12.0))
                                                .hint_text(RichText::new(tr(lang, "arguments, e.g. worktree list --json", "参数，例如 worktree list --json", "參數，例如 worktree list --json")).color(pal.dim))
                                                .text_color(pal.text),
                                        );
                                    });
                                if button(
                                    ui,
                                    if self.settings.cli_running {
                                        tr(lang, "Running…", "运行中…", "執行中…")
                                    } else {
                                        tr(lang, "Run", "运行", "執行")
                                    },
                                    ButtonKind::Primary,
                                    !self.settings.cli_running && !self.settings.cli_args.trim().is_empty(),
                                )
                                .clicked()
                                {
                                    match split_cli_args(&self.settings.cli_args) {
                                        Ok(argv) => {
                                            self.settings.cli_running = true;
                                            self.settings.cli_output = None;
                                            self.settings.cli_error = None;
                                            self.spawn_cli_text(ctx, "cli_runner", argv, 120);
                                        }
                                        Err(e) => self.settings.cli_error = Some(e),
                                    }
                                }
                                if self.settings.cli_running {
                                    widgets::spinner(ui, 14.0);
                                }
                            });
                            if let Some(err) = self.settings.cli_error.clone() {
                                ui.add_space(5.0);
                                ui.add(egui::Label::new(RichText::new(err).size(11.6).color(pal.red)));
                            }
                            if let Some(out) = self.settings.cli_output.clone() {
                                ui.add_space(6.0);
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(10, 9, 16))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::same(10))
                                    .show(ui, |ui| {
                                        ui.set_width(ui.available_width());
                                        let shown = if out.trim().is_empty() {
                                            tr(lang, "(no output)", "（无输出）", "（無輸出）").to_string()
                                        } else {
                                            out
                                        };
                                        ScrollArea::both()
                                            .id_salt("omp-cli-output")
                                            .max_height(260.0)
                                            .auto_shrink([false, false])
                                            .show(ui, |ui| {
                                                ui.add(
                                                    egui::Label::new(RichText::new(shown).font(pal.mono(11.0)).color(pal.text2))
                                                        .selectable(true)
                                                        .wrap_mode(egui::TextWrapMode::Extend),
                                                );
                                            });
                                    });
                            }
                        },
                    );
                    settings_card(ui, &pal, tr(lang, "Desktop integration", "桌面集成", "桌面整合"), tr(lang, "System tray keeps Nyx reachable from the taskbar/menu bar. Closing the window hides it there.", "系统托盘让 Nyx 常驻任务栏/菜单栏；关闭窗口时会隐藏到托盘。", "系統匣讓 Nyx 常駐工作列/選單列；關閉視窗時會隱藏到系統匣。"), |ui| {
                        setting_line(ui, &pal, tr(lang, "System tray icon", "系统托盘图标", "系統匣圖示"), tr(lang, "Show the tray icon and hide to tray on close.", "显示托盘图标，关闭时隐藏到托盘。", "顯示系統匣圖示，關閉時隱藏至系統匣。"), |ui| {
                            let mut on = self.cfg.tray;
                            if switch(ui, &mut on, true).changed() {
                                self.set_tray_enabled(ctx, on);
                            }
                        });
                        if let Some(err) = self.tray_error.clone() {
                            ui.add(egui::Label::new(RichText::new(format!("Tray: {err}")).size(11.4).color(pal.red)));
                        }
                    });
                    ui.add_space(8.0);
                    ui.vertical_centered(|ui| {
                        ui.add(egui::Label::new(RichText::new(format!("Nyx v{} · omp {} · {} / {}", env!("CARGO_PKG_VERSION"), display_omp_version(self.omp_version.as_deref()), std::env::consts::OS, std::env::consts::ARCH)).font(pal.mono(10.5)).color(pal.dim)));
                    });
                    ui.add_space(24.0);
                });
            });
        });
    }

    fn render_updates_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        let avail = (ui.available_width() - 48.0).max(320.0);
        let homebrew_omp = crate::config::is_homebrew_omp(&self.omp);
        let mut check = false;
        let mut download = false;
        let mut install = false;
        let mut open_release = false;
        let mut switch_channel: Option<String> = None;
        let mut omp_check = false;
        let mut omp_update = false;
        let mut apply_temp_dir: Option<String> = None;
        let mut browse_temp_dir = false;
        let mut detect_proxy = false;
        let mut save_proxy = false;
        if !self.settings.update_proxy_checked {
            self.settings.update_proxy_detected = crate::update::detect_system_proxy();
            self.settings.update_proxy_checked = true;
        }
        if !self.settings.temp_dir_has_focus && self.settings.temp_dir_draft != self.cfg.temp_dir {
            self.settings.temp_dir_draft = self.cfg.temp_dir.clone();
        }
        ScrollArea::vertical().id_salt("settings-updates").auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(avail.min(1080.0), 0.0), egui::Layout::top_down(Align::Min), |ui| {
                    ui.set_width(avail.min(1080.0));
                    ui.add_space(4.0);
                    settings_card(
                        ui,
                        &pal,
                        tr(lang, "Nyx updates", "Nyx 更新", "Nyx 更新"),
                        tr(
                            lang,
                            "Updates come from GitHub Releases. Stable installs stable releases only; Testing also offers alpha and beta pre-releases. Downloads use curl and install when ready.",
                            "更新来自 GitHub Releases。稳定通道只安装正式版；测试通道还会接收 alpha 与 beta 预发布版。下载使用 curl，下载完成后自动安装并重启。",
                            "更新來自 GitHub Releases。穩定通道只安裝正式版；測試通道還會接收 alpha 與 beta 預發佈版。下載使用 curl，下載完成後自動安裝並重新啟動。",
                        ),
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(RichText::new(format!("Nyx v{}", self.update.current)).font(pal.display(20.0)).color(pal.text)));
                                    ui.add(egui::Label::new(RichText::new(format!("{} / {} · omp {}", std::env::consts::OS, std::env::consts::ARCH, display_omp_version(self.omp_version.as_deref()))).font(pal.mono(10.8)).color(pal.muted)));
                                });
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if button(ui, tr(lang, "Check for updates", "检查更新", "檢查更新"), ButtonKind::Primary, !self.update.checking).clicked() {
                                        check = true;
                                    }
                                    if self.update.checked && !self.update.checking {
                                        ui.add(egui::Label::new(RichText::new(if self.update.update_available() {
                                            tr(lang, "Update available", "有可用更新", "有可用更新")
                                        } else {
                                            tr(lang, "Checked", "已检查", "已檢查")
                                        }).size(11.4).color(if self.update.update_available() { pal.accent2 } else { pal.muted })));
                                    }
                                });
                            });
                            ui.add_space(10.0);
                            if self.update.checking {
                                ui.horizontal(|ui| {
                                    widgets::spinner(ui, 15.0);
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Contacting GitHub releases…", "正在连接 GitHub Releases…", "正在連線 GitHub Releases…")).size(12.0).color(pal.muted)));
                                });
                            }
                            if let Some(err) = self.update.error.clone() {
                                ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
                                ui.add_space(6.0);
                            }
                            if let Some(release) = self.update.latest.clone() {
                                let newer = crate::update::is_newer(&release.version, &self.update.current);
                                if newer {
                                    ui.horizontal_wrapped(|ui| {
                                        let release_label = if release.tag.trim_start_matches(['v', 'V']) == release.version {
                                            format!("v{}", release.version)
                                        } else {
                                            format!("v{} · {}", release.version, release.tag)
                                        };
                                        ui.add(egui::Label::new(RichText::new(release_label).font(pal.display(18.0)).color(pal.accent2)));
                                        if release.prerelease {
                                            badge(ui, tr(lang, "Pre-release", "预发布版", "預發佈版"), pal.amber);
                                        }
                                    });
                                    if !release.name.is_empty() && release.name != release.tag {
                                        ui.add(egui::Label::new(RichText::new(&release.name).size(12.2).color(pal.text2)));
                                    }
                                    if !release.published_at.is_empty() {
                                        ui.add(egui::Label::new(RichText::new(format!("{} · {}", tr(lang, "Published", "发布时间", "發佈時間"), release.published_at)).size(11.2).color(pal.muted)));
                                    }
                                    if let Some(asset) = &release.asset {
                                        ui.add(egui::Label::new(RichText::new(format!("{} · {} · {}", asset.name, crate::update::human_size(asset.size), tr(lang, "matching platform", "匹配当前平台", "符合目前平台"))).font(pal.mono(10.8)).color(pal.muted)));
                                    } else {
                                        ui.add(egui::Label::new(RichText::new(tr(lang, "This release has no binary asset matching this platform.", "该版本没有适配当前平台的二进制文件。", "該版本沒有適配目前平台的二進位檔。")).size(11.6).color(pal.amber)));
                                    }
                                    ui.add_space(8.0);
                                    ui.horizontal_wrapped(|ui| {
                                        if let Some(staged) = self.update.staged.clone() {
                                            if button(ui, tr(lang, "Install & restart", "安装并重启", "安裝並重新啟動"), ButtonKind::Primary, !self.update.install_started).clicked() {
                                                install = true;
                                            }
                                            ui.add(egui::Label::new(RichText::new(format!("{} · {}", tr(lang, "Downloaded to", "已下载至", "已下載至"), crate::config::pretty_path(&staged))).font(pal.mono(10.4)).color(pal.muted)));
                                        } else if self.update.downloading {
                                            let total = self.update.download_total.max(release.asset.as_ref().map(|a| a.size).unwrap_or(0));
                                            let ratio = if total > 0 {
                                                (self.update.download_bytes as f32 / total as f32).clamp(0.0, 1.0)
                                            } else {
                                                0.0
                                            };
                                            widgets::spinner(ui, 14.0);
                                            ui.add(egui::Label::new(RichText::new(format!("{} v{} · {:.0}%", tr(lang, "Downloading", "正在下载", "正在下載"), release.version, ratio * 100.0)).size(11.8).color(pal.muted)));
                                        } else if release.asset.is_some() {
                                            if button(ui, tr(lang, "Download update", "下载更新", "下載更新"), ButtonKind::Primary, true).clicked() {
                                                download = true;
                                            }
                                            if !self.cfg.auto_update {
                                                ui.add(egui::Label::new(RichText::new(tr(lang, "You can also enable automatic updates below.", "也可以在下方开启自动更新。", "也可以在下方開啟自動更新。")).size(11.2).color(pal.muted)));
                                            }
                                        }
                                        if !release.html_url.is_empty() && button(ui, tr(lang, "Open release page", "打开发布页面", "開啟發佈頁面"), ButtonKind::Secondary, true).clicked() {
                                            open_release = true;
                                        }
                                    });
                                    if self.update.downloading {
                                        let total = self.update.download_total.max(release.asset.as_ref().map(|a| a.size).unwrap_or(0));
                                        let got = if total > 0 { self.update.download_bytes.min(total) } else { self.update.download_bytes };
                                        let ratio = if total > 0 { (got as f32 / total as f32).clamp(0.0, 1.0) } else { 0.0 };
                                        ui.add_space(6.0);
                                        ui.horizontal(|ui| {
                                            ui.add(egui::Label::new(RichText::new(format!("{:.0}%", ratio * 100.0)).size(11.4).color(pal.accent2)));
                                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                                let size_text = if total > 0 {
                                                    format!("{} / {}", crate::update::human_size(got), crate::update::human_size(total))
                                                } else {
                                                    crate::update::human_size(got)
                                                };
                                                ui.add(egui::Label::new(RichText::new(size_text).font(pal.mono(10.4)).color(pal.muted)));
                                            });
                                        });
                                        ui.add_space(3.0);
                                        widgets::progress_bar(ui, ui.available_width(), ratio, pal.accent);
                                    }
                                    if let Some(err) = self.update.install_error.clone() {
                                        ui.add_space(6.0);
                                        ui.add(egui::Label::new(RichText::new(err).size(11.6).color(pal.red)));
                                    }
                                    if !release.notes.trim().is_empty() {
                                        ui.add_space(10.0);
                                        ui.separator();
                                        ui.add_space(8.0);
                                        egui::Frame::new()
                                            .fill(Color32::from_rgb(10, 9, 16))
                                            .stroke(Stroke::new(1.0, pal.line))
                                            .corner_radius(CornerRadius::same(11))
                                            .inner_margin(Margin::same(14))
                                            .show(ui, |ui| {
                                                ui.set_width(ui.available_width());
                                                ScrollArea::vertical().id_salt("update-notes").max_height(420.0).min_scrolled_height(200.0).auto_shrink([false, false]).show(ui, |ui| {
                                                    crate::markdown::render(ui, &release.notes);
                                                });
                                            });
                                    }
                                } else {
                                    ui.add(egui::Label::new(RichText::new(tr(lang, "Nyx is up to date.", "Nyx 已是最新版本。", "Nyx 已是最新版本。")).size(13.0).color(pal.text2)));
                                    if !release.tag.is_empty() {
                                        ui.add(egui::Label::new(RichText::new(format!("{} · {}", release.tag, release.published_at)).font(pal.mono(10.8)).color(pal.muted)));
                                    }
                                    if !release.html_url.is_empty() && button(ui, tr(lang, "Open release page", "打开发布页面", "開啟發佈頁面"), ButtonKind::Secondary, true).clicked() {
                                        open_release = true;
                                    }
                                }
                            } else if !self.update.checking && self.update.checked && self.update.error.is_none() {
                                let msg = if crate::update::UpdateChannel::parse(&self.cfg.update_channel) == crate::update::UpdateChannel::Stable {
                                    tr(
                                        lang,
                                        "No stable release is published yet. Switch to Testing below to receive alpha and beta pre-releases.",
                                        "尚未发布正式版。请在下方切换到测试版通道以接收 alpha 与 beta 预发布版。",
                                        "尚未發佈正式版。請在下方切換到測試版通道以接收 alpha 與 beta 預發佈版。",
                                    )
                                } else {
                                    tr(lang, "No releases published yet.", "尚未发布任何版本。", "尚未發佈任何版本。")
                                };
                                ui.add(egui::Label::new(RichText::new(msg).size(12.4).color(pal.muted)));
                            } else if !self.update.checked && !self.update.checking {
                                ui.add(egui::Label::new(RichText::new(tr(lang, "Press “Check for updates” to query GitHub Releases.", "点击“检查更新”查询 GitHub Releases。", "點擊「檢查更新」查詢 GitHub Releases。")).size(12.2).color(pal.muted)));
                            }
                            ui.add_space(10.0);
                            ui.separator();
                            ui.add_space(10.0);
                            let current_channel = self.cfg.update_channel.clone();
                            setting_line(
                                ui,
                                &pal,
                                tr(lang, "Update channel", "更新通道", "更新通道"),
                                tr(
                                    lang,
                                    "Stable receives stable releases only. Testing also receives alpha and beta pre-releases from GitHub Releases.",
                                    "稳定通道只接收正式版；测试通道还会接收 GitHub Releases 上的 alpha 与 beta 预发布版。",
                                    "穩定通道只接收正式版；測試通道還會接收 GitHub Releases 上的 alpha 與 beta 預發佈版。",
                                ),
                                |ui| {
                                    // Right-to-left setting rows render the last item leftmost; keep
                                    // stable on the left and testing on the right visually.
                                    for (id, en, cn, tw) in [
                                        ("testing", "Testing (alpha/beta)", "测试版（alpha/beta）", "測試版（alpha/beta）"),
                                        ("stable", "Stable", "稳定版", "穩定版"),
                                    ] {
                                        if segment_button(ui, &pal, tr(lang, en, cn, tw), current_channel == id).clicked()
                                            && current_channel != id
                                        {
                                            switch_channel = Some(id.to_string());
                                        }
                                    }
                                },
                            );
                            setting_line(
                                ui,
                                &pal,
                                tr(lang, "Automatic updates", "自动更新", "自動更新"),
                                tr(lang, "Check on launch, download a newer release, then install and restart automatically. Uses the selected channel. Off: only check when you press the button.", "启动时检查、自动下载新版本，下载完成后自动安装并重启；遵循所选更新通道。关闭：仅在你点击按钮时检查。", "啟動時檢查、自動下載新版本，下載完成後自動安裝並重新啟動；遵循所選更新通道。關閉：僅在你按下按鈕時檢查。"),
                                |ui| {
                                    let mut on = self.cfg.auto_update;
                                    if switch(ui, &mut on, true).changed() {
                                        self.cfg.auto_update = on;
                                        self.save_cfg();
                                        if on {
                                            if !self.update.checked && !self.update.checking {
                                                check = true;
                                            } else if self.update.update_available()
                                                && self.update.staged.is_none()
                                                && !self.update.downloading
                                            {
                                                download = true;
                                            }
                                        }
                                    }
                                },
                            );
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Release repository: https://github.com/Vincent-the-gamer/nyx", "发布仓库：https://github.com/Vincent-the-gamer/nyx", "發佈倉庫：https://github.com/Vincent-the-gamer/nyx")).font(pal.mono(10.6)).color(pal.dim)));
                        },
                    );
                    ui.add_space(12.0);
                    settings_card(
                        ui,
                        &pal,
                        tr(lang, "Update proxy", "更新代理", "更新代理"),
                        tr(
                            lang,
                            "Optional proxy for GitHub update checks and downloads. Off by default. When enabled, a manual host and port override the detected system proxy.",
                            "可选：通过代理访问 GitHub 更新检查与下载。默认关闭。启用后，手动填写的地址和端口会优先于检测到的系统代理。",
                            "可選：透過代理存取 GitHub 更新檢查與下載。預設關閉。啟用後，手動填寫的位址與連接埠會優先於偵測到的系統代理。",
                        ),
                        |ui| {
                            setting_line(
                                ui,
                                &pal,
                                tr(lang, "Use proxy for updates", "启用更新代理", "啟用更新代理"),
                                tr(lang, "Route update requests through a proxy. Disabled by default.", "通过代理请求更新。默认关闭。", "透過代理請求更新。預設關閉。"),
                                |ui| {
                                    let mut on = self.cfg.update_proxy;
                                    if switch(ui, &mut on, true).changed() {
                                        self.cfg.update_proxy = on;
                                        save_proxy = true;
                                    }
                                },
                            );
                            if self.cfg.update_proxy {
                                setting_line(
                                    ui,
                                    &pal,
                                    tr(lang, "System proxy", "系统代理", "系統代理"),
                                    tr(
                                        lang,
                                        "Detected from the operating system. Used automatically when manual host and port are empty.",
                                        "自动检测操作系统代理；手动地址和端口都留空时使用。",
                                        "自動偵測作業系統代理；手動位址與連接埠都留空時使用。",
                                    ),
                                    |ui| {
                                        if button(ui, tr(lang, "Detect again", "重新检测", "重新偵測"), ButtonKind::Secondary, true).clicked() {
                                            detect_proxy = true;
                                        }
                                        match self.settings.update_proxy_detected.clone() {
                                            Some(proxy) => {
                                                ui.add(egui::Label::new(RichText::new(proxy).font(pal.mono(10.6)).color(pal.text2)));
                                            }
                                            None => {
                                                ui.add(egui::Label::new(RichText::new(tr(lang, "Not detected", "未检测到", "未偵測到")).size(11.4).color(pal.muted)));
                                            }
                                        }
                                    },
                                );
                                let host_w = 240.0;
                                setting_line(
                                    ui,
                                    &pal,
                                    tr(lang, "Proxy host", "代理地址", "代理位址"),
                                    tr(lang, "IP address or hostname; leave both manual fields empty to use the system proxy.", "IP 地址或主机名；与端口同时留空时使用系统代理。", "IP 位址或主機名稱；與連接埠同時留空時使用系統代理。"),
                                    |ui| {
                                        egui::Frame::new()
                                            .fill(Color32::from_rgb(10, 9, 16))
                                            .stroke(Stroke::new(1.0, pal.line))
                                            .corner_radius(CornerRadius::same(10))
                                            .inner_margin(Margin::symmetric(10, 6))
                                            .show(ui, |ui| {
                                                ui.set_width(host_w);
                                                if ui
                                                    .add(
                                                        TextEdit::singleline(&mut self.cfg.update_proxy_host)
                                                            .frame(egui::Frame::NONE)
                                                            .desired_width(host_w - 20.0)
                                                            .hint_text(RichText::new(tr(lang, "127.0.0.1", "127.0.0.1", "127.0.0.1")).color(pal.dim))
                                                            .text_color(pal.text),
                                                    )
                                                    .changed()
                                                {
                                                    save_proxy = true;
                                                }
                                            });
                                    },
                                );
                                let port_w = 110.0;
                                setting_line(
                                    ui,
                                    &pal,
                                    tr(lang, "Proxy port", "代理端口", "代理連接埠"),
                                    tr(lang, "Port number, for example 7890.", "端口号，例如 7890。", "連接埠號，例如 7890。"),
                                    |ui| {
                                        egui::Frame::new()
                                            .fill(Color32::from_rgb(10, 9, 16))
                                            .stroke(Stroke::new(1.0, pal.line))
                                            .corner_radius(CornerRadius::same(10))
                                            .inner_margin(Margin::symmetric(10, 6))
                                            .show(ui, |ui| {
                                                ui.set_width(port_w);
                                                if ui
                                                    .add(
                                                        TextEdit::singleline(&mut self.cfg.update_proxy_port)
                                                            .frame(egui::Frame::NONE)
                                                            .desired_width(port_w - 20.0)
                                                            .hint_text(RichText::new("7890").color(pal.dim))
                                                            .text_color(pal.text),
                                                    )
                                                    .changed()
                                                {
                                                    save_proxy = true;
                                                }
                                            });
                                    },
                                );
                                let host_empty = self.cfg.update_proxy_host.trim().is_empty();
                                let port_empty = self.cfg.update_proxy_port.trim().is_empty();
                                if host_empty != port_empty {
                                    ui.add(egui::Label::new(
                                        RichText::new(tr(
                                            lang,
                                            "Host and port must both be filled, or both left empty to use the system proxy.",
                                            "地址和端口必须同时填写，或同时留空以使用系统代理。",
                                            "位址與連接埠必須同時填寫，或同時留空以使用系統代理。",
                                        ))
                                        .size(11.2)
                                        .color(pal.amber),
                                    ));
                                }
                            }
                        },
                    );
                    ui.add_space(12.0);
                    settings_card(
                        ui,
                        &pal,
                        tr(lang, "Download temp directory", "下载临时目录", "下載暫存目錄"),
                        tr(
                            lang,
                            "Temporary files for Nyx update downloads and extraction. Defaults to ~/.nyx/temp; changes apply to the next download.",
                            "Nyx 更新下载与解压使用的临时目录。默认是 ~/.nyx/temp；修改后将在下一次下载时生效。",
                            "Nyx 更新下載與解壓縮使用的暫存目錄。預設是 ~/.nyx/temp；修改後將在下一次下載時生效。",
                        ),
                        |ui| {
                            ui.horizontal(|ui| {
                                let field_w = (ui.available_width() - 190.0).clamp(180.0, 430.0);
                                let mut lost_focus = false;
                                let mut has_focus = self.settings.temp_dir_has_focus;
                                egui::Frame::new()
                                    .fill(Color32::from_rgb(10, 9, 16))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(10))
                                    .inner_margin(Margin::symmetric(10, 6))
                                    .show(ui, |ui| {
                                        ui.set_width(field_w);
                                        let resp = ui.add(
                                            TextEdit::singleline(&mut self.settings.temp_dir_draft)
                                                .frame(egui::Frame::NONE)
                                                .desired_width((field_w - 20.0).max(100.0))
                                                .hint_text(RichText::new(tr(lang, "Default: ~/.nyx/temp", "默认：~/.nyx/temp", "預設：~/.nyx/temp")).color(pal.dim))
                                                .text_color(pal.text),
                                        );
                                        let enter = resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                                        lost_focus = resp.lost_focus() || enter;
                                        has_focus = resp.has_focus() && !enter;
                                        if enter {
                                            resp.surrender_focus();
                                        }
                                    });
                                self.settings.temp_dir_has_focus = has_focus;
                                if button(
                                    ui,
                                    if self.settings.temp_dir_picking {
                                        tr(lang, "Choosing…", "选择中…", "選擇中…")
                                    } else {
                                        tr(lang, "Browse…", "浏览…", "瀏覽…")
                                    },
                                    ButtonKind::Secondary,
                                    !self.settings.temp_dir_picking,
                                )
                                .clicked()
                                {
                                    browse_temp_dir = true;
                                }
                                if button(
                                    ui,
                                    tr(lang, "Reset", "重置", "重設"),
                                    ButtonKind::Ghost,
                                    !self.cfg.temp_dir.trim().is_empty(),
                                )
                                .clicked()
                                {
                                    apply_temp_dir = Some(String::new());
                                }
                                if lost_focus
                                    && apply_temp_dir.is_none()
                                    && !browse_temp_dir
                                    && self.settings.temp_dir_draft.trim() != self.cfg.temp_dir.trim()
                                {
                                    apply_temp_dir = Some(self.settings.temp_dir_draft.clone());
                                }
                            });
                            ui.add_space(5.0);
                            ui.horizontal_wrapped(|ui| {
                                ui.add(egui::Label::new(
                                    RichText::new(tr(lang, "Current folder:", "当前目录：", "目前目錄："))
                                        .size(10.8)
                                        .color(pal.muted),
                                ));
                                let resolved = crate::config::resolve_temp_dir(&self.cfg.temp_dir);
                                ui.add(
                                    egui::Label::new(
                                        RichText::new(crate::model_store::display_path(&resolved))
                                            .font(pal.mono(10.8))
                                            .color(pal.text2),
                                    )
                                    .selectable(true),
                                );
                            });
                        },
                    );
                    ui.add_space(12.0);
                    settings_card(
                        ui,
                        &pal,
                        tr(lang, "omp updates", "omp 更新", "omp 更新"),
                        tr(
                            lang,
                            "omp updates independently of Nyx through the installed omp CLI. You can check and install its update here; restart a running worker to use the new version.",
                            "omp 通过已安装的 omp CLI 独立于 Nyx 更新。可以在这里检查并安装 omp 更新；正在运行的工作进程需重启后才会使用新版本。",
                            "omp 透過已安裝的 omp CLI 獨立於 Nyx 更新。可以在這裡檢查並安裝 omp 更新；正在執行的工作程序需重新啟動後才會使用新版本。",
                        ),
                        |ui| {
                            ui.horizontal(|ui| {
                                ui.vertical(|ui| {
                                    ui.add(egui::Label::new(RichText::new(format!(
                                        "omp {}",
                                        display_omp_version(self.omp_version.as_deref())
                                    )).font(pal.display(18.0)).color(pal.text)));
                                    ui.add(egui::Label::new(RichText::new(pretty_path(std::path::Path::new(&self.omp))).font(pal.mono(10.6)).color(pal.muted)));
                                });
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if button(
                                        ui,
                                        tr(lang, "Update omp", "更新 omp", "更新 omp"),
                                        ButtonKind::Primary,
                                        !self.settings.omp_update_busy && !homebrew_omp,
                                    )
                                    .clicked()
                                    {
                                        omp_update = true;
                                    }
                                    if button(
                                        ui,
                                        tr(lang, "Check omp update", "检查 omp 更新", "檢查 omp 更新"),
                                        ButtonKind::Secondary,
                                        !self.settings.omp_update_busy && !homebrew_omp,
                                    )
                                    .clicked()
                                    {
                                        omp_check = true;
                                    }
                                    if self.settings.omp_update_busy {
                                        widgets::spinner(ui, 14.0);
                                    }
                                });
                            });
                            if homebrew_omp {
                                ui.add_space(8.0);
                                homebrew_omp_notice(ui, &pal, lang);
                            } else if let Some(status) = self.settings.omp_update_status.clone() {
                                ui.add_space(8.0);
                                let color = if self.settings.omp_update_error { pal.red } else { pal.text2 };
                                ui.add(egui::Label::new(RichText::new(status).size(11.6).color(color)).wrap());
                            }
                        },
                    );
                    ui.add_space(24.0);
                });
            });
        });
        if detect_proxy {
            self.settings.update_proxy_detected = crate::update::detect_system_proxy();
        }
        if save_proxy {
            self.cfg.sanitize();
            self.save_cfg();
        }
        if let Some(raw) = apply_temp_dir {
            self.set_temp_dir(raw);
        }
        if browse_temp_dir {
            self.pick_temp_dir(ctx);
        }
        if let Some(id) = switch_channel {
            self.set_update_channel(&id);
            check = true;
        }
        if check {
            self.spawn_update_check(ctx);
        }
        if download {
            self.spawn_update_download(ctx);
        }
        if install {
            self.install_staged_update(ctx);
        }
        if !homebrew_omp && (omp_check || omp_update) {
            self.settings.omp_update_busy = true;
            self.settings.omp_update_status = None;
            self.settings.omp_update_error = false;
            if omp_check {
                self.spawn_cli_text(ctx, "omp_update_check", vec!["update".into(), "--check".into()], 40);
            } else {
                self.spawn_cli_text(ctx, "omp_update_install", vec!["update".into()], 600);
            }
        }
        if open_release {
            let url = self
                .update
                .latest
                .as_ref()
                .map(|r| r.html_url.clone())
                .filter(|u| !u.is_empty())
                .unwrap_or_else(|| "https://github.com/Vincent-the-gamer/nyx/releases".to_string());
            let _ = webbrowser::open(&url);
        }
    }

    fn toggle_value(&self, field: ToggleField) -> bool {
        match field {
            ToggleField::ShowThinking => self.cfg.show_thinking,
            ToggleField::Welcome => self.cfg.show_welcome,
        }
    }

    fn set_toggle(&mut self, field: ToggleField, value: bool) {
        match field {
            ToggleField::ShowThinking => self.cfg.show_thinking = value,
            ToggleField::Welcome => self.cfg.show_welcome = value,
        }
        self.save_cfg();
    }

    fn render_omp_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if !self.settings.omp_loaded && !self.settings.omp_loading && self.settings.omp_error.is_none() {
            self.spawn_omp_config(ctx);
        }
        let avail = (ui.available_width() - 48.0).max(320.0);
        let avail_h = (ui.available_height() - 8.0).max(240.0);
        let mut retry = false;
        ui.vertical_centered(|ui| {
            ui.allocate_ui_with_layout(Vec2::new(avail.min(1080.0), avail_h), egui::Layout::top_down(Align::Min), |ui| {
                ui.set_width(avail.min(1080.0));
                let toolbar_w = avail.min(1080.0);
                let search_w = (toolbar_w - 470.0).clamp(260.0, 380.0);
                ui.horizontal(|ui| {
                    ui.scope(|ui| {
                        ui.spacing_mut().interact_size.y = 24.0;
                        egui::Frame::new()
                            .fill(Color32::from_rgb(11, 10, 18))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(11, 6))
                            .show(ui, |ui| {
                                ui.set_width(search_w - 24.0);
                                ui.horizontal(|ui| {
                                    widgets::icon(ui, Icon::Search, 15.0, pal.muted);
                                    ui.add_space(1.0);
                                    ui.add(
                                        TextEdit::singleline(&mut self.settings.omp_query)
                                            .frame(egui::Frame::NONE)
                                            .desired_width(search_w - 66.0)
                                            .font(pal.body(13.4))
                                            .hint_text(RichText::new(tr(lang, "Search omp settings…", "搜索 omp 设置…", "搜尋 omp 設定…")).size(13.2).color(pal.dim))
                                            .text_color(pal.text),
                                    );
                                });
                            });
                    });
                    ui.add_space(4.0);
                    let only_changed = self.settings.omp_only_changed;
                    if widgets::chip(
                        ui,
                        Icon::Check,
                        tr(lang, "Only changed", "仅已修改", "僅已修改"),
                        only_changed,
                        false,
                        true,
                        tr(lang, "Show keys that are explicitly set", "只显示显式设置过的键", "只顯示明確設定過的鍵"),
                    )
                    .clicked()
                    {
                        self.settings.omp_only_changed = !only_changed;
                    }
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(ui, Icon::Refresh, false, !self.settings.omp_loading, tr(lang, "Reload omp settings", "重新加载 omp 设置", "重新載入 omp 設定")).clicked() {
                            self.settings.omp_loaded = false;
                            self.spawn_omp_config(ctx);
                        }
                        ui.add_space(2.0);
                        let total = self.settings.omp_all.len();
                        let shown = self.settings.visible_rows(lang).len();
                        egui::Frame::new()
                            .fill(alpha(pal.surface2, 200))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(9, 4))
                            .show(ui, |ui| {
                                ui.add(egui::Label::new(RichText::new(format!("{shown} / {total}")).font(pal.mono(11.2)).color(pal.text2)));
                            });
                    });
                });
                ui.add_space(7.0);
                widgets::paragraph(
                    ui,
                    tr(
                        lang,
                        "Changes save when you press Enter or click away. Modified keys are marked with a violet dot.",
                        "按 Enter 或移开焦点即可保存。已修改的键会显示紫色圆点。",
                        "按 Enter 或移開焦點即可儲存。已修改的鍵會顯示紫色圓點。",
                    ),
                    11.6,
                    pal.dim,
                    toolbar_w,
                );
                ui.add_space(8.0);
                if let Some(err) = self.settings.omp_error.clone() {
                    egui::Frame::new()
                        .fill(alpha(pal.red, 14))
                        .stroke(Stroke::new(1.0, alpha(pal.red, 70)))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(14))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                paint_icon(ui.painter(), egui::Rect::from_min_size(ui.cursor().min, Vec2::splat(16.0)), Icon::Alert, pal.red);
                                ui.add_space(20.0);
                                ui.add(egui::Label::new(RichText::new(err).size(12.2).color(pal.red)));
                            });
                        });
                    if button(ui, tr(lang, "Retry", "重试", "重試"), ButtonKind::Secondary, true).clicked() {
                        retry = true;
                    }
                    ui.add_space(8.0);
                }
                if self.settings.omp_loading && !self.settings.omp_loaded {
                    ui.vertical_centered(|ui| {
                        ui.add_space(40.0);
                        widgets::spinner(ui, 26.0);
                        ui.add_space(8.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Reading all omp settings…", "正在读取全部 omp 设置…", "正在讀取全部 omp 設定…")).size(12.5).color(pal.muted)));
                        ui.add_space(40.0);
                    });
                    return;
                }
                let rows = self.settings.visible_rows(lang);
                if rows.is_empty() && self.settings.omp_loaded {
                    empty_state(ui, Icon::Search, tr(lang, "No matching settings", "没有匹配的设置", "沒有符合的設定"), tr(lang, "Try a different search or turn off “Only changed”.", "换一个搜索词，或关闭“仅已修改”。", "換一個搜尋詞，或關閉「僅已修改」。"));
                    return;
                }
                let query_active = !self.settings.omp_query.trim().is_empty() || self.settings.omp_only_changed;
                let mut groups: Vec<(String, Vec<OmpRow>)> = Vec::new();
                for r in rows {
                    if let Some(last) = groups.last_mut() {
                        if last.0 == r.group {
                            last.1.push(r);
                            continue;
                        }
                    }
                    groups.push((r.group.clone(), vec![r]));
                }
                ScrollArea::vertical().id_salt("omp-settings-list").auto_shrink([false, false]).show(ui, |ui| {
                    for (group, rows) in &groups {
                        let open = query_active || self.settings.omp_open.contains(group);
                        let mut toggle = false;
                        let h_resp = ui.allocate_exact_size(Vec2::new(ui.available_width(), 40.0), Sense::click());
                        let hover = ctx.animate_bool_with_time(h_resp.1.id.with("h"), h_resp.1.hovered(), 0.1);
                        if hover > 0.0 {
                            ui.painter().rect_filled(h_resp.0, CornerRadius::same(9), alpha(pal.surface2, (hover * 170.0) as u8));
                        }
                        paint_icon(ui.painter(), egui::Rect::from_min_size(egui::Pos2::new(h_resp.0.left() + 8.0, h_resp.0.center().y - 6.0), Vec2::splat(12.0)), if open { Icon::ChevronDown } else { Icon::ChevronRight }, pal.muted);
                        let gname = crate::omp_i18n::group(lang, group);
                        let tg = ui.painter().layout_no_wrap(gname, pal.display(15.5), pal.text);
                        let tgw = tg.size().x;
                        ui.painter().galley(egui::Pos2::new(h_resp.0.left() + 28.0, h_resp.0.center().y - tg.size().y / 2.0), tg, pal.text);
                        let count = ui.painter().layout_no_wrap(rows.len().to_string(), pal.mono(11.0), pal.dim);
                        let countw = count.size().x;
                        let pill = egui::Rect::from_min_size(egui::Pos2::new(h_resp.0.left() + 38.0 + tgw, h_resp.0.center().y - 9.0), Vec2::new(countw + 14.0, 18.0));
                        ui.painter().rect_filled(pill, CornerRadius::same(6), alpha(pal.surface3, 200));
                        ui.painter().galley(egui::Pos2::new(pill.center().x - countw / 2.0, pill.center().y - count.size().y / 2.0), count, pal.muted);
                        let line_x = pill.right() + 14.0;
                        ui.painter().line_segment([egui::Pos2::new(line_x, h_resp.0.center().y), egui::Pos2::new(h_resp.0.right() - 8.0, h_resp.0.center().y)], Stroke::new(1.0, alpha(pal.line, 170)));
                        if h_resp.1.clicked() {
                            toggle = true;
                        }
                        if toggle {
                            if self.settings.omp_open.contains(group) {
                                self.settings.omp_open.remove(group);
                            } else {
                                self.settings.omp_open.insert(group.clone());
                            }
                        }
                        if open {
                            ui.add_space(2.0);
                            egui::Frame::new()
                                .fill(Color32::from_rgba_unmultiplied(17, 16, 26, 235))
                                .stroke(Stroke::new(1.0, pal.line))
                                .corner_radius(CornerRadius::same(14))
                                .inner_margin(Margin::symmetric(2, 2))
                                .show(ui, |ui| {
                                    ui.set_width(ui.available_width() - 4.0);
                                    for (idx, row) in rows.iter().enumerate() {
                                        if idx > 0 {
                                            ui.separator();
                                        }
                                        self.render_omp_row(ui, ctx, row);
                                    }
                                });
                            ui.add_space(12.0);
                        }
                    }
                });
                ui.add_space(18.0);
            });
        });
        if retry {
            self.settings.omp_error = None;
            self.settings.omp_loaded = false;
            self.spawn_omp_config(ctx);
        }
    }

    fn render_omp_row(&mut self, ui: &mut Ui, ctx: &egui::Context, row: &OmpRow) {
        let pal = self.pal;
        let lang = self.lang;
        let key = row.key.clone();
        let saving = self.settings.omp_saving.contains(&key);
        let changed = row.changed;
        let ty = row.ty.clone();
        let is_json = ty == "array" || ty == "record";
        let original = if row.redacted && ty != "boolean" { String::new() } else { value_to_input(&row.value, &ty) };
        let pretty_original = if is_json { pretty_json_value(&row.value) } else { original.clone() };
        let json_open = is_json && self.settings.omp_json_open.contains(&key);
        let mut draft = if is_json {
            self.settings.omp_drafts.get(&key).cloned().unwrap_or_else(|| pretty_original.clone())
        } else {
            self.settings.omp_drafts.get(&key).cloned().unwrap_or_else(|| original.clone())
        };
        let mut commit: Option<Option<String>> = None;
        let mut toggle_json: Option<bool> = None;
        let desc = crate::omp_i18n::desc(lang, &key, &row.desc);
        ui.add_space(13.0);
        ui.horizontal_top(|ui| {
            ui.spacing_mut().item_spacing.x = 0.0;
            ui.add_space(16.0);
            let inner_w = (ui.available_width() - 16.0).max(320.0);
            let right_w = 250.0;
            let dot_w = 10.0;
            let col_gap = 16.0;
            let left_w = (inner_w - dot_w - 12.0 - col_gap - right_w).max(180.0);
            let (dot_rect, _) = ui.allocate_exact_size(Vec2::new(dot_w, 20.0), Sense::hover());
            if changed {
                ui.painter().circle_filled(Pos2::new(dot_rect.left() + 4.0, dot_rect.top() + 10.0), 3.1, pal.accent2);
            }
            ui.add_space(12.0);
            ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), egui::Layout::top_down(Align::Min), |ui| {
                ui.set_width(left_w);
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 7.0;
                    ui.add(egui::Label::new(RichText::new(&key).font(pal.mono(12.2)).color(if changed { pal.accent2 } else { pal.text })));
                    ui.add(egui::Label::new(RichText::new(ty.to_uppercase()).size(10.0).color(pal.dim)));
                });
                if !desc.is_empty() {
                    ui.add_space(4.0);
                    widgets::paragraph(ui, &desc, 12.2, pal.muted, left_w);
                }
            });
            ui.add_space(col_gap);
            ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), egui::Layout::top_down(Align::Max), |ui| {
                ui.set_width(right_w);
                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                    if changed
                        && icon_button(ui, Icon::Refresh, false, !saving, tr(lang, "Reset to default", "重置为默认值", "重設為預設值")).clicked() {
                            commit = Some(None);
                        }
                    if saving {
                        widgets::spinner(ui, 15.0);
                        return;
                    }
                    let field_frame = || {
                        egui::Frame::new()
                            .fill(Color32::from_rgb(11, 10, 18))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(10, 6))
                    };
                    match ty.as_str() {
                        "boolean" => {
                            let mut on = parsed_bool(&row.value);
                            if switch(ui, &mut on, true).changed() {
                                commit = Some(Some(on.to_string()));
                            }
                        }
                        "number" => {
                            let resp = ui.add(
                                TextEdit::singleline(&mut draft)
                                    .id_salt(("omp-num", &key))
                                    .frame(field_frame())
                                    .desired_width(84.0)
                                    .font(pal.mono(12.2))
                                    .text_color(pal.text),
                            );
                            if resp.lost_focus() && draft != original {
                                if draft.trim().parse::<f64>().is_ok() {
                                    commit = Some(Some(draft.trim().to_string()));
                                } else {
                                    self.toast(format!("{key}: {}", tr(lang, "not a number", "不是有效数字", "不是有效數字")), ToastKind::Error);
                                    commit = None;
                                }
                            }
                        }
                        "array" | "record" => {
                            let summary = json_summary(&row.value, &ty, lang);
                            let resp = json_field_button(ui, &pal, &summary, json_open, !saving);
                            if resp.clicked() {
                                toggle_json = Some(!json_open);
                            }
                        }
                        "enum" if self.settings.omp_enums.get(&key).map(|v| v.len() > 1).unwrap_or(false) => {
                            let options = self.settings.omp_enums.get(&key).cloned().unwrap_or_default();
                            let current = value_to_input(&row.value, &ty);
                            egui::ComboBox::from_id_salt(("omp-enum", &key))
                                .selected_text(RichText::new(current.clone()).size(13.0).color(pal.text))
                                .width(168.0)
                                .show_ui(ui, |ui| {
                                    for opt in &options {
                                        if ui.selectable_label(*opt == current, opt).clicked() && *opt != current {
                                            commit = Some(Some(opt.clone()));
                                        }
                                    }
                                });
                        }
                        _ => {
                            let resp = ui.add(
                                TextEdit::singleline(&mut draft)
                                    .id_salt(("omp-text", &key))
                                    .frame(field_frame())
                                    .desired_width(168.0)
                                    .font(if row.redacted { pal.mono(12.0) } else { pal.body(13.0) })
                                    .password(row.redacted)
                                    .text_color(pal.text)
                                    .hint_text(if row.redacted {
                                        RichText::new("•••••••• (set)").color(pal.dim)
                                    } else if ty == "enum" {
                                        RichText::new(tr(lang, "enum value", "枚举值", "列舉值")).color(pal.dim)
                                    } else {
                                        RichText::new("").color(pal.dim)
                                    }),
                            );
                            if resp.lost_focus() && draft != original && !(row.redacted && draft.is_empty()) {
                                commit = Some(Some(draft.trim().to_string()));
                            }
                        }
                    }
                });
            });
            ui.add_space(16.0);
        });

        if is_json && json_open {
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(28.0);
                let editor_w = (ui.available_width() - 16.0).max(280.0);
                ui.allocate_ui_with_layout(Vec2::new(editor_w, 0.0), egui::Layout::top_down(Align::Min), |ui| {
                    ui.set_width(editor_w);
                    let validation = validate_json_text(&draft, &ty, lang);
                    let rows = draft.lines().count().clamp(3, 16);
                    let mut apply_shortcut = false;
                    egui::Frame::new()
                        .fill(Color32::from_rgb(10, 9, 16))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::same(0))
                        .show(ui, |ui| {
                            ui.set_width(editor_w);
                            let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                                let mut job = crate::syntax::highlight(
                                    buf.as_str(),
                                    crate::syntax::SyntaxLang::Json,
                                    pal.mono(12.2),
                                    18.0,
                                    &pal,
                                );
                                job.wrap.max_width = wrap_width;
                                ui.fonts_mut(|f| f.layout_job(job))
                            };
                            let resp = TextEdit::multiline(&mut draft)
                                .id_salt(("omp-json-editor", &key))
                                .code_editor()
                                .frame(egui::Frame::NONE)
                                .margin(Margin::symmetric(10, 8))
                                .desired_rows(rows)
                                .desired_width((editor_w - 20.0).max(160.0))
                                .layouter(&mut layouter)
                                .show(ui);
                            apply_shortcut = resp.response.has_focus()
                                && ui.input(|i| {
                                    i.key_pressed(egui::Key::Enter) && (i.modifiers.ctrl || i.modifiers.command)
                                });
                        });
                    ui.add_space(6.0);
                    ui.horizontal(|ui| {
                        match &validation {
                            Ok(_) => {
                                ui.add(egui::Label::new(
                                    RichText::new(tr(lang, "Valid JSON · Ctrl+Enter applies", "JSON 有效 · Ctrl+Enter 应用", "JSON 有效 · Ctrl+Enter 套用"))
                                        .size(11.0)
                                        .color(pal.dim),
                                ));
                            }
                            Err(e) => {
                                ui.add(egui::Label::new(
                                    RichText::new(format!(
                                        "{} {}",
                                        tr(lang, "Invalid JSON:", "JSON 无效：", "JSON 無效："),
                                        truncate_str(e, 96)
                                    ))
                                    .size(11.0)
                                    .color(pal.red),
                                ));
                            }
                        }
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            let can_apply = validation.is_ok() && draft.trim() != pretty_original.trim() && !saving;
                            if button(ui, tr(lang, "Apply", "应用", "套用"), ButtonKind::Primary, can_apply).clicked()
                                || (apply_shortcut && can_apply)
                            {
                                commit = Some(Some(draft.trim().to_string()));
                            }
                            if changed && button(ui, tr(lang, "Reset", "重置", "重設"), ButtonKind::Secondary, !saving).clicked() {
                                commit = Some(None);
                            }
                        });
                    });
                });
            });
            ui.add_space(2.0);
        }

        if is_json {
            if json_open && draft != pretty_original {
                self.settings.omp_drafts.insert(key.clone(), draft.clone());
            } else if json_open {
                self.settings.omp_drafts.remove(&key);
            }
        } else if draft != original || self.settings.omp_drafts.contains_key(&key) {
            self.settings.omp_drafts.insert(key.clone(), draft.clone());
        }

        if let Some(open) = toggle_json {
            if open {
                self.settings.omp_json_open.insert(key.clone());
                self.settings.omp_drafts.insert(key.clone(), pretty_original.clone());
            } else {
                let dirty = draft.trim() != pretty_original.trim();
                if dirty && !saving {
                    if validate_json_text(&draft, &ty, lang).is_ok() {
                        commit = Some(Some(draft.trim().to_string()));
                        self.settings.omp_json_open.remove(&key);
                        self.settings.omp_drafts.remove(&key);
                    } else {
                        self.toast(
                            format!("{key}: {}", tr(lang, "invalid JSON value", "JSON 值无效", "JSON 值無效")),
                            ToastKind::Error,
                        );
                    }
                } else if !dirty {
                    self.settings.omp_json_open.remove(&key);
                    self.settings.omp_drafts.remove(&key);
                }
            }
        }

        if let Some(choice) = commit {
            self.settings.omp_drafts.remove(&key);
            if is_json && choice.is_none() {
                self.settings.omp_json_open.remove(&key);
            }
            self.spawn_set_setting(ctx, key, choice);
        }
        ui.add_space(13.0);
    }

    fn render_files_tab(&mut self, ui: &mut Ui, ctx: &egui::Context, lang: Lang) {
        let pal = self.pal;
        let avail = ui.available_width();
        let col_w = (avail - 48.0).clamp(320.0, 1080.0);
        let dirty = self.settings.file_content != self.settings.file_original;
        let saving = self.settings.file_saving;
        let loading = self.settings.file_loading;
        let error = self.settings.file_error.clone();
        let doc_path = self
            .settings
            .file_doc
            .as_ref()
            .map(|d| d.path.to_string_lossy().to_string())
            .unwrap_or_default();
        let exists = self.settings.file_doc.as_ref().map(|d| d.exists).unwrap_or(false);

        ui.allocate_ui_with_layout(Vec2::new(avail, ui.available_height()), egui::Layout::top_down(Align::Center), |ui| {
            ui.set_width(avail);
            ui.allocate_ui_with_layout(Vec2::new(col_w, ui.available_height()), egui::Layout::top_down(Align::Min), |ui| {
                ui.set_width(col_w);
                // File selector tabs wrap instead of clipping the action buttons on narrow windows.
                ui.horizontal_wrapped(|ui| {
                    for name in EDITABLE_OMP_FILES {
                        let active = self.settings.file_name == *name;
                        if segment_button(ui, &pal, name, active).clicked() && !active {
                            self.settings.file_doc = None;
                            self.settings.file_content.clear();
                            self.settings.file_original.clear();
                            self.settings.file_error = None;
                            self.spawn_file_read(ctx, (*name).to_string());
                        }
                    }
                });
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let path = if doc_path.is_empty() { pretty_path(&self.agent_dir.join(&self.settings.file_name)) } else { doc_path.clone() };
                    let actions_w = 290.0;
                    let info_w = (col_w - actions_w).max(140.0);
                    ui.allocate_ui_with_layout(Vec2::new(info_w, 0.0), egui::Layout::top_down(Align::Min), |ui| {
                        ui.set_width(info_w);
                        ui.add(
                            egui::Label::new(RichText::new(path).font(pal.mono(10.8)).color(pal.muted))
                                .truncate()
                                .selectable(true),
                        );
                        ui.add_space(3.0);
                        ui.horizontal(|ui| {
                            if dirty {
                                badge(ui, tr(lang, "UNSAVED", "未保存", "未儲存"), pal.amber);
                            } else if !exists && self.settings.file_doc.is_some() {
                                badge(ui, tr(lang, "NEW FILE", "新文件", "新檔案"), pal.muted);
                            } else if self.settings.file_doc.is_some() {
                                badge(ui, tr(lang, "SAVED", "已保存", "已儲存"), pal.green);
                            }
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Saving keeps a .nyx.bak backup", "保存前会生成 .nyx.bak 备份", "儲存前會產生 .nyx.bak 備份")).size(10.4).color(pal.dim)));
                        });
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        let save_label = if saving { tr(lang, "Saving…", "保存中…", "儲存中…") } else { tr(lang, "Save", "保存", "儲存") };
                        if button_icon(ui, Some(Icon::Save), save_label, ButtonKind::Primary, dirty && !saving && !loading).clicked() {
                            self.spawn_file_write(ctx);
                        }
                        if button_icon(ui, Some(Icon::Refresh), tr(lang, "Reload", "重新加载", "重新載入"), ButtonKind::Secondary, !loading && !saving).clicked() {
                            self.settings.file_doc = None;
                            self.spawn_file_read(ctx, self.settings.file_name.clone());
                        }
                        if icon_button(
                            ui,
                            Icon::Search,
                            self.settings.file_search_open,
                            true,
                            tr(lang, "Search in file (Ctrl+F)", "在文件中搜索（Ctrl+F）", "在檔案中搜尋（Ctrl+F）"),
                        )
                        .clicked()
                        {
                            self.settings.file_search_open = !self.settings.file_search_open;
                            self.settings.file_search_focus = self.settings.file_search_open;
                            self.settings.file_search_scroll = true;
                            if !self.settings.file_search_open {
                                self.settings.file_search_index = 0;
                            }
                        }
                    });
                });
                ui.add_space(8.0);
                if let Some(err) = &error {
                    egui::Frame::new()
                        .fill(alpha(pal.red, 14))
                        .stroke(Stroke::new(1.0, alpha(pal.red, 70)))
                        .corner_radius(CornerRadius::same(12))
                        .inner_margin(Margin::same(12))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.red)));
                        });
                    ui.add_space(8.0);
                }
                if loading && self.settings.file_doc.is_none() {
                    ui.vertical_centered(|ui| {
                        ui.add_space(60.0);
                        widgets::spinner(ui, 26.0);
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Reading file…", "正在读取文件…", "正在讀取檔案…")).size(12.2).color(pal.muted)));
                        ui.add_space(60.0);
                    });
                    return;
                }
                let mut content = std::mem::take(&mut self.settings.file_content);
                if self.settings.file_search_open {
                    let mut query = self.settings.file_search_query.clone();
                    let matches_before = find_search_matches(&content, &query);
                    let mut changed = false;
                    let mut nav = 0i32;
                    let mut close = false;
                    let search_id = egui::Id::unique("nyx-file-search-input");
                    egui::Frame::new()
                        .fill(Color32::from_rgb(11, 10, 18))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(10))
                        .inner_margin(Margin::symmetric(9, 5))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.horizontal(|ui| {
                                widgets::icon(ui, Icon::Search, 14.0, pal.muted);
                                let resp = ui.add(
                                    TextEdit::singleline(&mut query)
                                        .id(search_id)
                                        .frame(egui::Frame::NONE)
                                        .desired_width((ui.available_width() - 168.0).max(120.0))
                                        .font(pal.body(12.8))
                                        .hint_text(
                                            RichText::new(tr(lang, "Find in file…", "在文件中查找…", "在檔案中尋找…"))
                                                .size(12.6)
                                                .color(pal.dim),
                                        )
                                        .text_color(pal.text),
                                );
                                if self.settings.file_search_focus {
                                    resp.request_focus();
                                    self.settings.file_search_focus = false;
                                }
                                if resp.changed() {
                                    changed = true;
                                }
                                let enter_pressed = ui.input(|i| i.key_pressed(Key::Enter));
                                if enter_pressed && (resp.has_focus() || resp.lost_focus()) {
                                    nav = if ui.input(|i| i.modifiers.shift) { -1 } else { 1 };
                                    if resp.lost_focus() {
                                        ui.memory_mut(|mem| mem.request_focus(search_id));
                                    }
                                }
                                ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                    if icon_button(ui, Icon::X, false, true, tr(lang, "Close search", "关闭搜索", "關閉搜尋")).clicked() {
                                        close = true;
                                    }
                                    if icon_button(ui, Icon::ArrowDown, false, !matches_before.is_empty(), tr(lang, "Next match", "下一个匹配", "下一個符合")).clicked() {
                                        nav = 1;
                                    }
                                    if icon_button(ui, Icon::ArrowUp, false, !matches_before.is_empty(), tr(lang, "Previous match", "上一个匹配", "上一個符合")).clicked() {
                                        nav = -1;
                                    }
                                    let count_label = if query.trim().is_empty() {
                                        tr(lang, "Find in file", "在文件中查找", "在檔案中尋找").to_string()
                                    } else if matches_before.is_empty() {
                                        tr(lang, "No matches", "无匹配", "沒有符合").to_string()
                                    } else {
                                        let idx = self.settings.file_search_index.min(matches_before.len() - 1) + 1;
                                        format!("{idx} / {}", matches_before.len())
                                    };
                                    let count_color = if !query.trim().is_empty() && matches_before.is_empty() {
                                        pal.amber
                                    } else {
                                        pal.muted
                                    };
                                    ui.add(egui::Label::new(RichText::new(count_label).font(pal.mono(10.8)).color(count_color)));
                                });
                            });
                        });
                    if close {
                        self.settings.file_search_open = false;
                        self.settings.file_search_focus = false;
                        self.settings.file_search_index = 0;
                    }
                    if changed {
                        self.settings.file_search_query = query;
                        self.settings.file_search_index = 0;
                        self.settings.file_search_scroll = true;
                    }
                    let matches_after = find_search_matches(&content, &self.settings.file_search_query);
                    if nav != 0 && !matches_after.is_empty() {
                        let len = matches_after.len();
                        let cur = self.settings.file_search_index.min(len - 1);
                        self.settings.file_search_index = if nav > 0 { (cur + 1) % len } else { (cur + len - 1) % len };
                        self.settings.file_search_scroll = true;
                    } else if matches_after.is_empty() {
                        self.settings.file_search_index = 0;
                    } else if self.settings.file_search_index >= matches_after.len() {
                        self.settings.file_search_index = matches_after.len() - 1;
                    }
                    if self.modal.is_none() && ctx.input(|i| i.key_pressed(Key::Escape)) {
                        self.settings.file_search_open = false;
                        self.settings.file_search_focus = false;
                        self.settings.file_search_index = 0;
                    }
                    ui.add_space(6.0);
                }
                ui.add_space(2.0);
                let max_h = (ui.available_height() - 12.0).max(120.0);
                let line_h = 19.0;
                let syntax = crate::syntax::from_filename(&self.settings.file_name);
                let gutter_w = 56.0;
                let text_pad = 14.0;
                let file_salt = self.settings.file_name.clone();
                let file_rev = self.settings.file_rev;
                let search_query = self.settings.file_search_query.clone();
                let search_index = self.settings.file_search_index;
                let search_active = self.settings.file_search_open && !search_query.trim().is_empty();
                let scroll_to_match = self.settings.file_search_scroll && search_active;
                self.settings.file_search_scroll = false;
                // Soft-wrap long lines to the available width. Wrapping is per visual row, while
                // the gutter still numbers logical lines using the laid-out galley below.
                let mut editor_galley: Option<(std::sync::Arc<egui::Galley>, Pos2)> = None;
                let mut layouter = |ui: &egui::Ui, buf: &dyn egui::TextBuffer, wrap_width: f32| {
                    let text = buf.as_str();
                    let mut job = crate::syntax::highlight(text, syntax, pal.mono(12.8), line_h, &pal);
                    if search_active {
                        let matches = find_search_matches(text, &search_query);
                        if !matches.is_empty() {
                            let current = search_index.min(matches.len() - 1);
                            apply_search_highlights(&mut job, text, &matches, Some(current), &pal);
                        }
                    }
                    job.wrap.max_width = wrap_width.max(120.0);
                    job.wrap.break_anywhere = true;
                    ui.fonts_mut(|f| f.layout_job(job))
                };
                egui::Frame::new()
                    .fill(Color32::from_rgb(10, 9, 16))
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(13))
                    .inner_margin(Margin::same(0))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        let out = ScrollArea::vertical()
                            .id_salt(("omp-file-editor", file_salt.as_str(), file_rev))
                            .max_height(max_h)
                            .auto_shrink([false, true])
                            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::VisibleWhenNeeded)
                            .show(ui, |ui| {
                                let view_w = ui.available_width();
                                let text_w = (view_w - gutter_w - text_pad * 2.0).max(160.0);
                                ui.add_space(10.0);
                                ui.horizontal_top(|ui| {
                                    ui.add_space(gutter_w + text_pad);
                                    ui.allocate_ui_with_layout(
                                        Vec2::new(text_w, 0.0),
                                        egui::Layout::top_down(Align::Min),
                                        |ui| {
                                            ui.set_width(text_w);
                                            let edit = TextEdit::multiline(&mut content)
                                                .id(egui::Id::unique(("nyx-file-editor-input", file_salt.as_str(), file_rev)))
                                                .code_editor()
                                                .frame(egui::Frame::NONE)
                                                .margin(Margin::symmetric(10, 4))
                                                .desired_rows(1)
                                                .desired_width(text_w)
                                                .layouter(&mut layouter)
                                                .show(ui);
                                            if scroll_to_match {
                                                let live_matches = find_search_matches(&content, &search_query);
                                                if !live_matches.is_empty() {
                                                    let current = search_index.min(live_matches.len() - 1);
                                                    let (start, _) = live_matches[current];
                                                    let char_pos = content[..start.min(content.len())].chars().count();
                                                    let caret = edit.galley.pos_from_cursor(egui::text::CCursor::new(char_pos));
                                                    let target = egui::Rect::from_min_size(
                                                        edit.galley_pos + caret.min.to_vec2(),
                                                        caret.size(),
                                                    )
                                                    .expand2(egui::vec2(0.0, 24.0));
                                                    ui.scroll_to_rect(target, Some(Align::Center));
                                                }
                                            }
                                            editor_galley = Some((edit.galley.clone(), edit.galley_pos));
                                        },
                                    );
                                });
                                ui.add_space(10.0);
                            });
                        // Sticky logical-line gutter painted over the scroll viewport.
                        let area = out.inner_rect;
                        if area.is_positive() {
                            let gutter_rect = egui::Rect::from_min_size(area.min, Vec2::new(gutter_w.min(area.width()), area.height()));
                            let painter = ui.painter_at(gutter_rect);
                            painter.rect_filled(gutter_rect, CornerRadius::ZERO, Color32::from_rgb(8, 7, 13));
                            painter.line_segment(
                                [Pos2::new(gutter_rect.right() - 0.5, gutter_rect.top()), Pos2::new(gutter_rect.right() - 0.5, gutter_rect.bottom())],
                                Stroke::new(1.0, pal.line),
                            );
                            if let Some((galley, galley_pos)) = &editor_galley {
                                let mut line_no = 1usize;
                                let mut new_logical_line = true;
                                for row in &galley.rows {
                                    if new_logical_line {
                                        let g = painter.layout_no_wrap(line_no.to_string(), pal.mono(10.8), pal.dim);
                                        let y = galley_pos.y + row.pos.y + (line_h - g.size().y) * 0.5;
                                        if y + g.size().y >= area.top() && y <= area.bottom() {
                                            painter.galley(Pos2::new(gutter_rect.right() - 10.0 - g.size().x, y), g, pal.dim);
                                        }
                                        line_no += 1;
                                    }
                                    new_logical_line = row.ends_with_newline;
                                }
                            }
                        }
                    });
                self.settings.file_content = content;
                ui.add_space(6.0);
            });
        });
    }

    fn render_shortcuts_tab(&mut self, ui: &mut Ui, lang: Lang) {
        let pal = self.pal;
        let avail = (ui.available_width() - 48.0).max(320.0);
        let m = crate::i18n::mod_symbol();
        let rows: [(&str, String, &str); 15] = [
            (tr(lang, "New session", "新建会话", "新增工作階段"), format!("{m} + Shift + O"), tr(lang, "Start a fresh omp conversation", "开始新的 omp 对话", "開始新的 omp 對話")),
            (tr(lang, "Command palette", "命令面板", "命令面板"), format!("{m} + K"), tr(lang, "Jump to any page or action", "跳到任意页面或操作", "跳至任何頁面或操作")),
            (tr(lang, "Settings", "设置", "設定"), format!("{m} + ,"), tr(lang, "Open preferences", "打开偏好设置", "開啟偏好設定")),
            (tr(lang, "Toggle sidebar", "切换侧栏", "切換側邊欄"), format!("{m} + B"), tr(lang, "Collapse or expand navigation", "收起或展开侧栏", "收起或展開側邊欄")),
            (tr(lang, "Send message", "发送消息", "傳送訊息"), "Enter".to_string(), tr(lang, "When send key is Enter", "发送键为 Enter 时", "傳送鍵為 Enter 時")),
            (tr(lang, "New line", "换行", "換行"), "Shift + Enter".to_string(), tr(lang, "Insert a newline in the composer", "在输入框中换行", "在輸入框中換行")),
            (tr(lang, "Send with modifier", "组合键发送", "組合鍵傳送"), format!("{m} + Enter"), tr(lang, "Always available", "始终可用", "始終可用")),
            (tr(lang, "Stop turn", "中止回合", "中止回合"), format!("{m} + ."), tr(lang, "Abort the active omp turn", "中止当前 omp 回合", "中止目前 omp 回合")),
            (tr(lang, "Chat", "对话", "對話"), "Alt + 1".to_string(), tr(lang, "Open chat", "打开对话", "開啟對話")),
            (tr(lang, "Sessions", "会话", "工作階段"), "Alt + 2".to_string(), tr(lang, "Open saved sessions", "打开已保存会话", "開啟已儲存工作階段")),
            (tr(lang, "Models", "模型", "模型"), "Alt + 3".to_string(), tr(lang, "Open model catalog", "打开模型目录", "開啟模型目錄")),
            (tr(lang, "Usage", "用量", "用量"), "Alt + 4".to_string(), tr(lang, "Open usage and spend", "打开用量与花费", "開啟用量與花費")),
            (tr(lang, "Save config file", "保存配置文件", "儲存設定檔案"), format!("{m} + S"), tr(lang, "While editing a file in Settings", "在设置中编辑文件时", "在設定中編輯檔案時")),
            (tr(lang, "Slash palette", "斜杠面板", "斜線面板"), "↑ / ↓ / Tab / Enter".to_string(), tr(lang, "Navigate and pick a command", "浏览并选择命令", "瀏覽並選擇命令")),
            (tr(lang, "Close overlay", "关闭弹层", "關閉覆蓋層"), "Esc".to_string(), tr(lang, "Close dialogs, menus and palettes", "关闭对话框、菜单与面板", "關閉對話框、選單與面板")),
        ];
        ScrollArea::vertical().id_salt("settings-shortcuts").auto_shrink([false, false]).show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.allocate_ui_with_layout(Vec2::new(avail.min(1080.0), 0.0), egui::Layout::top_down(Align::Min), |ui| {
                    ui.set_width(avail.min(1080.0));
                    ui.add_space(6.0);
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                        .stroke(Stroke::new(1.0, pal.line))
                        .corner_radius(CornerRadius::same(15))
                        .inner_margin(Margin::same(4))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            for (i, (action, keys, desc)) in rows.iter().enumerate() {
                                if i > 0 {
                                    ui.separator();
                                }
                                ui.add_space(10.0);
                                ui.horizontal(|ui| {
                                    ui.add_space(14.0);
                                    ui.vertical(|ui| {
                                        ui.add(egui::Label::new(RichText::new(*action).size(13.2).color(pal.text)));
                                        ui.add_space(2.0);
                                        ui.add(egui::Label::new(RichText::new(*desc).size(11.4).color(pal.muted)));
                                    });
                                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                        ui.add_space(14.0);
                                        kbd(ui, keys);
                                    });
                                });
                                ui.add_space(10.0);
                            }
                        });
                    ui.add_space(8.0);
                    ui.add(egui::Label::new(RichText::new(tr(lang, "On macOS, ⌘ maps to Command. Shortcuts are active whenever Nyx has focus.", "在 macOS 上，⌘ 表示 Command。Nyx 获得焦点时快捷键始终生效。", "在 macOS 上，⌘ 表示 Command。Nyx 取得焦點時快速鍵始終生效。")).size(11.4).color(pal.dim)));
                    ui.add_space(22.0);
                });
            });
        });
    }
}

#[derive(Clone, Copy)]
enum ToggleField {
    ShowThinking,
    Welcome,
}

fn split_cli_args(input: &str) -> Result<Vec<String>, String> {
    let mut args: Vec<String> = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    let mut has_token = false;
    let mut chars = input.chars().peekable();
    while let Some(ch) = chars.next() {
        if let Some(q) = quote {
            if ch == q {
                quote = None;
            } else if ch == '\\' && q == '"' {
                match chars.peek().copied() {
                    Some(next) if next == '"' || next == '\\' => {
                        chars.next();
                        current.push(next);
                    }
                    _ => current.push('\\'),
                }
            } else {
                current.push(ch);
            }
            has_token = true;
            continue;
        }
        match ch {
            '"' | '\'' => {
                quote = Some(ch);
                has_token = true;
            }
            '\\' => {
                match chars.peek().copied() {
                    Some(next) if next.is_whitespace() || next == '"' || next == '\'' || next == '\\' => {
                        chars.next();
                        current.push(next);
                    }
                    _ => current.push('\\'),
                }
                has_token = true;
            }
            c if c.is_whitespace() => {
                if has_token {
                    args.push(std::mem::take(&mut current));
                    has_token = false;
                }
            }
            c => {
                current.push(c);
                has_token = true;
            }
        }
    }
    if let Some(q) = quote {
        return Err(format!("Unclosed {q} quote"));
    }
    if has_token {
        args.push(current);
    }
    if args.is_empty() {
        return Err("Enter omp arguments first".into());
    }
    Ok(args)
}

fn settings_card(ui: &mut Ui, pal: &Palette, title: &str, subtitle: &str, add: impl FnOnce(&mut Ui)) {
    egui::Frame::new()
        .fill(Color32::from_rgba_unmultiplied(17, 16, 26, 235))
        .stroke(Stroke::new(1.0, pal.line))
        .corner_radius(CornerRadius::same(17))
        .inner_margin(Margin::symmetric(22, 18))
        .show(ui, |ui| {
            let w = ui.available_width();
            ui.set_width(w);
            ui.add(egui::Label::new(RichText::new(title).font(pal.display(18.0)).color(pal.text)));
            if !subtitle.is_empty() {
                ui.add_space(4.0);
                widgets::paragraph(ui, subtitle, 12.4, pal.muted, w);
            }
            ui.add_space(14.0);
            add(ui);
        });
    ui.add_space(14.0);
}

fn setting_line(ui: &mut Ui, pal: &Palette, title: &str, desc: &str, control: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        // Account for horizontal item spacing explicitly; inheriting it on top of the
        // computed left/right widths made every row ~10 px wider than the card, so each
        // subsequent card expanded the settings column past the window edge.
        let gap = ui.spacing().item_spacing.x;
        ui.spacing_mut().item_spacing.x = 0.0;
        let right_w = 300.0;
        let left_w = (ui.available_width() - right_w - 18.0).max(180.0);
        ui.allocate_ui_with_layout(Vec2::new(left_w, 0.0), egui::Layout::top_down(Align::Min), |ui| {
            ui.set_width(left_w);
            ui.add(egui::Label::new(RichText::new(title).size(13.3).color(pal.text)));
            if !desc.is_empty() {
                ui.add_space(3.0);
                widgets::paragraph(ui, desc, 12.0, pal.muted, left_w);
            }
        });
        ui.add_space(18.0);
        ui.allocate_ui_with_layout(Vec2::new(right_w, 0.0), egui::Layout::top_down(Align::Max), |ui| {
            ui.spacing_mut().item_spacing.x = gap;
            ui.set_width(right_w);
            ui.with_layout(egui::Layout::right_to_left(Align::Center), control);
        });
    });
    ui.add_space(11.0);
    ui.separator();
    ui.add_space(9.0);
}

fn tab_button(ui: &mut Ui, _pal: &Palette, label: &str, active: bool) -> egui::Response {
    let pal = ui.palette();
    let font = FontId::new(13.4, egui::FontFamily::Proportional);
    let w = ui
        .painter()
        .layout_no_wrap(label.to_string(), font.clone(), pal.text)
        .size()
        .x
        + 34.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 36.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    if active {
        ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.accent, 30));
        ui.painter().rect_stroke(rect, CornerRadius::same(10), Stroke::new(1.0, alpha(pal.accent, 110)), StrokeKind::Inside);
    } else if hover > 0.0 {
        ui.painter().rect_filled(rect, CornerRadius::same(10), alpha(pal.surface3, (hover * 180.0) as u8));
    }
    let color = if active || resp.hovered() { pal.text } else { pal.muted };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, color);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

/// Shared pill button used by the Agents and Integrations pages.
pub fn segment_button_pub(ui: &mut Ui, pal: &Palette, label: &str, active: bool) -> egui::Response {
    segment_button(ui, pal, label, active)
}

fn segment_button(ui: &mut Ui, pal: &Palette, label: &str, active: bool) -> egui::Response {
    let font = FontId::new(12.0, egui::FontFamily::Proportional);
    let w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal.text).size().x + 24.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    if active {
        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.accent, 42));
        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, alpha(pal.accent, 140)), StrokeKind::Inside);
    } else {
        ui.painter().rect_filled(rect, CornerRadius::same(8), alpha(pal.surface2, (170.0 + hover * 60.0) as u8));
        ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, pal.line), StrokeKind::Inside);
    }
    let color = if active || resp.hovered() { pal.text } else { pal.text2 };
    let g = ui.painter().layout_no_wrap(label.to_string(), font, color);
    ui.painter().galley(rect.center() - g.size() / 2.0, g, color);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn swatch(ui: &mut Ui, pal: &Palette, color: Color32, label: &str, active: bool) -> egui::Response {
    let font = FontId::new(11.6, egui::FontFamily::Proportional);
    let w = ui.painter().layout_no_wrap(label.to_string(), font.clone(), pal.text).size().x + 44.0;
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());
    let hover = ui.ctx().animate_bool_with_time(resp.id.with("h"), resp.hovered(), 0.12);
    ui.painter().rect_filled(rect, CornerRadius::same(8), if active { alpha(color, 28) } else { alpha(pal.surface2, (170.0 + hover * 60.0) as u8) });
    ui.painter().rect_stroke(rect, CornerRadius::same(8), Stroke::new(1.0, if active { alpha(color, 160) } else { pal.line }), StrokeKind::Inside);
    ui.painter().circle_filled(egui::Pos2::new(rect.left() + 16.0, rect.center().y), 6.0, color);
    let g = ui.painter().layout_no_wrap(label.to_string(), font, if active { pal.text } else { pal.text2 });
    ui.painter().galley(egui::Pos2::new(rect.left() + 28.0, rect.center().y - g.size().y / 2.0), g, pal.text2);
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    resp
}

fn pretty_json_value(v: &Value) -> String {
    match v {
        Value::Null => String::new(),
        other => serde_json::to_string_pretty(other).unwrap_or_else(|_| other.to_string()),
    }
}

fn json_summary(v: &Value, ty: &str, lang: Lang) -> String {
    match v {
        Value::Array(a) => format!("[ {} {} ]", a.len(), tr(lang, "items", "项", "項")),
        Value::Object(o) => format!("{{ {} {} }}", o.len(), tr(lang, "keys", "键", "鍵")),
        Value::Null => {
            if ty == "array" {
                "[]".into()
            } else {
                "{}".into()
            }
        }
        other => truncate_str(&other.to_string(), 26),
    }
}

fn validate_json_text(text: &str, ty: &str, lang: Lang) -> Result<(), String> {
    if text.trim().is_empty() {
        return Err(tr(lang, "empty value", "值为空", "值為空").into());
    }
    let parsed: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    if ty == "array" && !parsed.is_array() {
        return Err(tr(lang, "expected a JSON array", "需要 JSON 数组", "需要 JSON 陣列").into());
    }
    if ty == "record" && !parsed.is_object() {
        return Err(tr(lang, "expected a JSON object", "需要 JSON 对象", "需要 JSON 物件").into());
    }
    Ok(())
}

fn json_field_button(ui: &mut Ui, pal: &Palette, label: &str, open: bool, enabled: bool) -> egui::Response {
    let (rect, resp) = ui.allocate_exact_size(
        Vec2::new(206.0, 34.0),
        if enabled { Sense::click() } else { Sense::hover() },
    );
    let hover = ui
        .ctx()
        .animate_bool_with_time(resp.id.with("jh"), resp.hovered() && enabled, 0.12);
    let stroke = if open || hover > 0.0 {
        alpha(pal.accent, if open { 140 } else { (hover * 110.0) as u8 })
    } else {
        pal.line
    };
    ui.painter().rect_filled(rect, CornerRadius::same(9), Color32::from_rgb(11, 10, 18));
    ui.painter().rect_stroke(
        rect,
        CornerRadius::same(9),
        Stroke::new(1.0, stroke),
        StrokeKind::Inside,
    );
    let chev = egui::Rect::from_min_size(Pos2::new(rect.right() - 22.0, rect.center().y - 6.0), Vec2::splat(12.0));
    paint_icon(ui.painter(), chev, if open { Icon::ChevronDown } else { Icon::ChevronRight }, pal.muted);
    let max_w = (rect.width() - 38.0).max(24.0);
    let font = pal.mono(11.6);
    let mut fitted = label.to_string();
    if ui.painter().layout_no_wrap(fitted.clone(), font.clone(), pal.text2).size().x > max_w {
        let mut chars: Vec<char> = label.chars().collect();
        while chars.len() > 1 {
            chars.pop();
            let cand = format!("{}…", chars.iter().collect::<String>());
            if ui
                .painter()
                .layout_no_wrap(cand.clone(), font.clone(), pal.text2)
                .size()
                .x
                <= max_w
            {
                fitted = cand;
                break;
            }
            fitted = cand;
        }
    }
    let g = ui.painter().layout_no_wrap(fitted, font, pal.text2);
    ui.painter().galley(
        Pos2::new(rect.left() + 11.0, rect.center().y - g.size().y / 2.0),
        g,
        pal.text2,
    );
    if resp.hovered() && enabled {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    let _ = pal;
    resp
}

fn find_search_matches(text: &str, query: &str) -> Vec<(usize, usize)> {
    let needle = query.trim();
    if needle.is_empty() {
        return Vec::new();
    }
    let haystack = text.to_ascii_lowercase();
    let needle = needle.to_ascii_lowercase();
    haystack
        .match_indices(&needle)
        .map(|(start, matched)| (start, start + matched.len()))
        .collect()
}

fn apply_search_highlights(
    job: &mut egui::text::LayoutJob,
    text: &str,
    matches: &[(usize, usize)],
    current: Option<usize>,
    pal: &Palette,
) {
    if matches.is_empty() {
        return;
    }
    let wrap = job.wrap;
    let mut out = egui::text::LayoutJob { wrap, ..Default::default() };
    for section in &job.sections {
        let start = section.byte_range.start.0.min(text.len());
        let end = section.byte_range.end.0.min(text.len());
        if start >= end {
            continue;
        }
        let mut pos = start;
        for (match_index, &(match_start, match_end)) in matches.iter().enumerate() {
            let (match_start, match_end) = (match_start.min(text.len()), match_end.min(text.len()));
            if match_end <= pos || match_start >= end {
                continue;
            }
            let from = match_start.max(pos);
            let to = match_end.min(end);
            if from > pos {
                out.append(&text[pos..from], 0.0, section.format.clone());
            }
            let mut format = section.format.clone();
            if current == Some(match_index) {
                format.background = pal.amber;
                format.color = Color32::from_rgb(20, 18, 28);
            } else {
                format.background = alpha(pal.amber, 70);
            }
            out.append(&text[from..to], 0.0, format);
            pos = to;
        }
        if pos < end {
            out.append(&text[pos..end], 0.0, section.format.clone());
        }
    }
    *job = out;
}

fn truncate_str(s: &str, max: usize) -> String {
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
    use super::{apply_search_highlights, find_search_matches, split_cli_args};
    use crate::theme::Palette;
    use eframe::egui::text::{LayoutJob, TextFormat};

    #[test]
    fn cli_args_preserve_quotes_and_escapes() {
        assert_eq!(split_cli_args("worktree list --json").unwrap(), vec!["worktree", "list", "--json"]);
        assert_eq!(
            split_cli_args("agents unpack --dir \"C:\\My Agents\\out\"").unwrap(),
            vec!["agents", "unpack", "--dir", "C:\\My Agents\\out"]
        );
        assert_eq!(split_cli_args("share 'hello world'").unwrap(), vec!["share", "hello world"]);
        assert!(split_cli_args("share 'unclosed").is_err());
        assert!(split_cli_args("   ").is_err());
    }

    #[test]
    fn finds_search_matches_case_insensitively() {
        let text = "model: Foo\nmodel: foo\nother: model";
        let matches = find_search_matches(text, "MODEL");
        assert_eq!(matches.len(), 3);
        assert_eq!(&text[matches[0].0..matches[0].1], "model");
        assert_eq!(&text[matches[1].0..matches[1].1], "model");
        assert!(find_search_matches(text, "  ").is_empty());
    }

    #[test]
    fn search_highlight_splits_existing_syntax_sections() {
        let pal = Palette::new("violet", "plain");
        let text = "model: Foo\nmodel: foo";
        let mut job = LayoutJob::default();
        job.append(text, 0.0, TextFormat::default());
        let matches = find_search_matches(text, "model");
        apply_search_highlights(&mut job, text, &matches, Some(1), &pal);
        assert_eq!(job.text, text);
        assert!(job.sections.iter().any(|s| s.format.background == pal.amber));
        assert!(job
            .sections
            .iter()
            .any(|s| s.format.background == crate::theme::alpha(pal.amber, 70)));
    }
}
