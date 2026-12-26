//! Nyx — a nocturne for omp. A native, cross-platform desktop client for oh-my-pi.
//!
//! One process: native window, native Rust backend, and the real `omp --mode rpc-ui` worker.
mod app;
mod backend;
mod config;
mod extras;
mod i18n;
mod integrations;
mod markdown;
mod omp;
mod omp_i18n;
mod ompcast;
mod overlays;
mod pages;
mod protocol;
mod recording;
mod settings;
mod single_instance;
mod smooth_text;
mod syntax;
mod theme;
mod tray;
mod update;
mod widgets;
mod window_chrome;

use app::NyxApp;
use eframe::egui;
use std::sync::Arc;

const APP_VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() -> eframe::Result {
    let args: Vec<String> = std::env::args().skip(1).collect();
    if args.iter().any(|a| a == "--help" || a == "-h") {
        print_help();
        return Ok(());
    }
    if args.iter().any(|a| a == "--version" || a == "-V") {
        println!("Nyx {APP_VERSION}");
        return Ok(());
    }
    let (startup, size) = match parse_startup_args(&args) {
        Ok(v) => v,
        Err(e) => {
            eprintln!("nyx: {e} (try --help)");
            std::process::exit(2);
        }
    };

    // One Nyx instance per profile: additional launches activate the existing window. The
    // guard lives until `run_native` returns so the lock covers the whole process lifetime.
    let _instance_guard = match single_instance::acquire() {
        Ok(single_instance::AcquireOutcome::Primary(guard)) => guard,
        Ok(single_instance::AcquireOutcome::AlreadyRunning { pid }) => {
            let focused = single_instance::notify_existing(pid);
            eprintln!(
                "nyx: already running{}",
                if focused { "" } else { " (could not focus the existing window)" }
            );
            return Ok(());
        }
        Err(e) => {
            eprintln!("nyx: could not acquire the single-instance lock: {e}");
            std::process::exit(1);
        }
    };

    let viewport = egui::ViewportBuilder::default()
        .with_title("Nyx")
        .with_app_id("Nyx")
        .with_decorations(false)
        .with_inner_size([size.0, size.1])
        .with_min_inner_size([1024.0, 700.0])
        .with_icon(Arc::new(make_icon()));

    let options = eframe::NativeOptions {
        viewport,
        centered: true,
        ..Default::default()
    };

    eframe::run_native(
        "Nyx",
        options,
        Box::new(move |cc| Ok(Box::new(NyxApp::new(cc, startup)))),
    )
}

fn parse_startup_args(args: &[String]) -> Result<(app::StartupOptions, (f32, f32)), String> {
    let mut startup = app::StartupOptions { screenshot_delay_ms: 2500, ..Default::default() };
    let mut size = (1440.0_f32, 900.0_f32);
    let mut i = 0;
    while i < args.len() {
        let arg = args[i].as_str();
        let mut next = |name: &str| -> Result<String, String> {
            i += 1;
            args.get(i).cloned().ok_or_else(|| format!("`{name}` requires a value"))
        };
        match arg {
            "--screenshot" => startup.screenshot = Some(next("--screenshot")?.into()),
            "--view" => {
                let raw = next("--view")?;
                startup.view = Some(app::View::from_name(&raw).ok_or_else(|| format!("unknown view `{raw}`"))?);
            }
            "--play" => startup.play = Some(next("--play")?.into()),
            "--settings-tab" => {
                let raw = next("--settings-tab")?;
                startup.settings_tab = Some(
                    crate::settings::SettingsTab::from_name(&raw)
                        .ok_or_else(|| format!("unknown settings tab `{raw}`"))?,
                );
            }
            "--lang" => {
                let raw = next("--lang")?;
                let code = match raw.as_str() {
                    "en" | "English" => "en",
                    "zh" | "zh-cn" | "zh-CN" | "简体中文" => "zh-CN",
                    "zh-tw" | "zh-TW" | "繁體中文" => "zh-TW",
                    other => other,
                };
                startup.lang = Some(crate::i18n::Lang::from_code(code));
            }
            "--delay-ms" => {
                let raw = next("--delay-ms")?;
                startup.screenshot_delay_ms = raw.parse().map_err(|_| format!("invalid --delay-ms `{raw}`"))?;
            }
            "--size" => {
                let raw = next("--size")?;
                let (w, h) = raw.split_once('x').ok_or_else(|| format!("invalid --size `{raw}` (expected WIDTHxHEIGHT)"))?;
                size = (
                    w.parse().map_err(|_| format!("invalid width in --size `{raw}`"))?,
                    h.parse().map_err(|_| format!("invalid height in --size `{raw}`"))?,
                );
            }
            other => return Err(format!("unknown argument `{other}`")),
        }
        i += 1;
    }
    Ok((startup, size))
}

fn print_help() {
    println!(
        "Nyx {APP_VERSION} — a nocturne for omp. A native, cross-platform GUI client for oh-my-pi.

USAGE:
    nyx

The window is the client: it launches `omp --mode rpc-ui` itself, reads omp's
settings from `omp config path` (normally ~/.omp/agent), and keeps Nyx
preferences in ~/.nyx/config.json. No local server or browser is involved.

OPTIONS:
    -h, --help               Show help
    -V, --version            Show version
    --screenshot <PATH>      Render the framebuffer to a PNG and exit (QA / headless capture)
    --view <VIEW>            Startup view: chat|sessions|models|usage|agents|workers|integrations|settings
    --play <PATH>            Open a .nyxcast or .ompcast recording in the player on startup
    --settings-tab <TAB>     Settings tab: general|omp|files|shortcuts|updates
    --lang <CODE>            Override UI language: en|zh-CN|zh-TW
    --delay-ms <N>           Delay before --screenshot capture (default 2500)
    --size <WxH>             Initial inner window size (default 1440x900)
"
    );
}

fn make_icon() -> egui::IconData {
    // The Night Iris mark lives in assets/logo.svg; the pre-rendered PNG is embedded so the
    // window icon and the in-app brand tile share one source of truth.
    let bytes = include_bytes!("../assets/icon.png");
    match image::load_from_memory(bytes) {
        Ok(img) => {
            let img = img.resize(128, 128, image::imageops::FilterType::Lanczos3).to_rgba8();
            egui::IconData { rgba: img.into_raw(), width: 128, height: 128 }
        }
        Err(_) => egui::IconData::default(),
    }
}
