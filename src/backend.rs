//! Native backend services: omp CLI calls, session store, model catalog, usage, file editing.
use crate::i18n::{tr, Lang};
use crate::omp::{self, run_command, RunOutput};
use crate::protocol::now_ms;
use serde_json::Value;
use std::collections::{BTreeMap, HashMap};
use std::fs;
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const EDITABLE_OMP_FILES: &[&str] = &["config.yml", "config.yaml", "models.yml", "models.yaml", "AGENTS.md"];

pub fn omp_capture(omp: &str, args: &[&str], timeout_secs: u64) -> Result<RunOutput, String> {
    let argv: Vec<String> = args.iter().map(|s| s.to_string()).collect();
    run_command(omp, &argv, Duration::from_secs(timeout_secs), None)
}

pub fn first_error(stdout: &str, stderr: &str) -> String {
    let pick = if !stderr.trim().is_empty() { stderr.trim() } else { stdout.trim() };
    let short: String = pick.chars().take(600).collect();
    if short.is_empty() {
        "unknown error".into()
    } else {
        short
    }
}

#[derive(Clone, Debug)]
pub struct BootstrapDefaults {
    pub approval_mode: Option<String>,
    pub prewalk: bool,
    pub advisor: bool,
    /// `display.usage.enabled` from omp. Timestamps and usage metadata follow omp's own config.
    pub usage_enabled: bool,
    /// `display.usage.items` from omp, e.g. `request.stamp`.
    pub usage_items: Vec<String>,
    /// User-level omp settings that the RPC session state does not report.
    pub stt_enabled: bool,
    pub computer_enabled: bool,
    pub extended_context: bool,
    pub auto_retry: bool,
    pub cache_warming: String,
    pub plan_on_startup: bool,
    pub predictions: bool,
}

impl Default for BootstrapDefaults {
    fn default() -> Self {
        Self {
            approval_mode: None,
            prewalk: false,
            advisor: false,
            usage_enabled: true,
            usage_items: vec!["turn.time".into(), "turn.tokens".into(), "turn.cost".into()],
            stt_enabled: false,
            computer_enabled: false,
            extended_context: false,
            auto_retry: true,
            cache_warming: "off".into(),
            plan_on_startup: false,
            predictions: true,
        }
    }
}

/// Copy `display.usage.*` values from an `omp config list --json` document into `out`.
pub fn apply_omp_display_usage(parsed: &Value, out: &mut BootstrapDefaults) {
    if let Some(v) = parsed
        .get("display.usage.enabled")
        .and_then(|v| v.get("value"))
        .and_then(Value::as_bool)
    {
        out.usage_enabled = v;
    }
    if let Some(items) = parsed
        .get("display.usage.items")
        .and_then(|v| v.get("value"))
        .and_then(Value::as_array)
    {
        out.usage_items = items
            .iter()
            .filter_map(|v| v.as_str().map(str::to_string))
            .collect();
    }
}

pub fn load_bootstrap_defaults(omp: &str) -> BootstrapDefaults {
    let mut out = BootstrapDefaults::default();
    let Ok(run) = omp_capture(omp, &["config", "list", "--json"], 20) else { return out };
    if !run.success {
        return out;
    }
    let Ok(parsed) = serde_json::from_str::<Value>(run.stdout.trim()) else { return out };
    apply_omp_display_usage(&parsed, &mut out);
    if let Some(mode) = parsed
        .get("tools.approvalMode")
        .and_then(|v| v.get("value"))
        .and_then(Value::as_str)
    {
        out.approval_mode = Some(mode.to_string());
    }
    if let Some(v) = parsed
        .get("prewalk.enabled")
        .and_then(|v| v.get("value"))
        .and_then(Value::as_bool)
    {
        out.prewalk = v;
    }
    if let Some(v) = parsed
        .get("advisor.enabled")
        .and_then(|v| v.get("value"))
        .and_then(Value::as_bool)
    {
        out.advisor = v;
    }
    let bool_at = |key: &str| parsed.get(key).and_then(|v| v.get("value")).and_then(Value::as_bool);
    if let Some(v) = bool_at("stt.enabled") {
        out.stt_enabled = v;
    }
    if let Some(v) = bool_at("computer.enabled") {
        out.computer_enabled = v;
    }
    if let Some(v) = bool_at("extendedContext") {
        out.extended_context = v;
    }
    if let Some(v) = bool_at("retry.enabled") {
        out.auto_retry = v;
    }
    if let Some(v) = parsed
        .get("providers.cacheWarming")
        .and_then(|v| v.get("value"))
        .and_then(Value::as_str)
    {
        out.cache_warming = v.to_string();
    }
    if let Some(v) = bool_at("plan.defaultOnStartup") {
        out.plan_on_startup = v;
    }
    if let Some(v) = bool_at("composer.predictions") {
        out.predictions = v;
    }
    out
}

pub fn load_omp_settings(omp: &str, scope: &str) -> Result<Value, String> {
    let mut args = vec!["config", "list", "--json"];
    if scope == "global" {
        args.push("--scope");
        args.push("global");
    }
    match omp_capture(omp, &args, 25) {
        Ok(out) if out.success => {
            let parsed: Value =
                serde_json::from_str(out.stdout.trim()).map_err(|_| {
                    format!(
                        "omp config list returned no JSON: {}",
                        first_error(&out.stdout, &out.stderr)
                    )
                })?;
            Ok(parsed)
        }
        Ok(out) => Err(format!(
            "omp config list failed: {}",
            first_error(&out.stdout, &out.stderr)
        )),
        Err(e) => Err(e),
    }
}

/// Parse allowed enum choices from `omp config list`'s human output, where enum values are
/// rendered as `key = current (choice1|choice2|...)`.
pub fn parse_omp_enum_values(text: &str) -> HashMap<String, Vec<String>> {
    let mut out = HashMap::new();
    for line in text.lines() {
        let Some((left, rhs)) = line.split_once(" = ") else { continue };
        let key = left.trim();
        if key.is_empty() || key.contains(' ') || key.starts_with('[') {
            continue;
        }
        let rhs = rhs.trim_end();
        if !rhs.ends_with(')') {
            continue;
        }
        let Some(open) = rhs.rfind('(') else { continue };
        let inner = &rhs[open + 1..rhs.len() - 1];
        if !inner.contains('|') {
            continue;
        }
        let values: Vec<String> = inner.split('|').map(|v| v.trim().to_string()).filter(|v| !v.is_empty()).collect();
        if values.len() > 1 {
            out.insert(key.to_string(), values);
        }
    }
    out
}

/// Best-effort enum option table for the active omp version; failures yield an empty map and
/// Nyx falls back to a text input for enum settings.
pub fn load_omp_enum_values(omp: &str) -> HashMap<String, Vec<String>> {
    match omp_capture(omp, &["config", "list"], 25) {
        Ok(out) if out.success => parse_omp_enum_values(&out.stdout),
        _ => HashMap::new(),
    }
}

pub fn set_omp_setting(omp: &str, key: &str, value: &str) -> Result<(), String> {
    match omp_capture(omp, &["config", "set", key, value, "--json"], 25) {
        Ok(out) if out.success => Ok(()),
        Ok(out) => Err(first_error(&out.stdout, &out.stderr)),
        Err(e) => Err(e),
    }
}

pub fn reset_omp_setting(omp: &str, key: &str) -> Result<(), String> {
    match omp_capture(omp, &["config", "reset", key, "--json"], 25) {
        Ok(out) if out.success => Ok(()),
        Ok(out) => Err(first_error(&out.stdout, &out.stderr)),
        Err(e) => Err(e),
    }
}

#[derive(Clone, Debug)]
pub struct FileDoc {
    pub path: PathBuf,
    pub content: String,
    pub exists: bool,
}

pub fn omp_file_path(agent_dir: &Path, name: &str) -> Option<PathBuf> {
    if !EDITABLE_OMP_FILES.contains(&name) {
        return None;
    }
    Some(agent_dir.join(name))
}

pub fn read_omp_file(agent_dir: &Path, name: &str) -> Result<FileDoc, String> {
    let path = omp_file_path(agent_dir, name).ok_or_else(|| "file is not editable from Nyx".to_string())?;
    let exists = path.exists();
    let content = fs::read_to_string(&path).unwrap_or_default();
    Ok(FileDoc { path, content, exists })
}

pub fn write_omp_file(agent_dir: &Path, name: &str, content: &str) -> Result<(), String> {
    let path = omp_file_path(agent_dir, name).ok_or_else(|| "file is not editable from Nyx".to_string())?;
    fs::create_dir_all(agent_dir).map_err(|e| format!("create {}: {e}", agent_dir.display()))?;
    if let Ok(prev) = fs::read(&path) {
        let _ = fs::write(agent_dir.join(format!("{name}.nyx.bak")), prev);
    }
    fs::write(&path, content).map_err(|e| format!("write {}: {e}", path.display()))
}

#[derive(Clone, Debug)]
pub struct ModelInfo {
    pub provider: String,
    pub id: String,
    pub name: String,
    pub reasoning: bool,
    pub context_window: Option<u64>,
    pub image: bool,
    pub thinking_levels: Vec<String>,
}

impl ModelInfo {
    pub fn selector(&self) -> String {
        format!("{}/{}", self.provider, self.id)
    }
    pub fn display_name(&self) -> String {
        if self.name.trim().is_empty() {
            self.id.clone()
        } else {
            self.name.clone()
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Catalog {
    pub models: Vec<ModelInfo>,
    pub providers: BTreeMap<String, usize>,
    pub total: usize,
}

pub fn load_models(omp: &str) -> Result<Catalog, String> {
    match omp_capture(omp, &["models", "--json"], 40) {
        Ok(out) if out.success => {
            let parsed: Value = serde_json::from_str(out.stdout.trim()).map_err(|e| {
                format!("omp models returned invalid JSON: {e}")
            })?;
            let arr = parsed
                .get("models")
                .and_then(Value::as_array)
                .cloned()
                .or_else(|| parsed.as_array().cloned())
                .unwrap_or_default();
            let mut providers: BTreeMap<String, usize> = BTreeMap::new();
            let mut models = Vec::with_capacity(arr.len());
            for m in &arr {
                let provider = m.get("provider").and_then(Value::as_str).unwrap_or("").to_string();
                *providers.entry(provider.clone()).or_default() += 1;
                let thinking_levels = m
                    .get("thinking")
                    .and_then(Value::as_array)
                    .map(|a| {
                        a.iter()
                            .filter_map(|v| v.as_str().map(str::to_string).or_else(|| v.get("id").and_then(Value::as_str).map(str::to_string)))
                            .collect()
                    })
                    .unwrap_or_default();
                let image = m
                    .get("input")
                    .and_then(Value::as_array)
                    .map(|a| a.iter().any(|x| x.as_str() == Some("image")))
                    .unwrap_or(false);
                models.push(ModelInfo {
                    provider,
                    id: m.get("id").and_then(Value::as_str).unwrap_or("").to_string(),
                    name: m.get("name").and_then(Value::as_str).unwrap_or("").to_string(),
                    reasoning: m.get("reasoning").and_then(Value::as_bool).unwrap_or(false),
                    context_window: m.get("contextWindow").and_then(Value::as_u64),
                    image,
                    thinking_levels,
                });
            }
            Ok(Catalog { total: models.len(), models, providers })
        }
        Ok(out) => Err(format!("omp models failed: {}", first_error(&out.stdout, &out.stderr))),
        Err(e) => Err(e),
    }
}

pub fn refresh_models(omp: &str) -> Result<String, String> {
    match omp_capture(omp, &["models", "refresh"], 120) {
        Ok(out) => {
            let text = if out.stdout.trim().is_empty() { out.stderr.trim() } else { out.stdout.trim() };
            let short: String = text.chars().rev().take(600).collect::<String>().chars().rev().collect();
            if out.success {
                Ok(short)
            } else {
                Err(if short.is_empty() { "models refresh failed".into() } else { short })
            }
        }
        Err(e) => Err(e),
    }
}

#[derive(Clone, Debug, Default)]
pub struct UsageReport {
    pub usage: Option<Value>,
    pub stats: Option<Value>,
    pub errors: Vec<String>,
    pub fetched_at: u64,
}

pub fn load_usage(omp: &str) -> UsageReport {
    let omp1 = omp.to_string();
    let usage_thread = std::thread::spawn(move || omp_capture(&omp1, &["usage", "--json"], 35));
    let omp2 = omp.to_string();
    let stats_thread = std::thread::spawn(move || omp_capture(&omp2, &["stats", "--json"], 25));
    let mut errors = Vec::new();
    let usage = match usage_thread.join().unwrap_or_else(|_| Err("usage thread panicked".into())) {
        Ok(out) if out.success => serde_json::from_str::<Value>(out.stdout.trim()).ok().or_else(|| {
            if out.stdout.trim().is_empty() {
                None
            } else {
                Some(serde_json::json!({"text": out.stdout.trim()}))
            }
        }),
        Ok(out) => {
            errors.push(format!("usage: {}", first_error(&out.stdout, &out.stderr)));
            None
        }
        Err(e) => {
            errors.push(format!("usage: {e}"));
            None
        }
    };
    let stats = match stats_thread.join().unwrap_or_else(|_| Err("stats thread panicked".into())) {
        Ok(out) if out.success => serde_json::from_str::<Value>(out.stdout.trim()).ok().or_else(|| {
            if out.stdout.trim().is_empty() {
                None
            } else {
                Some(serde_json::json!({"text": out.stdout.trim()}))
            }
        }),
        Ok(out) => {
            errors.push(format!("stats: {}", first_error(&out.stdout, &out.stderr)));
            None
        }
        Err(e) => {
            errors.push(format!("stats: {e}"));
            None
        }
    };
    UsageReport { usage, stats, errors, fetched_at: now_ms() }
}

#[derive(Clone, Debug)]
pub struct SessionInfo {
    pub path: String,
    pub title: String,
    pub preview: String,
    pub cwd: String,
    pub model: String,
    pub updated: u64,
    pub size: u64,
}

pub fn scan_sessions(agent_dir: &Path) -> Vec<SessionInfo> {
    let root = agent_dir.join("sessions");
    let mut files: Vec<PathBuf> = Vec::new();
    collect_jsonl(&root, 0, &mut files);
    let mut rows: Vec<SessionInfo> = files.into_iter().filter_map(|p| session_info(&p)).collect();
    rows.sort_by(|a, b| b.updated.cmp(&a.updated));
    rows.truncate(300);
    rows
}

/// Read raw omp messages from a session JSONL as a recovery path when a restored worker
/// reports an empty history for a non-empty session file. Walks the parent chain from the
/// newest entry so branched sessions keep the active leaf's transcript.
pub fn read_session_history(path: &Path) -> Vec<Value> {
    let Ok(file) = fs::File::open(path) else { return Vec::new() };
    let reader = BufReader::new(file);
    let mut entries: Vec<Value> = Vec::new();
    let mut linear_messages: Vec<Value> = Vec::new();
    for line in reader.split(b'\n') {
        let Ok(bytes) = line else { continue };
        let Ok(value) = serde_json::from_slice::<Value>(&bytes) else { continue };
        if value.get("type").and_then(Value::as_str) == Some("message") {
            if let Some(message) = value.get("message").filter(|m| m.is_object()) {
                linear_messages.push(message.clone());
            }
        }
        if value.get("id").and_then(Value::as_str).is_some() {
            entries.push(value);
        }
    }
    if entries.is_empty() {
        return linear_messages;
    }
    let mut by_id: HashMap<String, usize> = HashMap::new();
    for (idx, entry) in entries.iter().enumerate() {
        if let Some(id) = entry.get("id").and_then(Value::as_str) {
            by_id.insert(id.to_string(), idx);
        }
    }
    let mut current = entries.len().saturating_sub(1);
    let mut chain: Vec<Value> = Vec::new();
    let mut seen = 0usize;
    while seen < entries.len() {
        let entry = &entries[current];
        if entry.get("type").and_then(Value::as_str) == Some("message") {
            if let Some(message) = entry.get("message").filter(|m| m.is_object()) {
                chain.push(message.clone());
            }
        }
        let Some(parent) = entry.get("parentId").and_then(Value::as_str) else { break };
        let Some(next) = by_id.get(parent).copied() else { break };
        if next == current {
            break;
        }
        current = next;
        seen += 1;
    }
    chain.reverse();
    if chain.is_empty() {
        linear_messages
    } else {
        chain
    }
}

fn collect_jsonl(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for entry in rd.flatten() {
        let p = entry.path();
        if p.is_dir() {
            // sessions/<project>/<file>.jsonl: only descend into project folders.
            if depth == 0 {
                collect_jsonl(&p, depth + 1, out);
            }
        } else if depth == 1 && p.extension().and_then(|e| e.to_str()) == Some("jsonl") {
            out.push(p);
        }
    }
}

fn session_info(path: &Path) -> Option<SessionInfo> {
    let meta = fs::metadata(path).ok()?;
    let updated = meta
        .modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as u64)
        .unwrap_or(0);
    // The header, title and first user turn live near the start; avoid scanning huge transcripts.
    let file = fs::File::open(path).ok()?;
    let mut raw = Vec::new();
    file.take(256 * 1024).read_to_end(&mut raw).ok()?;
    let raw = String::from_utf8_lossy(&raw);
    let mut title = String::new();
    let mut id = String::new();
    let mut cwd = String::new();
    let mut model = String::new();
    let mut preview = String::new();
    for line in raw.lines().take(140) {
        if line.len() > 24 * 1024 {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue };
        match v.get("type").and_then(Value::as_str).unwrap_or("") {
            "title" => {
                if let Some(t) = v.get("title").and_then(Value::as_str) {
                    if !t.trim().is_empty() {
                        title = t.trim().to_string();
                    }
                }
            }
            "session" => {
                id = v.get("id").and_then(Value::as_str).unwrap_or("").to_string();
                cwd = v.get("cwd").and_then(Value::as_str).unwrap_or("").to_string();
            }
            "model_change" => {
                if let Some(m) = v.get("model").and_then(Value::as_str) {
                    model = m.to_string();
                }
            }
            "message" => {
                if preview.is_empty() {
                    let msg = v.get("message").unwrap_or(&v);
                    if msg.get("role").and_then(Value::as_str) == Some("user") {
                        if let Some(arr) = msg.get("content").and_then(Value::as_array) {
                            let mut parts = Vec::new();
                            for c in arr {
                                if let Some(t) = c.get("text").and_then(Value::as_str) {
                                    if !t.trim_start().starts_with("<system-reminder>") {
                                        parts.push(t.trim().replace('\n', " "));
                                    }
                                }
                                if parts.iter().map(|s| s.len()).sum::<usize>() > 160 {
                                    break;
                                }
                            }
                            preview = parts.join(" ").chars().take(180).collect();
                        }
                    }
                }
            }
            _ => {}
        }
    }
    if id.is_empty() {
        id = path.file_stem().and_then(|s| s.to_str()).unwrap_or("").to_string();
    }
    if title.is_empty() {
        let cleaned = preview.trim();
        if !cleaned.is_empty() {
            title = cleaned.chars().take(64).collect();
        }
    }
    if title.is_empty() {
        title = format!("Untitled · {}", id.chars().take(8).collect::<String>());
    }
    Some(SessionInfo {
        path: path.to_string_lossy().to_string(),
        title,
        preview,
        cwd,
        model,
        updated,
        size: meta.len(),
    })
}

pub fn delete_session(agent_dir: &Path, path: &str) -> Result<(), String> {
    let root = agent_dir.join("sessions");
    let root_canon = fs::canonicalize(&root).unwrap_or(root.clone());
    let target = PathBuf::from(path);
    let canon = fs::canonicalize(&target).map_err(|e| format!("session not found: {e}"))?;
    if !canon.starts_with(&root_canon) || canon.extension().and_then(|e| e.to_str()) != Some("jsonl") {
        return Err("refusing to delete a file outside the omp session store".into());
    }
    fs::remove_file(&canon).map_err(|e| format!("delete failed: {e}"))?;
    if let (Some(stem), Some(parent)) = (canon.file_stem(), canon.parent()) {
        let artifact_dir = parent.join(stem);
        if artifact_dir.is_dir() {
            let _ = fs::remove_dir_all(&artifact_dir);
        }
    }
    Ok(())
}

#[derive(Clone, Debug)]
pub struct FileEntry {
    pub name: String,
    pub path: PathBuf,
    pub is_dir: bool,
}

pub fn list_dir(path: &Path) -> Result<Vec<FileEntry>, String> {
    if !path.is_dir() {
        return Err(format!("not a directory: {}", path.display()));
    }
    let mut entries: Vec<FileEntry> = Vec::new();
    if let Ok(rd) = fs::read_dir(path) {
        let mut raw: Vec<_> = rd.flatten().collect();
        raw.sort_by_key(|e| e.file_name().to_string_lossy().to_lowercase());
        for entry in raw {
            let name = entry.file_name().to_string_lossy().to_string();
            if name.starts_with('.') && name != ".omp" && name != ".git" {
                continue;
            }
            let p = entry.path();
            let is_dir = p.is_dir();
            if is_dir {
                entries.push(FileEntry { name, path: p, is_dir });
            } else if path == std::env::temp_dir() || true {
                // Files are kept so the same browser can pick images or see the folder contents.
                entries.push(FileEntry { name, path: p, is_dir });
            }
        }
    }
    Ok(entries)
}

#[derive(Clone, Debug)]
pub struct Attachment {
    pub name: String,
    pub mime: String,
    pub data: String,
}

pub fn encode_base64(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity((bytes.len() + 2) / 3 * 4);
    for chunk in bytes.chunks(3) {
        let b0 = chunk[0] as u32;
        let b1 = *chunk.get(1).unwrap_or(&0) as u32;
        let b2 = *chunk.get(2).unwrap_or(&0) as u32;
        let n = (b0 << 16) | (b1 << 8) | b2;
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(if chunk.len() > 1 { TABLE[((n >> 6) & 63) as usize] as char } else { '=' });
        out.push(if chunk.len() > 2 { TABLE[(n & 63) as usize] as char } else { '=' });
    }
    out
}

pub fn read_attachment(path: &Path) -> Result<Attachment, String> {
    let meta = fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.len() > 12 * 1024 * 1024 {
        return Err("image is larger than 12 MB".into());
    }
    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("").to_ascii_lowercase();
    let mime = match ext.as_str() {
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        _ => return Err("unsupported image type (use png, jpg, gif, webp)".into()),
    };
    let bytes = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    Ok(Attachment {
        name: path.file_name().and_then(|s| s.to_str()).unwrap_or("image").to_string(),
        mime: mime.to_string(),
        data: encode_base64(&bytes),
    })
}

pub fn format_compact(n: u64) -> String {
    if n >= 1_000_000_000 {
        format!("{:.1}B", n as f64 / 1e9)
    } else if n >= 1_000_000 {
        format!("{:.1}M", n as f64 / 1e6)
    } else if n >= 1_000 {
        format!("{:.0}k", n as f64 / 1e3)
    } else {
        n.to_string()
    }
}

pub fn format_int(n: u64) -> String {
    let s = n.to_string();
    let mut out = String::new();
    for (i, ch) in s.chars().rev().enumerate() {
        if i > 0 && i % 3 == 0 {
            out.push(',');
        }
        out.push(ch);
    }
    out.chars().rev().collect()
}

pub fn format_cost(v: f64) -> String {
    if v >= 100.0 {
        format!("${v:.1}")
    } else if v >= 1.0 {
        format!("${v:.2}")
    } else if v > 0.0 {
        format!("${v:.3}")
    } else {
        "$0".into()
    }
}

pub fn format_duration(secs: f64) -> String {
    if secs < 1.0 {
        format!("{:.0}ms", secs * 1000.0)
    } else if secs < 60.0 {
        format!("{secs:.1}s")
    } else {
        format!("{}m {:02}s", (secs / 60.0) as u64, (secs % 60.0) as u64)
    }
}

pub fn format_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / 1024.0 / 1024.0)
    } else if bytes >= 1024 {
        format!("{:.1} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_clock(ms: u64) -> String {
    use chrono::TimeZone;
    match chrono::Local.timestamp_millis_opt(ms.min(i64::MAX as u64) as i64).single() {
        Some(dt) => dt.format("%H:%M").to_string(),
        None => String::new(),
    }
}

pub fn rel_time(ms: u64, lang: Lang) -> String {
    let now = SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0);
    if ms == 0 || ms > now {
        return tr(lang, "just now", "刚刚", "剛剛").to_string();
    }
    let diff = (now - ms) / 1000;
    if diff < 45 {
        tr(lang, "just now", "刚刚", "剛剛").to_string()
    } else if diff < 3600 {
        format!("{}{}", diff / 60, tr(lang, "m ago", " 分钟前", " 分鐘前"))
    } else if diff < 86400 {
        format!("{}{}", diff / 3600, tr(lang, "h ago", " 小时前", " 小時前"))
    } else {
        format!("{}{}", diff / 86400, tr(lang, "d ago", " 天前", " 天前"))
    }
}

pub fn omp_binary_info(omp_path: &str, home: &Path) -> (String, PathBuf, Option<String>) {
    let bin = crate::config::resolve_omp(omp_path, home);
    let agent = omp::find_agent_dir(&bin, home);
    let ver = omp_capture(&bin, &["--version"], 6)
        .ok()
        .filter(|o| o.success)
        .and_then(|o| o.stdout.lines().next().map(|s| s.trim().to_string()));
    (bin, agent, ver)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_session_messages_from_latest_leaf() {
        let path = std::env::temp_dir().join(format!("nyx-session-recovery-{}.jsonl", std::process::id()));
        let body = [
            r#"{"type":"session","id":"s1","cwd":"/tmp"}"#,
            r#"{"type":"message","id":"a","message":{"role":"user","content":"one"}}"#,
            r#"{"type":"message","id":"b","parentId":"a","message":{"role":"assistant","content":"two"}}"#,
            r#"{"type":"message","id":"c","parentId":"a","message":{"role":"user","content":"branch"}}"#,
        ]
        .join("\n");
        fs::write(&path, body).unwrap();
        let rows = read_session_history(&path);
        let _ = fs::remove_file(&path);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].get("content").and_then(Value::as_str), Some("one"));
        assert_eq!(rows[1].get("content").and_then(Value::as_str), Some("branch"));
    }

    #[test]
    fn mirrors_omp_display_usage_settings() {
        let parsed = serde_json::json!({
            "display.usage.enabled": { "value": true },
            "display.usage.items": { "value": ["turn.time", "request.stamp"] }
        });
        let mut defaults = BootstrapDefaults::default();
        apply_omp_display_usage(&parsed, &mut defaults);
        assert!(defaults.usage_enabled);
        assert_eq!(defaults.usage_items, vec!["turn.time", "request.stamp"]);

        let disabled = serde_json::json!({
            "display.usage.enabled": { "value": false },
            "display.usage.items": { "value": [] }
        });
        apply_omp_display_usage(&disabled, &mut defaults);
        assert!(!defaults.usage_enabled);
        assert!(defaults.usage_items.is_empty());
    }

    #[test]
    fn parses_enum_choices_from_human_list() {
        let sample = "Settings:\n\n[appearance]\n  symbolPreset = unicode (unicode|nerd|ascii)\n  colorBlindMode = false (boolean)\n  statusLine.preset = default (default|minimal|compact)\n  theme.dark = titanium (string)\n  inlineToolDescriptors = auto (auto|on|off)\n";
        let map = parse_omp_enum_values(sample);
        assert_eq!(map.get("symbolPreset").unwrap(), &vec!["unicode", "nerd", "ascii"]);
        assert_eq!(map.get("statusLine.preset").unwrap().len(), 3);
        assert_eq!(map.get("inlineToolDescriptors").unwrap(), &vec!["auto", "on", "off"]);
        assert!(!map.contains_key("colorBlindMode"));
        assert!(!map.contains_key("theme.dark"));
    }
}
