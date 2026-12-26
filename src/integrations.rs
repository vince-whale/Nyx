//! Integrations page: MCP servers, plugins, marketplace, Skillshare skills and credentials.
use crate::app::{NyxApp, ToastKind};
use crate::config::pretty_path;
use crate::i18n::tr;
use crate::theme::alpha;
use crate::widgets::{self, badge, button, button_icon, ButtonKind, Icon};
use crate::smooth_text::SmoothTextEdit as TextEdit;
use eframe::egui::{
    self, Align, Color32, CornerRadius, Margin, RichText, ScrollArea, Stroke, Ui,
};
use serde_json::{json, Value};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum IntegrationsTab {
    #[default]
    Mcp,
    Plugins,
    Marketplace,
    Skills,
    Credentials,
}

pub struct McpServerRow {
    pub name: String,
    pub scope: String,
    pub summary: String,
    pub enabled: bool,
}

pub struct IntegrationsState {
    pub tab: IntegrationsTab,
    pub loaded_mcp: bool,
    pub mcp_rows: Vec<McpServerRow>,
    pub mcp_loading: bool,
    pub mcp_error: Option<String>,
    pub mcp_new_name: String,
    pub mcp_new_command: String,
    pub mcp_new_args: String,
    pub plugins_npm: Vec<Value>,
    pub plugins_marketplace: Vec<Value>,
    pub plugins_loading: bool,
    pub plugins_error: Option<String>,
    pub plugins_loaded: bool,
    pub plugin_install: String,
    pub marketplace_text: String,
    pub marketplace_loading: bool,
    pub marketplace_source: String,
    pub marketplace_install: String,
    pub skills: Vec<Value>,
    pub skills_loading: bool,
    pub skills_loaded: bool,
    pub skills_error: Option<String>,
    pub skill_query: String,
    pub skill_results: Vec<Value>,
    pub skill_searching: bool,
    pub skill_search_done: bool,
    pub skill_error: Option<String>,
    pub cred_path: String,
    pub cred_busy: bool,
    pub cred_status: Option<String>,
    pub secrets: Vec<(String, String)>,
    pub secrets_loading: bool,
    pub secrets_loaded: bool,
    pub secret_name: String,
    pub secret_value: String,
    pub secrets_status: Option<String>,
}

impl Default for IntegrationsState {
    fn default() -> Self {
        Self {
            tab: IntegrationsTab::default(),
            loaded_mcp: false,
            mcp_rows: Vec::new(),
            mcp_loading: false,
            mcp_error: None,
            mcp_new_name: String::new(),
            mcp_new_command: String::new(),
            mcp_new_args: String::new(),
            plugins_npm: Vec::new(),
            plugins_marketplace: Vec::new(),
            plugins_loading: false,
            plugins_error: None,
            plugins_loaded: false,
            plugin_install: String::new(),
            marketplace_text: String::new(),
            marketplace_loading: false,
            marketplace_source: String::new(),
            marketplace_install: String::new(),
            skills: Vec::new(),
            skills_loading: false,
            skills_loaded: false,
            skills_error: None,
            skill_query: String::new(),
            skill_results: Vec::new(),
            skill_searching: false,
            skill_search_done: false,
            skill_error: None,
            cred_path: String::new(),
            cred_busy: false,
            cred_status: None,
            secrets: Vec::new(),
            secrets_loading: false,
            secrets_loaded: false,
            secret_name: String::new(),
            secret_value: String::new(),
            secrets_status: None,
        }
    }
}

impl NyxApp {
    pub fn load_integrations(&mut self, ctx: &egui::Context) {
        if !self.integrations.loaded_mcp {
            self.load_mcp_configs();
        }
        if self.settings.omp_all.is_empty() && !self.settings.omp_loading && self.settings.omp_error.is_none() {
            self.spawn_omp_config(ctx);
        }
        if !self.integrations.plugins_loaded && !self.integrations.plugins_loading {
            self.refresh_plugins(ctx);
        }
        if !self.integrations.skills_loaded && !self.integrations.skills_loading {
            self.refresh_skills(ctx);
        }
        if self.integrations.marketplace_text.is_empty() && !self.integrations.marketplace_loading {
            self.refresh_marketplace(ctx);
        }
        if self.integrations.cred_path.is_empty() {
            self.integrations.cred_path = pretty_path(&crate::config::nyx_dir().join("omp-credentials.json"));
        }
    }

    fn refresh_plugins(&mut self, ctx: &egui::Context) {
        self.integrations.plugins_loading = true;
        self.integrations.plugins_error = None;
        self.spawn_cli_value(ctx, "plugins_list", vec!["plugin".into(), "list".into(), "--json".into()], 25);
    }

    fn refresh_skills(&mut self, ctx: &egui::Context) {
        self.integrations.skills_loading = true;
        self.integrations.skills_error = None;
        self.spawn_cli_value(ctx, "skills_list", vec!["skill".into(), "list".into(), "--json".into()], 25);
    }

    fn refresh_marketplace(&mut self, ctx: &egui::Context) {
        self.integrations.marketplace_loading = true;
        self.integrations.marketplace_text.clear();
        self.spawn_cli_text(
            ctx,
            "marketplace_list",
            vec!["plugin".into(), "marketplace".into(), "list".into()],
            25,
        );
    }

    fn mcp_paths(&self) -> Vec<(String, PathBuf)> {
        let user = self.agent_dir.join("mcp.json");
        let project = self.session_cwd.join(".omp").join("mcp.json");
        vec![("user".to_string(), user), ("project".to_string(), project)]
    }

    pub fn load_mcp_configs(&mut self) {
        self.integrations.loaded_mcp = true;
        self.integrations.mcp_loading = false;
        self.integrations.mcp_error = None;
        let mut rows = Vec::new();
        for (scope, path) in self.mcp_paths() {
            let text = match std::fs::read_to_string(&path) {
                Ok(t) => t,
                Err(_) => continue,
            };
            let parsed: Value = match serde_json::from_str(&text) {
                Ok(v) => v,
                Err(e) => {
                    self.integrations.mcp_error = Some(format!("{}: invalid JSON ({e})", pretty_path(&path)));
                    continue;
                }
            };
            let Some(servers) = parsed.get("mcpServers").and_then(Value::as_object) else {
                continue;
            };
            for (name, entry) in servers {
                let kind = entry.get("type").and_then(Value::as_str).unwrap_or("stdio");
                let summary = if let Some(url) = entry.get("url").and_then(Value::as_str) {
                    format!("{kind} · {url}")
                } else {
                    let cmd = entry.get("command").and_then(Value::as_str).unwrap_or("");
                    let args: Vec<&str> = entry
                        .get("args")
                        .and_then(Value::as_array)
                        .map(|a| a.iter().filter_map(Value::as_str).collect())
                        .unwrap_or_default();
                    if args.is_empty() {
                        format!("{kind} · {cmd}")
                    } else {
                        format!("{kind} · {cmd} {}", args.join(" "))
                    }
                };
                let enabled = entry.get("enabled").and_then(Value::as_bool).unwrap_or(true);
                rows.push(McpServerRow {
                    name: name.clone(),
                    scope: scope.clone(),
                    summary,
                    enabled,
                });
            }
        }
        self.integrations.mcp_rows = rows;
    }

    fn write_mcp_servers(&mut self, scope: &str, servers: Value) -> Result<(), String> {
        let path = if scope == "project" {
            self.session_cwd.join(".omp").join("mcp.json")
        } else {
            self.agent_dir.join("mcp.json")
        };
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
        }
        let mut doc = std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .unwrap_or_else(|| json!({"mcpServers": {}}));
        if !doc.get("mcpServers").map(Value::is_object).unwrap_or(false) {
            doc["mcpServers"] = json!({});
        }
        doc["mcpServers"] = servers;
        let text = serde_json::to_string_pretty(&doc).map_err(|e| e.to_string())?;
        std::fs::write(&path, text).map_err(|e| format!("write {}: {e}", path.display()))
    }

    fn mcp_servers_doc(&self, scope: &str) -> Value {
        let path = if scope == "project" {
            self.session_cwd.join(".omp").join("mcp.json")
        } else {
            self.agent_dir.join("mcp.json")
        };
        std::fs::read_to_string(&path)
            .ok()
            .and_then(|t| serde_json::from_str::<Value>(&t).ok())
            .and_then(|d| d.get("mcpServers").cloned())
            .filter(Value::is_object)
            .unwrap_or_else(|| json!({}))
    }

    fn add_mcp_server(&mut self, scope: &str, name: &str, entry: Value) {
        let mut servers = self.mcp_servers_doc(scope);
        if let Some(obj) = servers.as_object_mut() {
            obj.insert(name.to_string(), entry);
        }
        match self.write_mcp_servers(scope, servers) {
            Ok(_) => {
                self.toast(format!("MCP server '{name}' added"), ToastKind::Success);
                self.load_mcp_configs();
            }
            Err(e) => self.toast(e, ToastKind::Error),
        }
    }

    fn remove_mcp_server(&mut self, scope: &str, name: &str) {
        let mut servers = self.mcp_servers_doc(scope);
        if let Some(obj) = servers.as_object_mut() {
            obj.remove(name);
        }
        match self.write_mcp_servers(scope, servers) {
            Ok(_) => {
                self.toast(format!("MCP server '{name}' removed"), ToastKind::Success);
                self.load_mcp_configs();
            }
            Err(e) => self.toast(e, ToastKind::Error),
        }
    }

    pub fn render_integrations_page(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        ScrollArea::vertical().id_salt("integrations-page").auto_shrink([false, false]).show(ui, |ui| {
            ui.add_space(26.0);
            crate::pages::page_column(ui, 1140.0, |ui| {
                let header_w = ui.available_width();
                ui.horizontal(|ui| {
                    ui.vertical(|ui| {
                        ui.set_max_width((header_w - 150.0).max(240.0));
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Integrations", "集成", "整合")).font(pal.display(33.0)).color(pal.text)));
                        ui.add_space(4.0);
                        widgets::paragraph(
                            ui,
                            tr(
                                lang,
                                "MCP servers, omp plugins, the marketplace, Skillshare skills, credentials and desktop control.",
                                "MCP 服务器、omp 插件、插件市场、Skillshare 技能、凭据与桌面控制。",
                                "MCP 伺服器、omp 外掛、外掛市集、Skillshare 技能、憑證與桌面控制。",
                            ),
                            13.2,
                            pal.muted,
                            820.0,
                        );
                    });
                    ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                        if button_icon(ui, Some(Icon::Refresh), tr(lang, "Refresh", "刷新", "重新整理"), ButtonKind::Secondary, true).clicked() {
                            self.integrations.loaded_mcp = false;
                            self.integrations.plugins_loaded = false;
                            self.integrations.skills_loaded = false;
                            self.integrations.marketplace_text.clear();
                            self.load_integrations(ctx);
                        }
                    });
                });
                ui.add_space(14.0);
                ui.horizontal_wrapped(|ui| {
                    for (tab, en, cn, tw) in [
                        (IntegrationsTab::Mcp, "MCP", "MCP", "MCP"),
                        (IntegrationsTab::Plugins, "Plugins", "插件", "外掛"),
                        (IntegrationsTab::Marketplace, "Marketplace", "插件市场", "外掛市集"),
                        (IntegrationsTab::Skills, "Skills", "技能", "技能"),
                        (IntegrationsTab::Credentials, "Credentials", "凭据", "憑證"),
                    ] {
                        let active = self.integrations.tab == tab;
                        if crate::settings::segment_button_pub(ui, &pal, tr(lang, en, cn, tw), active).clicked() {
                            self.integrations.tab = tab;
                        }
                    }
                });
                ui.add_space(14.0);
                match self.integrations.tab {
                    IntegrationsTab::Mcp => self.render_mcp_tab(ui, ctx),
                    IntegrationsTab::Plugins => self.render_plugins_tab(ui, ctx),
                    IntegrationsTab::Marketplace => self.render_marketplace_tab(ui, ctx),
                    IntegrationsTab::Skills => self.render_skills_tab(ui, ctx),
                    IntegrationsTab::Credentials => self.render_credentials_tab(ui, ctx),
                }
                ui.add_space(24.0);
            });
        });
    }

    fn render_mcp_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        // Desktop control toggle uses omp's computer.enabled config key.
        if let Some(v) = self.settings.omp_all.get("computer.enabled") {
            let mut on = v.get("value").and_then(Value::as_bool).unwrap_or(false);
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(13))
                .inner_margin(Margin::symmetric(16, 12))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Desktop control (computer use)", "桌面控制（computer use）", "桌面控制（computer use）")).size(13.2).color(pal.text)));
                            ui.add(egui::Label::new(RichText::new("omp config: computer.enabled").font(pal.mono(10.4)).color(pal.dim)));
                        });
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if widgets::switch(ui, &mut on, !self.settings.omp_saving.contains("computer.enabled")).changed() {
                                self.spawn_set_setting(ctx, "computer.enabled".into(), Some(on.to_string()));
                            }
                        });
                    });
                });
            ui.add_space(10.0);
        }
        ui.add(egui::Label::new(RichText::new(tr(lang, "MCP servers", "MCP 服务器", "MCP 伺服器")).font(pal.display(17.0)).color(pal.text)));
        ui.add_space(3.0);
        widgets::paragraph(
            ui,
            tr(
                lang,
                "Read from ~/.omp/agent/mcp.json (user) and <workspace>/.omp/mcp.json (project). Changes apply to the next session.",
                "读取自 ~/.omp/agent/mcp.json（用户）与 <workspace>/.omp/mcp.json（项目）。更改在下个会话生效。",
                "讀取自 ~/.omp/agent/mcp.json（使用者）與 <workspace>/.omp/mcp.json（專案）。變更在下個工作階段生效。",
            ),
            11.8,
            pal.muted,
            ui.available_width(),
        );
        ui.add_space(8.0);
        if let Some(err) = self.integrations.mcp_error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
            ui.add_space(4.0);
        }
        if self.integrations.mcp_rows.is_empty() {
            egui::Frame::new()
                .fill(alpha(pal.surface, 150))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(tr(lang, "No MCP servers configured yet.", "尚未配置 MCP 服务器。", "尚未設定 MCP 伺服器。")).size(12.4).color(pal.muted)));
                });
        }
        let rows: Vec<(String, String, String, bool)> = self
            .integrations
            .mcp_rows
            .iter()
            .map(|r| (r.name.clone(), r.scope.clone(), r.summary.clone(), r.enabled))
            .collect();
        for (name, scope, summary, enabled) in rows {
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(&name).size(13.2).color(pal.text)));
                                badge(ui, &scope, if scope == "project" { pal.accent2 } else { pal.blue });
                                if !enabled {
                                    badge(ui, tr(lang, "DISABLED", "已禁用", "已停用"), pal.amber);
                                }
                            });
                            ui.add(egui::Label::new(RichText::new(summary).font(pal.mono(10.6)).color(pal.muted)).truncate());
                        });
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Remove", "移除", "移除"), ButtonKind::Danger, true).clicked() {
                                self.remove_mcp_server(&scope, &name);
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
        ui.add_space(8.0);
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(13))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(tr(lang, "Add stdio server (user scope)", "添加 stdio 服务器（用户级）", "新增 stdio 伺服器（使用者層級）")).size(12.6).color(pal.text2)));
                ui.add_space(6.0);
                let full_w = ui.available_width();
                let gap = ui.spacing().item_spacing.x;
                let field_w = ((full_w - gap) / 2.0).max(120.0);
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.mcp_new_name)
                            .id_salt("mcp-new-name")
                            .desired_width(field_w)
                            .font(pal.mono(12.0))
                            .hint_text(RichText::new(tr(lang, "Server name", "服务器名称", "伺服器名稱")).color(pal.dim)),
                    );
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.mcp_new_command)
                            .id_salt("mcp-new-cmd")
                            .desired_width(field_w)
                            .font(pal.mono(12.0))
                            .hint_text(RichText::new(tr(lang, "Command (npx, uvx…)", "命令（npx、uvx…）", "命令（npx、uvx…）")).color(pal.dim)),
                    );
                });
                ui.add_space(5.0);
                ui.horizontal(|ui| {
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.mcp_new_args)
                            .id_salt("mcp-new-args")
                            .desired_width((full_w - 78.0).max(120.0))
                            .font(pal.mono(12.0))
                            .hint_text(RichText::new(tr(lang, "Arguments (space separated)", "参数（空格分隔）", "參數（空格分隔）")).color(pal.dim)),
                    );
                    let can_add = !self.integrations.mcp_new_name.trim().is_empty()
                        && !self.integrations.mcp_new_command.trim().is_empty();
                    if button(ui, tr(lang, "Add", "添加", "新增"), ButtonKind::Primary, can_add).clicked() {
                        let name = self.integrations.mcp_new_name.trim().to_string();
                        let cmd = self.integrations.mcp_new_command.trim().to_string();
                        let args: Vec<String> = self
                            .integrations
                            .mcp_new_args
                            .split_whitespace()
                            .map(str::to_string)
                            .collect();
                        let entry = json!({"type": "stdio", "command": cmd, "args": args});
                        self.add_mcp_server("user", &name, entry);
                        self.integrations.mcp_new_name.clear();
                        self.integrations.mcp_new_command.clear();
                        self.integrations.mcp_new_args.clear();
                    }
                });
            });
    }

    fn render_plugins_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if let Some(err) = self.integrations.plugins_error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
            ui.add_space(4.0);
        }
        if self.integrations.plugins_loading {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 14.0);
                ui.add(egui::Label::new(RichText::new(tr(lang, "Reading plugins…", "正在读取插件…", "正在讀取外掛…")).size(11.8).color(pal.muted)));
            });
        }
        let npm = self.integrations.plugins_npm.clone();
        let market = self.integrations.plugins_marketplace.clone();
        if npm.is_empty() && market.is_empty() && !self.integrations.plugins_loading {
            egui::Frame::new()
                .fill(alpha(pal.surface, 150))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::same(14))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.add(egui::Label::new(RichText::new(tr(lang, "No plugins installed.", "没有已安装的插件。", "沒有已安裝的外掛。")).size(12.4).color(pal.muted)));
                });
            ui.add_space(8.0);
        }
        for p in &npm {
            let label = p
                .as_str()
                .map(str::to_string)
                .or_else(|| p.get("name").and_then(Value::as_str).map(str::to_string))
                .or_else(|| p.get("spec").and_then(Value::as_str).map(str::to_string))
                .unwrap_or_else(|| p.to_string());
            let uninstall = p
                .get("name")
                .and_then(Value::as_str)
                .unwrap_or(&label)
                .to_string();
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        badge(ui, "npm", pal.blue);
                        ui.add(egui::Label::new(RichText::new(label).size(12.6).color(pal.text)).truncate());
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Uninstall", "卸载", "解除安裝"), ButtonKind::Danger, true).clicked() {
                                self.spawn_cli_action(ctx, "plugin_action", vec!["plugin".into(), "uninstall".into(), uninstall.clone()]);
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
        for p in &market {
            let id = p.get("id").and_then(Value::as_str).unwrap_or("plugin").to_string();
            let scope = p.get("scope").and_then(Value::as_str).unwrap_or("user").to_string();
            let version = p
                .get("entries")
                .and_then(Value::as_array)
                .and_then(|a| a.first())
                .and_then(|e| e.get("version"))
                .and_then(Value::as_str)
                .unwrap_or("")
                .to_string();
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(12))
                .inner_margin(Margin::symmetric(14, 10))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        badge(ui, "marketplace", pal.accent2);
                        badge(ui, &scope, pal.dim);
                        let label = if version.is_empty() { id.clone() } else { format!("{id} · {version}") };
                        ui.add(egui::Label::new(RichText::new(label).size(12.6).color(pal.text)).truncate());
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Uninstall", "卸载", "解除安裝"), ButtonKind::Danger, true).clicked() {
                                self.spawn_cli_action(ctx, "plugin_action", vec!["plugin".into(), "uninstall".into(), id.clone()]);
                            }
                        });
                    });
                });
            ui.add_space(6.0);
        }
        ui.add_space(6.0);
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(13))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(tr(lang, "Install plugin", "安装插件", "安裝外掛")).size(12.6).color(pal.text2)));
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 110.0).max(140.0);
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.plugin_install)
                            .id_salt("plugin-install")
                            .desired_width(w)
                            .font(pal.mono(12.0))
                            .hint_text(RichText::new(tr(lang, "npm package, git URL, or name@marketplace", "npm 包、git 地址或 name@marketplace", "npm 套件、git 位址或 name@marketplace")).color(pal.dim)),
                    );
                    if button(ui, tr(lang, "Install", "安装", "安裝"), ButtonKind::Primary, !self.integrations.plugin_install.trim().is_empty()).clicked() {
                        let spec = self.integrations.plugin_install.trim().to_string();
                        self.spawn_cli_action(ctx, "plugin_action", vec!["plugin".into(), "install".into(), spec]);
                        self.integrations.plugin_install.clear();
                    }
                });
            });
    }

    fn render_marketplace_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        ui.horizontal(|ui| {
            ui.add(egui::Label::new(RichText::new(tr(lang, "Configured marketplaces", "已配置的插件市场", "已設定的外掛市集")).font(pal.display(16.0)).color(pal.text)));
            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                if button(ui, tr(lang, "Browse plugins", "浏览插件", "瀏覽外掛"), ButtonKind::Secondary, true).clicked() {
                    self.integrations.marketplace_loading = true;
                    self.integrations.marketplace_text.clear();
                    self.spawn_cli_text(
                        ctx,
                        "marketplace_discover",
                        vec!["plugin".into(), "discover".into()],
                        40,
                    );
                }
                if button(ui, tr(lang, "Update catalogs", "更新目录", "更新目錄"), ButtonKind::Secondary, true).clicked() {
                    self.spawn_cli_action(
                        ctx,
                        "marketplace_action",
                        vec!["plugin".into(), "marketplace".into(), "update".into()],
                    );
                }
            });
        });
        ui.add_space(8.0);
        egui::Frame::new()
            .fill(Color32::from_rgb(10, 9, 16))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(11))
            .inner_margin(Margin::same(12))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                if self.integrations.marketplace_loading {
                    ui.horizontal(|ui| {
                        widgets::spinner(ui, 14.0);
                        ui.add(egui::Label::new(RichText::new(tr(lang, "Loading marketplace…", "正在加载插件市场…", "正在載入外掛市集…")).size(11.8).color(pal.muted)));
                    });
                } else {
                    ScrollArea::vertical().id_salt("marketplace-output").max_height(280.0).auto_shrink([false, false]).show(ui, |ui| {
                        ui.add(egui::Label::new(RichText::new(strip_ansi(&self.integrations.marketplace_text)).font(pal.mono(11.0)).color(pal.text2)).selectable(true));
                    });
                }
            });
        ui.add_space(10.0);
        ui.horizontal_wrapped(|ui| {
            let w = (ui.available_width() - 240.0).clamp(160.0, 360.0);
            ui.add(
                TextEdit::singleline(&mut self.integrations.marketplace_source)
                    .id_salt("marketplace-source")
                    .desired_width(w)
                    .font(pal.mono(12.0))
                    .hint_text(RichText::new(tr(lang, "Marketplace source (git URL or path)", "插件市场来源（git 地址或路径）", "外掛市集來源（git 位址或路徑）")).color(pal.dim)),
            );
            if button(ui, tr(lang, "Add marketplace", "添加插件市场", "新增外掛市集"), ButtonKind::Primary, !self.integrations.marketplace_source.trim().is_empty()).clicked() {
                let src = self.integrations.marketplace_source.trim().to_string();
                self.spawn_cli_action(
                    ctx,
                    "marketplace_action",
                    vec!["plugin".into(), "marketplace".into(), "add".into(), src],
                );
                self.integrations.marketplace_source.clear();
            }
            let w2 = (ui.available_width() - 120.0).clamp(140.0, 280.0);
            ui.add(
                TextEdit::singleline(&mut self.integrations.marketplace_install)
                    .id_salt("marketplace-install")
                    .desired_width(w2)
                    .font(pal.mono(12.0))
                    .hint_text(RichText::new(tr(lang, "Install name@marketplace", "安装 name@marketplace", "安裝 name@marketplace")).color(pal.dim)),
            );
            if button(ui, tr(lang, "Install", "安装", "安裝"), ButtonKind::Secondary, !self.integrations.marketplace_install.trim().is_empty()).clicked() {
                let spec = self.integrations.marketplace_install.trim().to_string();
                self.spawn_cli_action(ctx, "plugin_action", vec!["plugin".into(), "install".into(), spec]);
                self.integrations.marketplace_install.clear();
            }
        });
    }

    fn render_skills_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        if let Some(err) = self.integrations.skills_error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
            ui.add_space(4.0);
        }
        ui.add(egui::Label::new(RichText::new(tr(lang, "Installed skills", "已安装技能", "已安裝技能")).font(pal.display(16.0)).color(pal.text)));
        ui.add_space(6.0);
        if self.integrations.skills_loading {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 14.0);
                ui.add(egui::Label::new(RichText::new(tr(lang, "Reading skills…", "正在读取技能…", "正在讀取技能…")).size(11.8).color(pal.muted)));
            });
        }
        let skills = self.integrations.skills.clone();
        if skills.is_empty() && !self.integrations.skills_loading {
            ui.add(egui::Label::new(RichText::new(tr(lang, "No skills installed.", "没有已安装的技能。", "沒有已安裝的技能。")).size(12.2).color(pal.muted)));
        }
        ScrollArea::vertical().id_salt("skills-installed").max_height(240.0).auto_shrink([false, false]).show(ui, |ui| {
            for s in &skills {
                let name = s.get("name").and_then(Value::as_str).unwrap_or("skill").to_string();
                let desc = s.get("description").and_then(Value::as_str).unwrap_or("").to_string();
                let source = s.get("source").and_then(Value::as_str).unwrap_or("").to_string();
                egui::Frame::new()
                    .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                    .stroke(Stroke::new(1.0, pal.line))
                    .corner_radius(CornerRadius::same(11))
                    .inner_margin(Margin::symmetric(12, 9))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.horizontal(|ui| {
                            ui.vertical(|ui| {
                                ui.horizontal(|ui| {
                                    ui.add(egui::Label::new(RichText::new(&name).size(12.8).color(pal.text)));
                                    if !source.is_empty() {
                                        badge(ui, &source, pal.dim);
                                    }
                                });
                                if !desc.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(truncate(&desc, 180)).size(11.2).color(pal.muted)).truncate());
                                }
                            });
                            ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                                if button(ui, tr(lang, "Uninstall", "卸载", "解除安裝"), ButtonKind::Danger, true).clicked() {
                                    self.spawn_cli_action(
                                        ctx,
                                        "skill_action",
                                        vec!["skill".into(), "uninstall".into(), "-g".into(), name.clone()],
                                    );
                                }
                            });
                        });
                    });
                ui.add_space(5.0);
            }
        });
        ui.add_space(10.0);
        ui.add(egui::Label::new(RichText::new(tr(lang, "Search Skillshare", "搜索 Skillshare", "搜尋 Skillshare")).font(pal.display(16.0)).color(pal.text)));
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            let w = (ui.available_width() - 120.0).max(160.0);
            let resp = ui.add(
                TextEdit::singleline(&mut self.integrations.skill_query)
                    .id_salt("skill-query")
                    .desired_width(w)
                    .hint_text(RichText::new(tr(lang, "Search skills…", "搜索技能…", "搜尋技能…")).color(pal.dim)),
            );
            let enter = resp.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if (button(ui, tr(lang, "Search", "搜索", "搜尋"), ButtonKind::Primary, !self.integrations.skill_query.trim().is_empty()).clicked() || enter)
                && !self.integrations.skill_query.trim().is_empty()
            {
                let q = self.integrations.skill_query.trim().to_string();
                self.integrations.skill_searching = true;
                self.integrations.skill_search_done = false;
                self.integrations.skill_error = None;
                self.spawn_cli_value(
                    ctx,
                    "skill_search",
                    vec!["skill".into(), "search".into(), q, "--json".into()],
                    40,
                );
            }
        });
        ui.add_space(6.0);
        if self.integrations.skill_searching {
            ui.horizontal(|ui| {
                widgets::spinner(ui, 14.0);
                ui.add(egui::Label::new(RichText::new(tr(lang, "Searching Skillshare…", "正在搜索 Skillshare…", "正在搜尋 Skillshare…")).size(11.8).color(pal.muted)));
            });
        }
        if let Some(err) = self.integrations.skill_error.clone() {
            ui.add(egui::Label::new(RichText::new(err).size(11.8).color(pal.red)));
        }
        let results = self.integrations.skill_results.clone();
        if self.integrations.skill_search_done && results.is_empty() {
            ui.add(egui::Label::new(RichText::new(tr(lang, "No matching skills.", "没有匹配的技能。", "沒有符合的技能。")).size(12.0).color(pal.muted)));
        }
        for r in &results {
            let name = r
                .get("name")
                .or_else(|| r.get("package"))
                .and_then(Value::as_str)
                .unwrap_or("skill")
                .to_string();
            let desc = r.get("description").and_then(Value::as_str).unwrap_or("").to_string();
            let version = r.get("version").and_then(Value::as_str).unwrap_or("").to_string();
            let spec = r
                .get("spec")
                .or_else(|| r.get("packageName"))
                .and_then(Value::as_str)
                .map(str::to_string)
                .unwrap_or_else(|| {
                    if name.starts_with('@') {
                        if version.is_empty() { name.clone() } else { format!("{name}@{version}") }
                    } else if let Some(owner) = r.get("owner").and_then(Value::as_str) {
                        format!("@{owner}/{name}")
                    } else {
                        name.clone()
                    }
                });
            egui::Frame::new()
                .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
                .stroke(Stroke::new(1.0, pal.line))
                .corner_radius(CornerRadius::same(11))
                .inner_margin(Margin::symmetric(12, 9))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        ui.vertical(|ui| {
                            ui.horizontal(|ui| {
                                ui.add(egui::Label::new(RichText::new(&name).size(12.8).color(pal.text)));
                                if !version.is_empty() {
                                    ui.add(egui::Label::new(RichText::new(&version).font(pal.mono(10.4)).color(pal.dim)));
                                }
                            });
                            if !desc.is_empty() {
                                ui.add(egui::Label::new(RichText::new(truncate(&desc, 180)).size(11.2).color(pal.muted)).truncate());
                            }
                        });
                        ui.with_layout(egui::Layout::right_to_left(Align::Center), |ui| {
                            if button(ui, tr(lang, "Install", "安装", "安裝"), ButtonKind::Secondary, true).clicked() {
                                self.spawn_cli_action(
                                    ctx,
                                    "skill_action",
                                    vec!["skill".into(), "install".into(), "-g".into(), "--yes".into(), spec.clone()],
                                );
                            }
                        });
                    });
                });
            ui.add_space(5.0);
        }
    }

    fn render_credentials_tab(&mut self, ui: &mut Ui, ctx: &egui::Context) {
        let pal = self.pal;
        let lang = self.lang;
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(13))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(tr(lang, "Provider credentials", "提供商凭据", "供應商憑證")).font(pal.display(16.0)).color(pal.text)));
                ui.add_space(4.0);
                widgets::paragraph(
                    ui,
                    tr(
                        lang,
                        "Export every stored API key and OAuth login with `omp auth export`, or merge a previously exported file with `omp auth import`. Keep exports secret.",
                        "使用 `omp auth export` 导出所有已保存的 API 密钥和 OAuth 登录，或用 `omp auth import` 合并之前导出的文件。请妥善保管导出文件。",
                        "使用 `omp auth export` 匯出所有已儲存的 API 金鑰和 OAuth 登入，或用 `omp auth import` 合併之前匯出的檔案。請妥善保管匯出檔案。",
                    ),
                    11.8,
                    pal.muted,
                    ui.available_width(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let w = (ui.available_width() - 220.0).max(160.0);
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.cred_path)
                            .id_salt("cred-path")
                            .desired_width(w)
                            .font(pal.mono(11.6))
                            .hint_text(RichText::new(tr(lang, "Path to export/import file", "导出/导入文件路径", "匯出/匯入檔案路徑")).color(pal.dim)),
                    );
                    if button(ui, tr(lang, "Export here", "导出到此处", "匯出到此處"), ButtonKind::Primary, !self.integrations.cred_busy && !self.integrations.cred_path.trim().is_empty()).clicked() {
                        self.integrations.cred_busy = true;
                        self.integrations.cred_status = None;
                        self.spawn_cli_text(ctx, "creds_export", vec!["auth".into(), "export".into()], 30);
                    }
                });
                ui.add_space(6.0);
                ui.horizontal(|ui| {
                    if button(ui, tr(lang, "Import from path", "从路径导入", "從路徑匯入"), ButtonKind::Secondary, !self.integrations.cred_busy && !self.integrations.cred_path.trim().is_empty()).clicked() {
                        let expanded = expand_home(self.integrations.cred_path.trim());
                        if !expanded.exists() {
                            self.integrations.cred_status = Some(format!("File not found: {}", expanded.display()));
                        } else {
                            self.integrations.cred_busy = true;
                            self.integrations.cred_status = None;
                            self.spawn_cli_text(
                                ctx,
                                "creds_import",
                                vec!["auth".into(), "import".into(), expanded.to_string_lossy().to_string()],
                                60,
                            );
                        }
                    }
                    if self.integrations.cred_busy {
                        widgets::spinner(ui, 14.0);
                    }
                });
                if let Some(status) = self.integrations.cred_status.clone() {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(status).size(11.8).color(pal.text2)));
                }
            });
        ui.add_space(10.0);
        if !self.integrations.secrets_loaded && !self.integrations.secrets_loading {
            self.integrations.secrets_loading = true;
            self.spawn_cli_text(ctx, "secrets_list", vec!["secrets".into(), "list".into()], 20);
        }
        egui::Frame::new()
            .fill(Color32::from_rgba_unmultiplied(14, 13, 22, 225))
            .stroke(Stroke::new(1.0, pal.line))
            .corner_radius(CornerRadius::same(13))
            .inner_margin(Margin::same(14))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.add(egui::Label::new(RichText::new(tr(lang, "Named secrets", "命名密钥", "命名密鑰")).font(pal.display(16.0)).color(pal.text)));
                ui.add_space(4.0);
                widgets::paragraph(
                    ui,
                    tr(
                        lang,
                        "Encrypted named values stored by omp (`omp secrets`). Values are sent over stdin and never shown again.",
                        "omp 保存的加密命名值（`omp secrets`）。值通过 stdin 写入，之后不会再次显示。",
                        "omp 儲存的加密命名值（`omp secrets`）。值透過 stdin 寫入，之後不會再次顯示。",
                    ),
                    11.8,
                    pal.muted,
                    ui.available_width(),
                );
                ui.add_space(8.0);
                ui.horizontal(|ui| {
                    let name_w = 180.0f32.min(ui.available_width() * 0.32);
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.secret_name)
                            .id_salt("secret-name")
                            .desired_width(name_w)
                            .font(pal.mono(11.6))
                            .hint_text(RichText::new(tr(lang, "Name", "名称", "名稱")).color(pal.dim)),
                    );
                    let val_w = (ui.available_width() - 200.0).clamp(140.0, 420.0);
                    ui.add(
                        TextEdit::singleline(&mut self.integrations.secret_value)
                            .id_salt("secret-value")
                            .desired_width(val_w)
                            .password(true)
                            .font(pal.mono(11.6))
                            .hint_text(RichText::new(tr(lang, "Secret value", "密钥值", "密鑰值")).color(pal.dim)),
                    );
                    if button(
                        ui,
                        tr(lang, "Save secret", "保存密钥", "儲存密鑰"),
                        ButtonKind::Primary,
                        !self.integrations.secret_name.trim().is_empty()
                            && !self.integrations.secret_value.is_empty(),
                    )
                    .clicked()
                    {
                        let name = self.integrations.secret_name.trim().to_string();
                        let value = std::mem::take(&mut self.integrations.secret_value);
                        self.integrations.secrets_status = None;
                        self.spawn_cli_text_stdin(
                            ctx,
                            "secret_add",
                            vec!["secrets".into(), "add".into(), name, "--stdin".into()],
                            30,
                            value,
                        );
                    }
                    if button(ui, tr(lang, "Refresh", "刷新", "重新整理"), ButtonKind::Ghost, !self.integrations.secrets_loading).clicked() {
                        self.integrations.secrets_loaded = false;
                        self.integrations.secrets_loading = true;
                        self.spawn_cli_text(ctx, "secrets_list", vec!["secrets".into(), "list".into()], 20);
                    }
                    if self.integrations.secrets_loading {
                        widgets::spinner(ui, 14.0);
                    }
                });
                ui.add_space(8.0);
                if self.integrations.secrets.is_empty() {
                    ui.add(egui::Label::new(
                        RichText::new(tr(lang, "No named secrets yet.", "还没有命名密钥。", "還沒有命名密鑰。"))
                            .size(11.8)
                            .color(pal.muted),
                    ));
                } else {
                    let secrets = self.integrations.secrets.clone();
                    for (name, meta) in secrets {
                        ui.horizontal(|ui| {
                            ui.add(egui::Label::new(RichText::new(&name).font(pal.mono(11.8)).color(pal.text)).selectable(true));
                            ui.add(egui::Label::new(RichText::new(meta).font(pal.mono(10.4)).color(pal.dim)));
                            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                                if button(ui, tr(lang, "Remove", "移除", "移除"), ButtonKind::Ghost, true).clicked() {
                                    self.spawn_cli_action(ctx, "secret_remove", vec!["secrets".into(), "rm".into(), name.clone()]);
                                }
                            });
                        });
                    }
                }
                if let Some(status) = self.integrations.secrets_status.clone() {
                    ui.add_space(6.0);
                    ui.add(egui::Label::new(RichText::new(status).size(11.4).color(pal.text2)));
                }
            });
    }

    // ---- CLI result handlers shared from extras.rs -------------------------

    pub(crate) fn handle_integrations_value(&mut self, _ctx: &egui::Context, tag: &str, result: Result<Value, String>) {
        match tag {
            "plugins_list" => {
                self.integrations.plugins_loading = false;
                self.integrations.plugins_loaded = true;
                match result {
                    Ok(v) => {
                        self.integrations.plugins_npm = v
                            .get("npm")
                            .and_then(Value::as_array)
                            .cloned()
                            .or_else(|| v.as_array().cloned())
                            .unwrap_or_default();
                        self.integrations.plugins_marketplace = v
                            .get("marketplace")
                            .and_then(Value::as_array)
                            .cloned()
                            .unwrap_or_default();
                        self.integrations.plugins_error = None;
                    }
                    Err(e) => self.integrations.plugins_error = Some(e),
                }
            }
            "skills_list" => {
                self.integrations.skills_loading = false;
                self.integrations.skills_loaded = true;
                match result {
                    Ok(v) => {
                        self.integrations.skills = v
                            .get("skills")
                            .and_then(Value::as_array)
                            .cloned()
                            .or_else(|| v.as_array().cloned())
                            .unwrap_or_default();
                        self.integrations.skills_error = None;
                    }
                    Err(e) => self.integrations.skills_error = Some(e),
                }
            }
            "skill_search" => {
                self.integrations.skill_searching = false;
                self.integrations.skill_search_done = true;
                match result {
                    Ok(v) => {
                        self.integrations.skill_results = v
                            .get("results")
                            .or_else(|| v.get("skills"))
                            .and_then(Value::as_array)
                            .cloned()
                            .or_else(|| v.as_array().cloned())
                            .unwrap_or_default();
                        self.integrations.skill_error = None;
                    }
                    Err(e) => {
                        self.integrations.skill_results.clear();
                        self.integrations.skill_error = Some(e);
                    }
                }
            }
            _ => {}
        }
    }

    pub(crate) fn handle_integrations_text(&mut self, ctx: &egui::Context, tag: &str, result: Result<String, String>) {
        match tag {
            "marketplace_list" | "marketplace_discover" => {
                self.integrations.marketplace_loading = false;
                match result {
                    Ok(text) => {
                        self.integrations.marketplace_text = text;
                    }
                    Err(e) => {
                        self.integrations.marketplace_text = format!("Error: {e}");
                    }
                }
            }
            "marketplace_action" => {
                match result {
                    Ok(msg) => {
                        if !msg.trim().is_empty() {
                            self.toast(msg, ToastKind::Success);
                        }
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
                self.refresh_marketplace(ctx);
                self.integrations.plugins_loaded = false;
                self.refresh_plugins(ctx);
            }
            "plugin_action" => {
                match result {
                    Ok(msg) => {
                        if !msg.trim().is_empty() {
                            self.toast(msg, ToastKind::Success);
                        }
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
                self.refresh_plugins(ctx);
            }
            "skill_action" => {
                match result {
                    Ok(msg) => {
                        if !msg.trim().is_empty() {
                            self.toast(msg, ToastKind::Success);
                        }
                    }
                    Err(e) => self.toast(e, ToastKind::Error),
                }
                self.refresh_skills(ctx);
            }
            "creds_export" => {
                self.integrations.cred_busy = false;
                match result {
                    Ok(secret) => {
                        let path = expand_home(self.integrations.cred_path.trim());
                        let write = (|| -> Result<(), String> {
                            if let Some(parent) = path.parent() {
                                std::fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
                            }
                            std::fs::write(&path, secret).map_err(|e| format!("write {}: {e}", path.display()))?;
                            #[cfg(unix)]
                            {
                                use std::os::unix::fs::PermissionsExt;
                                std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                                    .map_err(|e| format!("chmod {}: {e}", path.display()))?;
                            }
                            Ok(())
                        })();
                        match write {
                            Ok(_) => {
                                self.integrations.cred_status = Some(tr(
                                    self.lang,
                                    "Credentials exported. Keep this file secret.",
                                    "凭据已导出。请妥善保管此文件。",
                                    "憑證已匯出。請妥善保管此檔案。",
                                ).to_string());
                                self.toast(tr(self.lang, "Credentials exported", "凭据已导出", "憑證已匯出"), ToastKind::Success);
                            }
                            Err(e) => {
                                self.integrations.cred_status = Some(e.clone());
                                self.toast(e, ToastKind::Error);
                            }
                        }
                    }
                    Err(e) => {
                        self.integrations.cred_status = Some(e.clone());
                        self.toast(e, ToastKind::Error);
                    }
                }
            }
            "secrets_list" => {
                self.integrations.secrets_loading = false;
                self.integrations.secrets_loaded = true;
                match result {
                    Ok(text) => {
                        let mut rows = Vec::new();
                        for line in text.lines() {
                            if let Some((name, meta)) = line.split_once('\t') {
                                let name = name.trim();
                                if !name.is_empty() {
                                    rows.push((name.to_string(), meta.trim().to_string()));
                                }
                            }
                        }
                        self.integrations.secrets = rows;
                        self.integrations.secrets_status = None;
                    }
                    Err(e) => {
                        self.integrations.secrets_status = Some(e);
                    }
                }
            }
            "secret_add" => {
                match result {
                    Ok(_) => {
                        self.integrations.secret_name.clear();
                        self.integrations.secrets_status = Some(tr(self.lang, "Secret saved", "密钥已保存", "密鑰已儲存").to_string());
                        self.toast(tr(self.lang, "Secret saved", "密钥已保存", "密鑰已儲存"), ToastKind::Success);
                    }
                    Err(e) => {
                        self.integrations.secrets_status = Some(e.clone());
                        self.toast(e, ToastKind::Error);
                    }
                }
                self.integrations.secrets_loaded = false;
                self.integrations.secrets_loading = true;
                self.spawn_cli_text(ctx, "secrets_list", vec!["secrets".into(), "list".into()], 20);
            }
            "secret_remove" => {
                match result {
                    Ok(_) => {
                        self.integrations.secrets_status = Some(tr(self.lang, "Secret removed", "密钥已移除", "密鑰已移除").to_string());
                    }
                    Err(e) => {
                        self.integrations.secrets_status = Some(e.clone());
                        self.toast(e, ToastKind::Error);
                    }
                }
                self.integrations.secrets_loaded = false;
                self.integrations.secrets_loading = true;
                self.spawn_cli_text(ctx, "secrets_list", vec!["secrets".into(), "list".into()], 20);
            }
            "creds_import" => {
                self.integrations.cred_busy = false;
                match result {
                    Ok(msg) => {
                        let status = if msg.trim().is_empty() {
                            tr(self.lang, "Credentials imported", "凭据已导入", "憑證已匯入").to_string()
                        } else {
                            msg
                        };
                        self.integrations.cred_status = Some(status.clone());
                        self.toast(status, ToastKind::Success);
                        self.load_login_providers(ctx);
                    }
                    Err(e) => {
                        self.integrations.cred_status = Some(e.clone());
                        self.toast(e, ToastKind::Error);
                    }
                }
            }
            _ => {}
        }
    }
}

fn expand_home(path: &str) -> PathBuf {
    let p = path.trim();
    if let Some(rest) = p.strip_prefix("~/").or_else(|| p.strip_prefix("~\\")) {
        crate::config::home_dir().join(rest)
    } else if p == "~" {
        crate::config::home_dir()
    } else {
        PathBuf::from(p)
    }
}

fn truncate(s: &str, max: usize) -> String {
    let count = s.chars().count();
    if count <= max {
        s.to_string()
    } else {
        let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

fn strip_ansi(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            if chars.peek() == Some(&'[') {
                chars.next();
                for n in chars.by_ref() {
                    if n.is_ascii_alphabetic() {
                        break;
                    }
                }
            }
            continue;
        }
        out.push(c);
    }
    out
}

