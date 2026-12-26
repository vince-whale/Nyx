//! Native screen recording, `.ompcast` playback and `omp clip` uploads.
//!
//! Frames come from egui's own viewport screenshot callback, so recording works with the wgpu
//! renderer and does not depend on OS capture APIs. Each capture is JPEG-compressed and appended to
//! a single `.nyxcast` file:
//!
//! ```text
//! {"nyxcast":1,"width":1280,"height":800,"createdAt":"...","title":"Nyx"}
//! <u32 at_ms LE><u32 jpeg_len LE><jpeg bytes>...
//! ```
//!
//! For `omp clip` / live.omp.sh compatibility, a `.nyxcast` is converted on demand into a real
//! `.ompcast` recording (truecolor half-block terminal rows) and uploaded through the installed
//! `omp clip` command, so Stencil credentials and `stream.serverUrl` follow omp exactly. Nyx also
//! plays `.ompcast` files produced by omp's `/record` natively.

use crate::i18n::{tr, Lang};
use crate::ompcast::{self, AnsiSpan, OmpCast, TerminalState};
use crate::theme::{self, alpha, Palette};
use crate::widgets::{self, button, button_icon, icon_button, paint_icon, ButtonKind, Icon};
use crate::smooth_text::SmoothTextEdit as TextEdit;
use eframe::egui::{
    self, Align, Align2, Color32, CornerRadius, FontId, Id, Layout, Margin, Pos2, Rect, RichText,
    ScrollArea, Sense, Stroke, TextureOptions, Vec2,
};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender, TryRecvError};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant, SystemTime};

const MAX_WIDTH: u32 = 1280;
const CAPTURE_INTERVAL: Duration = Duration::from_millis(125); // 8 fps
const JPEG_QUALITY: u8 = 82;
const FORMAT_VERSION: u64 = 1;
const CLIP_TIMEOUT: Duration = Duration::from_secs(180);

fn recordings_dir() -> PathBuf {
    crate::config::nyx_dir().join("recordings")
}

fn omp_recordings_dir() -> PathBuf {
    std::env::temp_dir().join("omp-recordings")
}

fn human_size(bytes: u64) -> String {
    if bytes >= 1024 * 1024 {
        format!("{:.1} MB", bytes as f64 / (1024.0 * 1024.0))
    } else if bytes >= 1024 {
        format!("{:.0} KB", bytes as f64 / 1024.0)
    } else {
        format!("{bytes} B")
    }
}

fn fmt_clock(ms: f64) -> String {
    let total = (ms / 1000.0).max(0.0).round() as u64;
    format!("{:02}:{:02}", total / 60, total % 60)
}

fn fmt_file_time(t: SystemTime) -> String {
    chrono::DateTime::<chrono::Local>::from(t)
        .format("%Y-%m-%d %H:%M")
        .to_string()
}

struct RawFrame {
    at_ms: u64,
    width: usize,
    height: usize,
    rgba: Vec<u8>,
}

type FrameSender = Arc<Mutex<Option<Sender<RawFrame>>>>;

struct RecorderWriter {
    tx: FrameSender,
    handle: Option<JoinHandle<Result<PathBuf, String>>>,
}

impl RecorderWriter {
    fn finish(mut self) -> Result<PathBuf, String> {
        // Pending screenshot callbacks hold only this slot, never the sender itself. Clearing the
        // slot lets the writer thread observe EOF immediately even if a capture is still in flight.
        self.tx.lock().unwrap().take();
        match self.handle.take() {
            Some(handle) => handle
                .join()
                .map_err(|_| "recording writer thread panicked".to_string())?,
            None => Err("recording writer was not running".into()),
        }
    }
}

fn encode_jpeg(frame: RawFrame) -> Result<(u32, u32, Vec<u8>), String> {
    let mut img =
        image::RgbaImage::from_raw(frame.width as u32, frame.height as u32, frame.rgba)
            .ok_or_else(|| "invalid screenshot buffer".to_string())?;
    if img.width() > MAX_WIDTH {
        let h =
            ((img.height() as f32) * (MAX_WIDTH as f32 / img.width() as f32)).round().max(1.0) as u32;
        img = image::imageops::resize(&img, MAX_WIDTH, h, image::imageops::FilterType::Triangle);
    }
    // JPEG has no alpha channel; convert the premultiplied-free UI capture to RGB8 first.
    let rgb = image::DynamicImage::ImageRgba8(img).into_rgb8();
    let w = rgb.width();
    let h = rgb.height();
    let mut jpeg = Vec::new();
    let mut enc = image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, JPEG_QUALITY);
    enc.encode(rgb.as_raw(), w, h, image::ExtendedColorType::Rgb8)
        .map_err(|e| format!("encode frame: {e}"))?;
    Ok((w, h, jpeg))
}

fn writer_thread(
    rx: mpsc::Receiver<RawFrame>,
    path: PathBuf,
    title: String,
) -> Result<PathBuf, String> {
    use std::io::Write;
    let mut file: Option<fs::File> = None;
    for frame in rx {
        let at_ms = frame.at_ms;
        let (w, h, jpeg) = encode_jpeg(frame)?;
        if file.is_none() {
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
            let mut f =
                fs::File::create(&path).map_err(|e| format!("create {}: {e}", path.display()))?;
            let header = serde_json::json!({
                "nyxcast": FORMAT_VERSION,
                "width": w,
                "height": h,
                "createdAt": chrono::Utc::now().to_rfc3339(),
                "title": title,
            });
            writeln!(f, "{header}").map_err(|e| format!("write header: {e}"))?;
            file = Some(f);
        }
        let f = file.as_mut().unwrap();
        f.write_all(&(at_ms.min(u32::MAX as u64) as u32).to_le_bytes())
            .map_err(|e| format!("write frame time: {e}"))?;
        f.write_all(&(jpeg.len().min(u32::MAX as usize) as u32).to_le_bytes())
            .map_err(|e| format!("write frame size: {e}"))?;
        f.write_all(&jpeg).map_err(|e| format!("write frame: {e}"))?;
    }
    let Some(mut file) = file else {
        return Err("recording captured no frames".into());
    };
    file.flush().map_err(|e| format!("flush recording: {e}"))?;
    Ok(path)
}

// ---------------------------------------------------------------------------
// .nyxcast reader and .ompcast conversion
// ---------------------------------------------------------------------------

struct FrameMeta {
    at_ms: u64,
    offset: usize,
    len: usize,
}

struct NyxCastFile {
    title: String,
    width: u32,
    height: u32,
    bytes: Vec<u8>,
    frames: Vec<FrameMeta>,
}

impl NyxCastFile {
    fn open(path: &Path) -> Result<Self, String> {
        let bytes = fs::read(path).map_err(|e| format!("read recording: {e}"))?;
        let nl = bytes
            .iter()
            .position(|&b| b == b'\n')
            .ok_or_else(|| "not a Nyx recording (missing header)".to_string())?;
        let header: serde_json::Value = serde_json::from_slice(&bytes[..nl])
            .map_err(|e| format!("bad recording header: {e}"))?;
        if header.get("nyxcast").and_then(|v| v.as_u64()) != Some(FORMAT_VERSION) {
            return Err("unsupported recording version".into());
        }
        let width = header.get("width").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        let height = header.get("height").and_then(|v| v.as_u64()).unwrap_or(0) as u32;
        if width == 0 || height == 0 {
            return Err("recording has no frame dimensions".into());
        }
        let title = header
            .get("title")
            .and_then(|v| v.as_str())
            .unwrap_or("Nyx recording")
            .to_string();
        let mut frames = Vec::new();
        let mut pos = nl + 1;
        while pos + 8 <= bytes.len() {
            let at_ms = u32::from_le_bytes(bytes[pos..pos + 4].try_into().unwrap()) as u64;
            let len = u32::from_le_bytes(bytes[pos + 4..pos + 8].try_into().unwrap()) as usize;
            pos += 8;
            if len == 0 || pos + len > bytes.len() {
                break;
            }
            frames.push(FrameMeta { at_ms, offset: pos, len });
            pos += len;
        }
        if frames.is_empty() {
            return Err("recording has no frames".into());
        }
        Ok(Self {
            title,
            width,
            height,
            bytes,
            frames,
        })
    }

    fn duration_ms(&self) -> u64 {
        self.frames.last().map(|f| f.at_ms).unwrap_or(0)
    }

    fn decode(&self, index: usize) -> Result<image::DynamicImage, String> {
        let meta = self
            .frames
            .get(index)
            .ok_or_else(|| "recording frame index is out of range".to_string())?;
        let data = &self.bytes[meta.offset..meta.offset + meta.len];
        image::load_from_memory_with_format(data, image::ImageFormat::Jpeg)
            .map_err(|e| format!("decode recording frame: {e}"))
    }

    fn export_ompcast(&self, dst: &Path) -> Result<(), String> {
        let tmp = dst.with_extension("ompcast.tmp");
        let _ = fs::remove_file(&tmp);
        let result = (|| -> Result<(), String> {
            let mut enc = ompcast::Encoder::create(&tmp, &self.title)?;
            let mut last_at: Option<u64> = None;
            for (idx, meta) in self.frames.iter().enumerate() {
                let is_last = idx + 1 == self.frames.len();
                if let Some(last) = last_at {
                    // Keep clip exports at ~4 fps; terminal-cell frames are much larger than JPEG.
                    if !is_last && meta.at_ms.saturating_sub(last) < 250 {
                        continue;
                    }
                }
                let img = self.decode(idx)?;
                enc.push_image(meta.at_ms, &img)?;
                last_at = Some(meta.at_ms);
            }
            enc.finish()?;
            if let Some(parent) = dst.parent() {
                fs::create_dir_all(parent)
                    .map_err(|e| format!("create {}: {e}", parent.display()))?;
            }
            if dst.exists() {
                let _ = fs::remove_file(dst);
            }
            fs::rename(&tmp, dst).map_err(|e| format!("finalize {}: {e}", dst.display()))
        })();
        if result.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        result
    }
}

fn convert_nyxcast_to_ompcast(src: &Path, dst: &Path) -> Result<(), String> {
    let cast = NyxCastFile::open(src)?;
    cast.export_ompcast(dst)
}

struct NyxPlayer {
    cast: NyxCastFile,
    index: usize,
    texture: Option<egui::TextureHandle>,
    decode_seq: u64,
}

impl NyxPlayer {
    fn new(cast: NyxCastFile) -> Self {
        Self {
            cast,
            index: 0,
            texture: None,
            decode_seq: 0,
        }
    }

    fn decode_index(&mut self, ctx: &egui::Context, index: usize) -> Result<(), String> {
        if self.cast.frames.is_empty() {
            return Err("recording has no frames".into());
        }
        let img = self.cast.decode(index)?;
        let rgba = img.to_rgba8();
        let (w, h) = rgba.dimensions();
        let color = egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], rgba.as_raw());
        self.decode_seq = self.decode_seq.wrapping_add(1);
        self.texture = Some(ctx.load_texture(
            format!("nyx-recording-frame-{}", self.decode_seq),
            color,
            TextureOptions::LINEAR,
        ));
        self.index = index;
        Ok(())
    }

    fn seek_ms(&mut self, ctx: &egui::Context, ms: f64) -> Result<(), String> {
        let target = self
            .cast
            .frames
            .partition_point(|f| f.at_ms as f64 <= ms)
            .saturating_sub(1);
        if target != self.index || self.texture.is_none() {
            self.decode_index(ctx, target)?;
        }
        Ok(())
    }

    fn advance_ms(&mut self, ctx: &egui::Context, ms: f64) -> Result<(), String> {
        let target = self
            .cast
            .frames
            .partition_point(|f| f.at_ms as f64 <= ms)
            .saturating_sub(1);
        if target != self.index {
            self.decode_index(ctx, target)?;
        }
        Ok(())
    }
}

struct OmpRowCache {
    source: String,
    galley: Option<Arc<egui::Galley>>,
}

struct OmpPlayer {
    cast: OmpCast,
    state: TerminalState,
    event_index: usize,
    cache: Vec<OmpRowCache>,
    font_size: f32,
    revision: u64,
    block_texture: Option<egui::TextureHandle>,
    block_checked_rev: u64,
}

impl OmpPlayer {
    fn new(cast: OmpCast) -> Self {
        let state = TerminalState::new(cast.cols, cast.rows);
        Self {
            cast,
            state,
            event_index: 0,
            cache: Vec::new(),
            font_size: 0.0,
            revision: 0,
            block_texture: None,
            block_checked_rev: u64::MAX,
        }
    }

    fn reset_state(&mut self) {
        self.state = TerminalState::new(self.cast.cols, self.cast.rows);
        self.event_index = 0;
        self.cache.clear();
        self.revision = self.revision.wrapping_add(1);
    }

    fn apply_frame(&mut self, frame: &ompcast::OmpFrame) {
        self.state.apply(frame);
        self.revision = self.revision.wrapping_add(1);
    }

    fn apply_until(&mut self, ms: u64) {
        // A capture's first event can land a few milliseconds after it starts. Show that frame
        // immediately so opening a recording never renders an empty player.
        if self.event_index == 0
            && !self.cast.events.is_empty()
            && self.cast.events[0].0 > ms
        {
            let frame = self.cast.events[0].1.clone();
            self.apply_frame(&frame);
            self.event_index = 1;
        }
        while self.event_index < self.cast.events.len()
            && self.cast.events[self.event_index].0 <= ms
        {
            let frame = self.cast.events[self.event_index].1.clone();
            self.apply_frame(&frame);
            self.event_index += 1;
        }
    }

    fn seek_ms(&mut self, ms: f64) {
        self.reset_state();
        self.apply_until(ms.max(0.0) as u64);
    }

    fn advance_ms(&mut self, ms: f64) {
        self.apply_until(ms.max(0.0) as u64);
    }
}

enum PlayerKind {
    Nyx(NyxPlayer),
    Omp(OmpPlayer),
}

struct Player {
    source: PathBuf,
    title: String,
    duration_ms: u64,
    position_ms: f64,
    playing: bool,
    speed: f32,
    last_tick: Instant,
    error: Option<String>,
    kind: PlayerKind,
}

impl Player {
    fn open(ctx: &egui::Context, path: &Path) -> Result<Self, String> {
        let ext = path
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let is_omp = ext == "ompcast";
        if is_omp {
            let cast = OmpCast::open(path)?;
            let title = if cast.title.trim().is_empty() {
                path.file_stem()
                    .map(|s| s.to_string_lossy().to_string())
                    .unwrap_or_else(|| "omp recording".into())
            } else {
                cast.title.clone()
            };
            let duration_ms = cast.duration_ms();
            let _ = cast.created_at.as_str();
            let mut omp = OmpPlayer::new(cast);
            omp.seek_ms(0.0);
            Ok(Self {
                source: path.to_path_buf(),
                title,
                duration_ms,
                position_ms: 0.0,
                playing: false,
                speed: 1.0,
                last_tick: Instant::now(),
                error: None,
                kind: PlayerKind::Omp(omp),
            })
        } else {
            let cast = NyxCastFile::open(path)?;
            let title = cast.title.clone();
            let duration_ms = cast.duration_ms();
            let nyx = NyxPlayer::new(cast);
            let mut player = Self {
                source: path.to_path_buf(),
                title,
                duration_ms,
                position_ms: 0.0,
                playing: false,
                speed: 1.0,
                last_tick: Instant::now(),
                error: None,
                kind: PlayerKind::Nyx(nyx),
            };
            if let PlayerKind::Nyx(p) = &mut player.kind {
                if let Err(e) = p.decode_index(ctx, 0) {
                    player.error = Some(e);
                }
            }
            Ok(player)
        }
    }

    fn seek_ms(&mut self, ctx: &egui::Context, ms: f64) {
        self.position_ms = ms.clamp(0.0, self.duration_ms as f64);
        self.last_tick = Instant::now();
        match &mut self.kind {
            PlayerKind::Nyx(p) => {
                if let Err(e) = p.seek_ms(ctx, self.position_ms) {
                    self.error = Some(e);
                }
            }
            PlayerKind::Omp(p) => p.seek_ms(self.position_ms),
        }
    }

    fn advance(&mut self, ctx: &egui::Context) {
        if !self.playing {
            return;
        }
        let now = Instant::now();
        let dt =
            now.saturating_duration_since(self.last_tick).as_secs_f64() * 1000.0 * self.speed as f64;
        self.last_tick = now;
        self.position_ms += dt.max(0.0);
        if self.position_ms >= self.duration_ms as f64 {
            self.position_ms = self.duration_ms as f64;
            self.playing = false;
        }
        match &mut self.kind {
            PlayerKind::Nyx(p) => {
                if let Err(e) = p.advance_ms(ctx, self.position_ms) {
                    self.error = Some(e);
                }
            }
            PlayerKind::Omp(p) => p.advance_ms(self.position_ms),
        }
    }

}

// ---------------------------------------------------------------------------
// Recordings library and clipping
// ---------------------------------------------------------------------------

struct RecordingEntry {
    path: PathBuf,
    title: String,
    size: u64,
    modified: SystemTime,
    is_ompcast: bool,
}

fn read_recording_title(path: &Path) -> String {
    use std::io::{BufRead, BufReader};
    let fallback = path
        .file_stem()
        .map(|s| s.to_string_lossy().to_string())
        .unwrap_or_else(|| "Recording".into());
    let Ok(file) = fs::File::open(path) else { return fallback };
    let mut line = String::new();
    if BufReader::new(file).read_line(&mut line).is_err() {
        return fallback;
    }
    serde_json::from_str::<serde_json::Value>(line.trim())
        .ok()
        .and_then(|v| v.get("title").and_then(|t| t.as_str()).map(str::to_string))
        .filter(|t| !t.trim().is_empty())
        .unwrap_or(fallback)
}

fn collect_entries(
    dir: &Path,
    out: &mut Vec<RecordingEntry>,
    hide_omp_with_nyx: bool,
) {
    let Ok(read) = fs::read_dir(dir) else { return };
    let mut nyx_stems: std::collections::HashSet<String> = std::collections::HashSet::new();
    if hide_omp_with_nyx {
        for entry in read {
            let Ok(entry) = entry else { continue };
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) == Some("nyxcast") {
                if let Some(stem) = path.file_stem() {
                    nyx_stems.insert(stem.to_string_lossy().to_string());
                }
            }
        }
    }
    let Ok(read) = fs::read_dir(dir) else { return };
    for entry in read.flatten() {
        let path = entry.path();
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        let is_nyx = ext == "nyxcast";
        let is_omp = ext == "ompcast";
        if !is_nyx && !is_omp {
            continue;
        }
        if hide_omp_with_nyx && is_omp {
            if let Some(stem) = path.file_stem() {
                if nyx_stems.contains(&stem.to_string_lossy().to_string()) {
                    continue;
                }
            }
        }
        let Ok(meta) = entry.metadata() else { continue };
        if !meta.is_file() {
            continue;
        }
        out.push(RecordingEntry {
            title: read_recording_title(&path),
            size: meta.len(),
            modified: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
            path,
            is_ompcast: is_omp,
        });
    }
}

fn scan_recordings() -> Vec<RecordingEntry> {
    let mut out = Vec::new();
    collect_entries(&recordings_dir(), &mut out, true);
    collect_entries(&omp_recordings_dir(), &mut out, false);
    out.sort_by(|a, b| b.modified.cmp(&a.modified));
    out
}

fn run_omp_clip(
    omp: &str,
    cast_path: &Path,
    title: &str,
    description: &str,
    server: &str,
) -> Result<String, String> {
    let title = title.trim();
    let description = description.trim();
    let server = server.trim();
    if title.chars().count() > ompcast::TITLE_MAX {
        return Err(format!("title must be at most {} characters", ompcast::TITLE_MAX));
    }
    if description.chars().count() > ompcast::DESCRIPTION_MAX {
        return Err(format!(
            "description must be at most {} characters",
            ompcast::DESCRIPTION_MAX
        ));
    }
    let mut args: Vec<String> = vec!["clip".into(), cast_path.to_string_lossy().to_string()];
    if !title.is_empty() {
        args.push("-t".into());
        args.push(title.to_string());
    }
    if !description.is_empty() {
        args.push("-d".into());
        args.push(description.to_string());
    }
    if !server.is_empty() {
        args.push("--server".into());
        args.push(server.to_string());
    }
    let out = crate::omp::run_command(omp, &args, CLIP_TIMEOUT, None)?;
    if !out.success {
        return Err(crate::backend::first_error(&out.stdout, &out.stderr));
    }
    let text = out.stdout.trim();
    if let Some(url) = text
        .lines()
        .rev()
        .map(str::trim)
        .find(|l| l.starts_with("http://") || l.starts_with("https://"))
    {
        return Ok(url.to_string());
    }
    if text.is_empty() {
        Err("omp clip returned no URL".into())
    } else {
        Ok(text.lines().last().unwrap_or(text).to_string())
    }
}

struct ClipState {
    path: PathBuf,
    title: String,
    description: String,
    server: String,
    busy: bool,
    result: Option<String>,
    error: Option<String>,
    rx: Option<Receiver<Result<String, String>>>,
}

pub enum RecordingEvent {
    None,
    Stop,
    OpenRecording(PathBuf),
    ClipRecording(PathBuf),
    ClosePlayer,
    CloseLibrary,
    CloseClip,
}

pub struct RecordingController {
    active: bool,
    started: Option<Instant>,
    next_capture: Instant,
    writer: Option<RecorderWriter>,
    path: Option<PathBuf>,
    error: Option<String>,
    player: Option<Player>,
    library_open: bool,
    library_entries: Vec<RecordingEntry>,
    library_error: Option<String>,
    clip: Option<ClipState>,
    omp: String,
}

impl Default for RecordingController {
    fn default() -> Self {
        Self {
            active: false,
            started: None,
            next_capture: Instant::now(),
            writer: None,
            path: None,
            error: None,
            player: None,
            library_open: false,
            library_entries: Vec::new(),
            library_error: None,
            clip: None,
            omp: String::new(),
        }
    }
}

impl RecordingController {
    pub fn set_omp(&mut self, omp: String) {
        self.omp = omp;
    }

    pub fn is_active(&self) -> bool {
        self.active
    }

    pub fn start(&mut self, title: String) {
        if self.active {
            return;
        }
        let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S").to_string();
        let path = recordings_dir().join(format!("{stamp}.nyxcast"));
        let (tx, rx) = mpsc::channel::<RawFrame>();
        let thread_path = path.clone();
        let handle = std::thread::spawn(move || writer_thread(rx, thread_path, title));
        self.writer = Some(RecorderWriter {
            tx: Arc::new(Mutex::new(Some(tx))),
            handle: Some(handle),
        });
        self.active = true;
        self.started = Some(Instant::now());
        self.next_capture = Instant::now();
        self.path = Some(path);
        self.error = None;
        self.library_open = false;
    }

    pub fn stop(&mut self) -> Result<PathBuf, String> {
        self.active = false;
        let Some(writer) = self.writer.take() else {
            return Err("not recording".into());
        };
        match writer.finish() {
            Ok(path) => {
                self.path = Some(path.clone());
                Ok(path)
            }
            Err(e) => {
                self.error = Some(e.clone());
                Err(e)
            }
        }
    }

    pub fn tick(&mut self, ctx: &egui::Context) {
        if self.active && Instant::now() >= self.next_capture {
            if let Some(writer) = &self.writer {
                let tx_slot = writer.tx.clone();
                let now = Instant::now();
                self.next_capture = now + CAPTURE_INTERVAL;
                let start = self.started.unwrap_or(now);
                let repaint_ctx = ctx.clone();
                ctx.request_screenshot(move |image| {
                    let [w, h] = image.resolution();
                    let raw = RawFrame {
                        at_ms: start.elapsed().as_millis() as u64,
                        width: w,
                        height: h,
                        rgba: image.as_raw().to_vec(),
                    };
                    if let Some(tx) = tx_slot.lock().unwrap().as_ref() {
                        let _ = tx.send(raw);
                    }
                    repaint_ctx.request_repaint();
                });
            }
        }
        if let Some(player) = self.player.as_mut() {
            player.advance(ctx);
            if player.playing {
                ctx.request_repaint_after(Duration::from_millis(33));
            }
        }
        self.poll_clip();
        if self.clip.as_ref().map(|c| c.busy).unwrap_or(false) {
            ctx.request_repaint_after(Duration::from_millis(120));
        }
    }

    pub fn open_player(&mut self, ctx: &egui::Context, path: &Path) -> Result<(), String> {
        let player = Player::open(ctx, path)?;
        self.player = Some(player);
        self.library_open = false;
        Ok(())
    }

    pub fn open_library(&mut self) {
        self.library_entries = scan_recordings();
        self.library_error = if self.library_entries.is_empty() {
            Some("No recordings yet. Start one from the Session menu or type /record.".into())
        } else {
            None
        };
        self.library_open = true;
    }

    pub fn close_player(&mut self) {
        self.player = None;
    }

    pub fn close_library(&mut self) {
        self.library_open = false;
    }

    pub fn has_overlay(&self) -> bool {
        self.clip.is_some() || self.player.is_some() || self.library_open
    }

    /// Close the top recording overlay when Escape is pressed before the composer/TextEdit
    /// consumes the key. A busy clip upload ignores the request.
    pub fn dismiss_top_overlay(&mut self) -> bool {
        if let Some(clip) = &self.clip {
            if clip.busy {
                return false;
            }
            self.clip = None;
            return true;
        }
        if self.player.is_some() {
            self.player = None;
            return true;
        }
        if self.library_open {
            self.library_open = false;
            return true;
        }
        false
    }

    pub fn open_clip_for(&mut self, path: PathBuf, title: Option<String>) {
        let default_title = title.unwrap_or_else(|| read_recording_title(&path));
        let title: String = default_title.chars().take(ompcast::TITLE_MAX).collect();
        self.clip = Some(ClipState {
            path,
            title,
            description: String::new(),
            server: String::new(),
            busy: false,
            result: None,
            error: None,
            rx: None,
        });
    }

    pub fn open_clip_latest(&mut self, title: Option<String>) -> Result<(), String> {
        let entries = scan_recordings();
        let Some(entry) = entries.first() else {
            return Err("no recordings available; start one with /record first".into());
        };
        self.open_clip_for(entry.path.clone(), title);
        Ok(())
    }

    fn poll_clip(&mut self) {
        let Some(clip) = self.clip.as_mut() else { return };
        if !clip.busy {
            return;
        }
        let Some(rx) = clip.rx.as_ref() else {
            clip.busy = false;
            return;
        };
        match rx.try_recv() {
            Ok(result) => {
                clip.busy = false;
                clip.rx = None;
                match result {
                    Ok(url) => {
                        clip.result = Some(url);
                        clip.error = None;
                    }
                    Err(e) => {
                        clip.error = Some(e);
                    }
                }
            }
            Err(TryRecvError::Empty) => {}
            Err(TryRecvError::Disconnected) => {
                clip.busy = false;
                clip.rx = None;
                clip.error = Some("clip upload worker stopped unexpectedly".into());
            }
        }
    }

    fn start_clip_upload(&mut self, ctx: &egui::Context) {
        let Some(clip) = self.clip.as_mut() else { return };
        if clip.busy {
            return;
        }
        if clip.title.trim().chars().count() > ompcast::TITLE_MAX {
            clip.error = Some(format!(
                "title must be at most {} characters",
                ompcast::TITLE_MAX
            ));
            return;
        }
        if clip.description.trim().chars().count() > ompcast::DESCRIPTION_MAX {
            clip.error = Some(format!(
                "description must be at most {} characters",
                ompcast::DESCRIPTION_MAX
            ));
            return;
        }
        let path = clip.path.clone();
        let title = clip.title.clone();
        let description = clip.description.clone();
        let server = clip.server.clone();
        let omp = if self.omp.trim().is_empty() {
            "omp".to_string()
        } else {
            self.omp.clone()
        };
        let (tx, rx) = mpsc::channel::<Result<String, String>>();
        clip.busy = true;
        clip.result = None;
        clip.error = None;
        clip.rx = Some(rx);
        std::thread::spawn(move || {
            let result = (|| -> Result<String, String> {
                let ext = path
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or("")
                    .to_ascii_lowercase();
                let cast_path = if ext == "ompcast" {
                    path.clone()
                } else {
                    let out = path.with_extension("ompcast");
                    let stale = match (fs::metadata(&path), fs::metadata(&out)) {
                        (Ok(src), Ok(dst)) => match (src.modified().ok(), dst.modified().ok()) {
                            (Some(s), Some(d)) => s > d,
                            _ => true,
                        },
                        _ => true,
                    };
                    if stale {
                        convert_nyxcast_to_ompcast(&path, &out)?;
                    }
                    out
                };
                run_omp_clip(&omp, &cast_path, &title, &description, &server)
            })();
            let _ = tx.send(result);
        });
        ctx.request_repaint();
    }

    pub fn render(&mut self, ctx: &egui::Context, pal: &Palette, lang: Lang) -> RecordingEvent {
        let mut event = RecordingEvent::None;
        if ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
            if self.clip.is_some() {
                if !self.clip.as_ref().map(|c| c.busy).unwrap_or(false) {
                    event = RecordingEvent::CloseClip;
                }
            } else if self.player.is_some() {
                event = RecordingEvent::ClosePlayer;
            } else if self.library_open {
                event = RecordingEvent::CloseLibrary;
            }
        }

        if self.library_open && self.player.is_none() {
            let screen = ctx.content_rect();
            let modal_w = (screen.width() - 100.0).clamp(380.0, 760.0);
            let modal_h = (screen.height() - 180.0).clamp(260.0, 620.0);
            egui::Area::new(egui::Id::unique("nyx-recording-library-dim"))
                .order(egui::Order::Middle)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(150));
                    if resp.clicked() {
                        event = RecordingEvent::CloseLibrary;
                    }
                });
            egui::Area::new(egui::Id::unique("nyx-recording-library"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    theme::popup_frame(pal).show(ui, |ui| {
                        ui.set_width(modal_w - 28.0);
                        ui.horizontal(|ui| {
                            paint_icon(ui.painter(), Rect::from_min_size(ui.cursor().min, Vec2::splat(18.0)), Icon::Broadcast, pal.accent2);
                            ui.add_space(22.0);
                            ui.add(egui::Label::new(RichText::new(tr(lang, "Recordings", "录制", "錄製")).font(pal.display(18.0)).color(pal.text)));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, Icon::X, false, true, tr(lang, "Close", "关闭", "關閉")).clicked() {
                                    event = RecordingEvent::CloseLibrary;
                                }
                            });
                        });
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(RichText::new(format!("{} · {}", recordings_dir().to_string_lossy(), omp_recordings_dir().to_string_lossy())).font(pal.mono(10.4)).color(pal.dim)).truncate());
                        ui.add_space(8.0);
                        if let Some(err) = self.library_error.clone() {
                            ui.add(egui::Label::new(RichText::new(err).size(12.0).color(pal.muted)));
                        }
                        ScrollArea::vertical().id_salt("nyx-recording-library-scroll").max_height(modal_h - 90.0).auto_shrink([false, false]).show(ui, |ui| {
                            let count = self.library_entries.len();
                            for i in 0..count {
                                let entry = &self.library_entries[i];
                                let row = egui::Frame::new()
                                    .fill(Color32::from_rgb(17, 16, 27))
                                    .stroke(Stroke::new(1.0, pal.line))
                                    .corner_radius(CornerRadius::same(11))
                                    .inner_margin(Margin::symmetric(12, 9));
                                let mut open = false;
                                let mut clip = false;
                                row.show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.vertical(|ui| {
                                            ui.add(egui::Label::new(RichText::new(&entry.title).size(13.0).color(pal.text)).truncate());
                                            let kind = if entry.is_ompcast { "ompcast" } else { "nyxcast" };
                                            ui.add(egui::Label::new(RichText::new(format!("{kind} · {} · {}", human_size(entry.size), fmt_file_time(entry.modified))).font(pal.mono(10.0)).color(pal.dim)));
                                        });
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            if button(ui, tr(lang, "Play", "播放", "播放"), ButtonKind::Primary, true).clicked() {
                                                open = true;
                                            }
                                            if button_icon(ui, Some(Icon::Broadcast), tr(lang, "Clip", "片段", "片段"), ButtonKind::Secondary, true).clicked() {
                                                clip = true;
                                            }
                                        });
                                    });
                                });
                                if open {
                                    event = RecordingEvent::OpenRecording(entry.path.clone());
                                } else if clip {
                                    event = RecordingEvent::ClipRecording(entry.path.clone());
                                }
                                ui.add_space(6.0);
                            }
                        });
                    });
                });
        }

        if let Some(player) = self.player.as_mut() {
            let screen = ctx.content_rect();
            let modal_w = (screen.width() - 120.0).clamp(420.0, 1060.0);
            let max_img_h = (screen.height() - 300.0).clamp(180.0, 620.0);
            let mut close = false;
            let mut seek: Option<f64> = None;
            let mut toggle_play = false;
            let mut restart = false;
            let mut speed: Option<f32> = None;
            let mut clip = false;
            egui::Area::new(egui::Id::unique("nyx-recording-player-dim"))
                .order(egui::Order::Middle)
                .fixed_pos(screen.min)
                .show(ctx, |ui| {
                    let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                    ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(160));
                    if resp.clicked() {
                        close = true;
                    }
                });
            egui::Area::new(egui::Id::unique("nyx-recording-player"))
                .order(egui::Order::Foreground)
                .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
                .show(ctx, |ui| {
                    theme::popup_frame(pal).show(ui, |ui| {
                        ui.set_width(modal_w - 28.0);
                        ui.horizontal(|ui| {
                            paint_icon(ui.painter(), Rect::from_min_size(ui.cursor().min, Vec2::splat(18.0)), Icon::Broadcast, pal.red);
                            ui.add_space(22.0);
                            ui.add(egui::Label::new(RichText::new(&player.title).font(pal.display(17.0)).color(pal.text)).truncate());
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if icon_button(ui, Icon::X, false, true, tr(lang, "Close", "关闭", "關閉")).clicked() {
                                    close = true;
                                }
                            });
                        });
                        ui.add_space(8.0);
                        let avail_w = ui.available_width();
                        match &mut player.kind {
                            PlayerKind::Nyx(nyx) => {
                                let aspect = if nyx.cast.height > 0 {
                                    nyx.cast.width as f32 / nyx.cast.height as f32
                                } else {
                                    16.0 / 9.0
                                };
                                let img_size = if avail_w / max_img_h > aspect {
                                    Vec2::new(max_img_h * aspect, max_img_h)
                                } else {
                                    Vec2::new(avail_w, (avail_w / aspect).min(max_img_h))
                                };
                                let (rect, _) = ui.allocate_exact_size(
                                    Vec2::new(avail_w, img_size.y.max(120.0)),
                                    Sense::hover(),
                                );
                                let img_rect = Rect::from_center_size(rect.center(), img_size);
                                ui.painter().rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(6, 6, 10));
                                if let Some(tex) = &nyx.texture {
                                    ui.painter().image(
                                        tex.id(),
                                        img_rect,
                                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                        Color32::WHITE,
                                    );
                                } else {
                                    ui.painter().circle_filled(rect.center(), 5.0, pal.red);
                                }
                            }
                            PlayerKind::Omp(omp) => {
                                paint_omp_terminal(ui, ctx, omp, avail_w, max_img_h, pal);
                            }
                        }
                        if let Some(err) = &player.error {
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(RichText::new(err).size(11.4).color(pal.red)));
                        }
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            let play_label = if player.playing {
                                tr(lang, "Pause", "暂停", "暫停")
                            } else {
                                tr(lang, "Play", "播放", "播放")
                            };
                            if button_icon(
                                ui,
                                Some(if player.playing { Icon::Stop } else { Icon::ArrowRight }),
                                play_label,
                                ButtonKind::Primary,
                                true,
                            )
                            .clicked()
                            {
                                toggle_play = true;
                            }
                            if icon_button(ui, Icon::Refresh, false, true, tr(lang, "Restart", "重新开始", "重新開始")).clicked() {
                                restart = true;
                            }
                            if button_icon(
                                ui,
                                Some(Icon::Broadcast),
                                tr(lang, "Clip", "片段", "片段"),
                                ButtonKind::Secondary,
                                true,
                            )
                            .clicked()
                            {
                                clip = true;
                            }
                            ui.add_space(4.0);
                            ui.add(egui::Label::new(
                                RichText::new(format!(
                                    "{} / {}",
                                    fmt_clock(player.position_ms),
                                    fmt_clock(player.duration_ms as f64)
                                ))
                                .font(pal.mono(10.8))
                                .color(pal.muted),
                            ));
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                for s in [2.0f32, 1.0, 0.5] {
                                    let label = if s == 1.0 {
                                        "1×".to_string()
                                    } else {
                                        format!("{s}×")
                                    };
                                    let active = (player.speed - s).abs() < 0.01;
                                    if widgets::button(
                                        ui,
                                        &label,
                                        if active { ButtonKind::Primary } else { ButtonKind::Ghost },
                                        true,
                                    )
                                    .clicked()
                                    {
                                        speed = Some(s);
                                    }
                                }
                            });
                        });
                        let duration = player.duration_ms.max(1) as f64;
                        let mut pos = player.position_ms;
                        ui.spacing_mut().slider_width = (ui.available_width() - 12.0).max(120.0);
                        if ui
                            .add(egui::Slider::new(&mut pos, 0.0..=duration).show_value(false))
                            .changed()
                        {
                            seek = Some(pos);
                        }
                    });
                });
            if close {
                event = RecordingEvent::ClosePlayer;
            } else if clip {
                event = RecordingEvent::ClipRecording(player.source.clone());
            } else if let Some(s) = speed {
                player.speed = s;
            } else if restart {
                player.playing = true;
                player.seek_ms(ctx, 0.0);
                ctx.request_repaint();
            } else if let Some(ms) = seek {
                player.seek_ms(ctx, ms);
            } else if toggle_play {
                player.playing = !player.playing;
                if player.position_ms >= player.duration_ms as f64 {
                    player.seek_ms(ctx, 0.0);
                    player.playing = true;
                }
                player.last_tick = Instant::now();
                ctx.request_repaint();
            }
        }

        if self.clip.is_some() {
            self.render_clip_modal(ctx, pal, lang, &mut event);
        }

        if self.active {
            let elapsed = self.started.map(|s| s.elapsed().as_millis() as f64).unwrap_or(0.0);
            egui::Area::new(egui::Id::unique("nyx-recording-pill"))
                .order(egui::Order::Tooltip)
                .anchor(Align2::CENTER_TOP, Vec2::new(0.0, crate::window_chrome::TITLEBAR_H + 10.0))
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(Color32::from_rgba_unmultiplied(30, 10, 16, 240))
                        .stroke(Stroke::new(1.0, alpha(pal.red, 150)))
                        .corner_radius(CornerRadius::same(19))
                        .inner_margin(Margin::symmetric(12, 5))
                        .show(ui, |ui| {
                            ui.horizontal(|ui| {
                                ui.painter().circle_filled(ui.cursor().min + Vec2::new(5.0, 10.0), 4.0, pal.red);
                                ui.add_space(14.0);
                                ui.add(egui::Label::new(RichText::new(format!("REC {}", fmt_clock(elapsed))).font(pal.mono(10.8)).color(pal.text)));
                                if widgets::button(ui, tr(lang, "Stop", "停止", "停止"), ButtonKind::Danger, true).clicked() {
                                    event = RecordingEvent::Stop;
                                }
                            });
                        });
                });
        }

        event
    }

    fn render_clip_modal(
        &mut self,
        ctx: &egui::Context,
        pal: &Palette,
        lang: Lang,
        event: &mut RecordingEvent,
    ) {
        let screen = ctx.content_rect();
        let modal_w = (screen.width() - 120.0).clamp(420.0, 640.0);
        let Some(clip) = self.clip.as_mut() else { return };
        let composer_id = Id::unique("nyx-composer-input");
        let title_id = Id::unique("nyx-clip-title");
        if ctx.memory(|m| m.focused() == Some(composer_id) || m.focused().is_none()) {
            ctx.memory_mut(|m| m.request_focus(title_id));
        }
        let mut close = false;
        let mut upload = false;
        let mut copy = false;
        let mut open_url: Option<String> = None;
        let shortcut_upload = !clip.busy
            && clip.result.is_none()
            && clip.error.is_none()
            && ctx.input_mut(|i| {
                if i.key_pressed(egui::Key::Enter) && !i.modifiers.shift && !i.modifiers.alt {
                    i.events.retain(|ev| {
                        !matches!(
                            ev,
                            egui::Event::Key {
                                key: egui::Key::Enter,
                                pressed: true,
                                ..
                            }
                        )
                    });
                    true
                } else {
                    false
                }
            });

        egui::Area::new(egui::Id::unique("nyx-clip-dim"))
            .order(egui::Order::Middle)
            .fixed_pos(screen.min)
            .show(ctx, |ui| {
                let (rect, resp) = ui.allocate_exact_size(screen.size(), Sense::click());
                ui.painter().rect_filled(rect, CornerRadius::ZERO, Color32::from_black_alpha(170));
                if resp.clicked() && !clip.busy {
                    close = true;
                }
            });
        egui::Area::new(egui::Id::unique("nyx-clip-modal"))
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .show(ctx, |ui| {
                theme::popup_frame(pal).show(ui, |ui| {
                    ui.set_width(modal_w - 28.0);
                    ui.horizontal(|ui| {
                        paint_icon(
                            ui.painter(),
                            Rect::from_min_size(ui.cursor().min, Vec2::splat(18.0)),
                            Icon::Broadcast,
                            pal.accent2,
                        );
                        ui.add_space(22.0);
                        ui.add(
                            egui::Label::new(
                                RichText::new(tr(lang, "Share clip", "共享录制片段", "分享錄製片段"))
                                    .font(pal.display(17.5))
                                    .color(pal.text),
                            ),
                        );
                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                            if icon_button(
                                ui,
                                Icon::X,
                                false,
                                !clip.busy,
                                tr(lang, "Close", "关闭", "關閉"),
                            )
                            .clicked()
                            {
                                close = true;
                            }
                        });
                    });
                    ui.add_space(5.0);
                    widgets::paragraph(
                        ui,
                        tr(
                            lang,
                            "Uses omp clip to upload to live.omp.sh. Sign in to Stencil with /login in omp, or set STENCIL_API_KEY.",
                            "使用 omp clip 上传到 live.omp.sh。请在 omp 中通过 /login 登录 Stencil，或设置 STENCIL_API_KEY。",
                            "使用 omp clip 上傳到 live.omp.sh。請在 omp 中透過 /login 登入 Stencil，或設定 STENCIL_API_KEY。",
                        ),
                        11.8,
                        pal.muted,
                        modal_w - 56.0,
                    );
                    ui.add_space(6.0);
                    let file_label = clip
                        .path
                        .file_name()
                        .map(|s| s.to_string_lossy().to_string())
                        .unwrap_or_else(|| clip.path.to_string_lossy().to_string());
                    ui.add(
                        egui::Label::new(RichText::new(file_label).font(pal.mono(10.6)).color(pal.dim))
                            .truncate(),
                    );
                    ui.add_space(10.0);

                    if let Some(url) = clip.result.clone() {
                        ui.add(egui::Label::new(
                            RichText::new(tr(lang, "Clip uploaded", "片段已上传", "片段已上傳"))
                                .size(12.6)
                                .color(pal.accent2),
                        ));
                        ui.add_space(6.0);
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(10))
                            .inner_margin(Margin::symmetric(10, 8))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 56.0);
                                ui.add(
                                    egui::Label::new(RichText::new(&url).font(pal.mono(11.4)).color(pal.text))
                                        .selectable(true),
                                );
                            });
                        ui.add_space(8.0);
                        ui.horizontal(|ui| {
                            if button_icon(
                                ui,
                                Some(Icon::Copy),
                                tr(lang, "Copy link", "复制链接", "複製連結"),
                                ButtonKind::Primary,
                                true,
                            )
                            .clicked()
                            {
                                copy = true;
                            }
                            if button_icon(
                                ui,
                                Some(Icon::External),
                                tr(lang, "Open in browser", "在浏览器中打开", "在瀏覽器中開啟"),
                                ButtonKind::Secondary,
                                true,
                            )
                            .clicked()
                            {
                                open_url = Some(url);
                            }
                            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                if button(ui, tr(lang, "Done", "完成", "完成"), ButtonKind::Ghost, true)
                                    .clicked()
                                {
                                    close = true;
                                }
                            });
                        });
                    } else {
                        let mut title_buf = clip.title.clone();
                        let mut desc_buf = clip.description.clone();
                        let mut server_buf = clip.server.clone();
                        let wait = clip.busy;
                        ui.add(egui::Label::new(
                            RichText::new(tr(lang, "Clip title", "片段标题", "片段標題"))
                                .size(11.2)
                                .color(pal.muted),
                        ));
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(9, 6))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 56.0);
                                ui.add_enabled(
                                    !wait,
                                    TextEdit::singleline(&mut title_buf)
                                        .id(Id::unique("nyx-clip-title"))
                                        .frame(egui::Frame::NONE)
                                        .desired_width(f32::INFINITY)
                                        .hint_text(RichText::new(tr(lang, "Clip title", "片段标题", "片段標題")).color(pal.dim))
                                        .text_color(pal.text),
                                );
                            });
                        ui.horizontal(|ui| {
                            ui.add_space(2.0);
                            ui.add(
                                egui::Label::new(
                                    RichText::new(format!(
                                        "{}/{}",
                                        title_buf.chars().count(),
                                        ompcast::TITLE_MAX
                                    ))
                                    .font(pal.mono(9.8))
                                    .color(if title_buf.chars().count() > ompcast::TITLE_MAX {
                                        pal.red
                                    } else {
                                        pal.dim
                                    }),
                                ),
                            );
                        });
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(
                            RichText::new(tr(lang, "Description", "描述", "描述"))
                                .size(11.2)
                                .color(pal.muted),
                        ));
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(9, 6))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 56.0);
                                ui.add_enabled(
                                    !wait,
                                    TextEdit::multiline(&mut desc_buf)
                                        .id(Id::unique("nyx-clip-desc"))
                                        .frame(egui::Frame::NONE)
                                        .desired_rows(3)
                                        .desired_width(f32::INFINITY)
                                        .hint_text(RichText::new(tr(lang, "Optional description shown under the player", "可选描述，显示在播放器下方", "可選描述，顯示在播放器下方")).color(pal.dim))
                                        .text_color(pal.text2),
                                );
                            });
                        ui.add_space(6.0);
                        ui.add(egui::Label::new(
                            RichText::new(tr(lang, "Server (optional)", "服务器（可选）", "伺服器（可選）"))
                                .size(11.2)
                                .color(pal.muted),
                        ));
                        egui::Frame::new()
                            .fill(Color32::from_rgb(10, 9, 16))
                            .stroke(Stroke::new(1.0, pal.line))
                            .corner_radius(CornerRadius::same(9))
                            .inner_margin(Margin::symmetric(9, 6))
                            .show(ui, |ui| {
                                ui.set_width(modal_w - 56.0);
                                ui.add_enabled(
                                    !wait,
                                    TextEdit::singleline(&mut server_buf)
                                        .id(Id::unique("nyx-clip-server"))
                                        .frame(egui::Frame::NONE)
                                        .desired_width(f32::INFINITY)
                                        .hint_text(RichText::new("omp stream.serverUrl (https://live.omp.sh)").font(pal.mono(10.6)).color(pal.dim))
                                        .text_color(pal.text2),
                                );
                            });
                        ui.add_space(4.0);
                        ui.add(egui::Label::new(
                            RichText::new(tr(lang, "Defaults to omp's stream.serverUrl setting.", "默认使用 omp 的 stream.serverUrl 设置。", "預設使用 omp 的 stream.serverUrl 設定。"))
                                .size(10.4)
                                .color(pal.dim),
                        ));
                        clip.title = title_buf.chars().take(ompcast::TITLE_MAX + 32).collect();
                        clip.description = desc_buf.chars().take(ompcast::DESCRIPTION_MAX + 200).collect();
                        clip.server = server_buf;
                        if let Some(err) = &clip.error {
                            ui.add_space(8.0);
                            ui.add(egui::Label::new(RichText::new(err).size(11.6).color(pal.red)));
                        }
                        if wait {
                            ui.add_space(8.0);
                            ui.horizontal(|ui| {
                                widgets::spinner(ui, 16.0);
                                ui.add(egui::Label::new(
                                    RichText::new(tr(lang, "Uploading clip…", "正在上传片段…", "正在上傳片段…"))
                                        .size(11.8)
                                        .color(pal.muted),
                                ));
                            });
                        }
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            if button(
                                ui,
                                tr(lang, "Upload", "上传", "上傳"),
                                ButtonKind::Primary,
                                !wait
                                    && !clip.title.trim().is_empty()
                                    && clip.title.trim().chars().count() <= ompcast::TITLE_MAX
                                    && clip.description.trim().chars().count()
                                        <= ompcast::DESCRIPTION_MAX,
                            )
                            .clicked()
                            {
                                upload = true;
                            }
                            if button(ui, tr(lang, "Cancel", "取消", "取消"), ButtonKind::Ghost, !wait).clicked() {
                                close = true;
                            }
                        });
                    }
                });
            });

        if copy {
            if let Some(url) = &clip.result {
                ctx.copy_text(url.clone());
            }
        }
        if let Some(url) = &open_url {
            let _ = webbrowser::open(url);
        }
        if upload || shortcut_upload {
            self.start_clip_upload(ctx);
        }
        if close {
            *event = RecordingEvent::CloseClip;
        }
    }
}

impl RecordingController {
    /// Tear down the modal state after the app handles a close event.
    pub fn close_clip(&mut self) {
        if !self.clip.as_ref().map(|c| c.busy).unwrap_or(false) {
            self.clip = None;
        }
    }
}

// ---------------------------------------------------------------------------
// Native .ompcast terminal renderer
// ---------------------------------------------------------------------------

fn ansi_color(rgb: ompcast::Rgb, alpha: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(rgb.r, rgb.g, rgb.b, alpha)
}

fn format_spans(spans: &[AnsiSpan], font_id: FontId) -> Vec<(String, egui::TextFormat)> {
    let default_fg = Color32::from_rgb(214, 216, 228);
    let mut out = Vec::with_capacity(spans.len());
    for span in spans {
        let reverse = span.style.reverse;
        let mut fg = span.style.fg.map(|c| ansi_color(c, 255)).unwrap_or(default_fg);
        let mut bg = span.style.bg.map(|c| ansi_color(c, 255));
        if reverse {
            let swapped_fg = bg.unwrap_or(Color32::from_rgb(12, 12, 18));
            let swapped_bg = Some(fg);
            fg = swapped_fg;
            bg = swapped_bg;
        }
        if span.style.dim {
            fg = fg.gamma_multiply(0.65);
        }
        if span.style.bold && span.style.fg.is_none() {
            fg = Color32::from_rgb(245, 246, 252);
        }
        let underline = if span.style.underline {
            Stroke::new(1.0, fg)
        } else {
            Stroke::NONE
        };
        let format = egui::TextFormat {
            font_id: font_id.clone(),
            color: fg,
            background: bg.unwrap_or(Color32::TRANSPARENT),
            italics: span.style.italic,
            underline,
            ..Default::default()
        };
        out.push((span.text.clone(), format));
    }
    out
}

fn build_row_job(line: &str, font_id: FontId) -> egui::text::LayoutJob {
    let spans = ompcast::parse_ansi_line(line);
    let mut job = egui::text::LayoutJob::default();
    job.wrap.max_width = f32::INFINITY;
    job.keep_trailing_whitespace = true;
    for (text, format) in format_spans(&spans, font_id) {
        job.append(&text, 0.0, format);
    }
    job
}

fn block_art_image(state: &TerminalState) -> Option<egui::ColorImage> {
    let cols = state.cols as usize;
    let rows = state.rows as usize;
    if cols == 0 || rows == 0 {
        return None;
    }
    let mut pixels = vec![0u8; cols * rows * 2 * 4];
    let default = ompcast::Rgb::new(6, 6, 10);
    for r in 0..rows {
        let line = state.viewport.get(r).map(String::as_str).unwrap_or("");
        let spans = ompcast::parse_ansi_line(line);
        let mut col = 0usize;
        for span in spans {
            let bg = span.style.bg.unwrap_or(default);
            let fg = span.style.fg.unwrap_or(bg);
            for ch in span.text.chars() {
                if col >= cols {
                    return None;
                }
                let (top, bottom) = match ch {
                    ' ' => (bg, bg),
                    '\u{2580}' => (fg, bg),
                    _ => return None,
                };
                let set = |pixels: &mut Vec<u8>, y: usize, c: ompcast::Rgb| {
                    let off = (y * cols + col) * 4;
                    pixels[off] = c.r;
                    pixels[off + 1] = c.g;
                    pixels[off + 2] = c.b;
                    pixels[off + 3] = 255;
                };
                set(&mut pixels, r * 2, top);
                set(&mut pixels, r * 2 + 1, bottom);
                col += 1;
            }
        }
        if col != cols {
            return None;
        }
    }
    Some(egui::ColorImage::from_rgba_unmultiplied(
        [cols, rows * 2],
        &pixels,
    ))
}

fn paint_omp_terminal(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    omp: &mut OmpPlayer,
    avail_w: f32,
    max_h: f32,
    pal: &Palette,
) {
    if omp.block_checked_rev != omp.revision {
        omp.block_texture = block_art_image(&omp.state).map(|image| {
            ctx.load_texture(
                format!("nyx-ompcast-block-{}", omp.revision),
                image,
                TextureOptions::NEAREST,
            )
        });
        omp.block_checked_rev = omp.revision;
    }
    if let Some(texture) = &omp.block_texture {
        let [w, h] = texture.resolution();
        let aspect = if h > 0 { w as f32 / h as f32 } else { 16.0 / 9.0 };
        let img_size = if avail_w / max_h > aspect {
            Vec2::new(max_h * aspect, max_h)
        } else {
            Vec2::new(avail_w, (avail_w / aspect).min(max_h))
        };
        let (rect, _) = ui.allocate_exact_size(
            Vec2::new(avail_w, img_size.y.max(120.0)),
            Sense::hover(),
        );
        let img_rect = Rect::from_center_size(rect.center(), img_size);
        ui.painter()
            .rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(6, 6, 10));
        ui.painter().image(
            texture.id(),
            img_rect,
            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
            Color32::WHITE,
        );
        return;
    }
    let probe = ctx.fonts_mut(|f| {
        f.layout_no_wrap("M".to_string(), FontId::monospace(10.0), Color32::WHITE)
            .size()
    });
    let unit_w = (probe.x / 10.0).max(0.1);
    let unit_h = (probe.y / 10.0).max(0.1);
    let cols = omp.state.cols.max(1) as f32;
    let rows_n = omp.state.rows.max(1) as f32;
    let font_size = (avail_w / (cols * unit_w))
        .min(max_h / (rows_n * unit_h))
        .clamp(3.0, 22.0);
    let cell_w = unit_w * font_size;
    let line_h = unit_h * font_size;
    let total_w = cols * cell_w;
    let total_h = rows_n * line_h;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(avail_w, total_h.max(120.0)), Sense::hover());
    let area = Rect::from_center_size(rect.center(), Vec2::new(total_w.min(avail_w), total_h));
    ui.painter().rect_filled(rect, CornerRadius::same(10), Color32::from_rgb(6, 6, 10));
    ui.painter()
        .rect_filled(area, CornerRadius::same(6), Color32::from_rgb(8, 8, 13));
    let rows = omp.state.rows_clamped(omp.state.rows as usize);
    if (omp.font_size - font_size).abs() > 0.01 || omp.cache.len() != rows.len() {
        omp.cache.clear();
        omp.font_size = font_size;
    }
    omp.cache.resize_with(rows.len(), || OmpRowCache {
        source: String::new(),
        galley: None,
    });
    let font_id = FontId::monospace(font_size);
    for (i, row) in rows.iter().enumerate() {
        let cache = &mut omp.cache[i];
        if cache.galley.is_none() || cache.source != *row {
            let job = build_row_job(row, font_id.clone());
            cache.source = row.clone();
            cache.galley = Some(ctx.fonts_mut(|f| f.layout_job(job)));
        }
        if let Some(galley) = &cache.galley {
            ui.painter().galley(
                Pos2::new(area.left(), area.top() + i as f32 * line_h),
                galley.clone(),
                pal.text,
            );
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn writes_and_reads_nyxcast_frames() {
        let dir = std::env::temp_dir().join(format!("nyx-rec-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let path = dir.join("sample.nyxcast");
        let (tx, rx) = mpsc::channel();
        let thread_path = path.clone();
        let handle = std::thread::spawn(move || writer_thread(rx, thread_path, "Test".into()));
        for (i, at) in [0u64, 125u64].into_iter().enumerate() {
            let mut rgba = vec![0u8; 4 * 3 * 4];
            rgba[i] = 255;
            tx.send(RawFrame { at_ms: at, width: 4, height: 3, rgba }).unwrap();
        }
        drop(tx);
        let out = handle.join().unwrap().unwrap();
        assert_eq!(out, path);
        let cast = NyxCastFile::open(&out).unwrap();
        assert_eq!(cast.title, "Test");
        assert_eq!((cast.width, cast.height), (4, 3));
        assert_eq!(cast.frames.len(), 2);
        assert_eq!(cast.duration_ms(), 125);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn exports_ompcast_from_nyxcast() {
        let dir = std::env::temp_dir().join(format!("nyx-rec-omp-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        let src = dir.join("sample.nyxcast");
        let dst = dir.join("sample.ompcast");
        let (tx, rx) = mpsc::channel();
        let thread_src = src.clone();
        let handle = std::thread::spawn(move || writer_thread(rx, thread_src, "Export".into()));
        for (i, at) in [0u64, 125u64].into_iter().enumerate() {
            let mut rgba = vec![0u8; 4 * 16 * 10];
            for px in 0..(16 * 10) {
                rgba[px * 4] = if i == 0 { 20 } else { 200 };
                rgba[px * 4 + 1] = (px % 16) as u8 * 15;
                rgba[px * 4 + 2] = 80;
                rgba[px * 4 + 3] = 255;
            }
            tx.send(RawFrame { at_ms: at, width: 16, height: 10, rgba }).unwrap();
        }
        drop(tx);
        handle.join().unwrap().unwrap();
        convert_nyxcast_to_ompcast(&src, &dst).unwrap();
        let cast = OmpCast::open(&dst).unwrap();
        assert_eq!(cast.title, "Export");
        assert_eq!(cast.events.len(), 2);
        let mut state = TerminalState::new(cast.cols, cast.rows);
        for (_, frame) in &cast.events {
            state.apply(frame);
        }
        assert_eq!(state.viewport.len(), cast.rows as usize);
        assert!(state.viewport.iter().any(|r| r.contains('\u{2580}') || r.contains(' ')));
        let image = block_art_image(&state).expect("exported frames are decodable block art");
        assert_eq!(image.resolution(), [cast.cols as usize, cast.rows as usize * 2]);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn clip_command_args_are_well_formed() {
        // Validate limits locally; the actual `omp clip` call is covered by the CLI smoke test.
        assert!(ompcast::TITLE_MAX >= 120);
        let title = "x".repeat(ompcast::TITLE_MAX + 1);
        let dummy = std::env::temp_dir().join("nyx-clip-dummy.ompcast");
        let err = run_omp_clip("omp", &dummy, &title, "", "").unwrap_err();
        assert!(err.contains("title must be at most"));
    }
}
