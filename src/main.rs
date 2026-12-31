#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(deprecated)]

mod app;
mod audio;
mod backend;
mod bidi;
mod call;
mod camera;
mod demo;
mod docview;
mod emoji;
mod icon;
mod format;
mod kinds;
mod links;
mod media;
mod motion;
mod net;
mod place;
mod raster;
mod sounds;
mod store;
mod sys;
mod theme;
mod video;

fn main() {
    let demo = std::env::args().any(|a| a == "--demo");
    // `--demo` with `WRS_HEADLESS=<folder>`: automated UI tests without a window
    let headless = demo.then(|| std::env::var_os("WRS_HEADLESS")).flatten().map(std::path::PathBuf::from);
    if let Some(dir) = &headless {
        sys::start_headless(dir);
    }
    call::install();
    let hidden = std::env::args().any(|a| a == "--background");
    // (a hidden start at sign-in leaves an already running copy alone)
    if !demo && !sys::claim_main_instance(!hidden) {
        return; // already open; it was brought to the front
    }
    if !demo {
        FileLog::install();
        let _ = std::thread::Builder::new().name("cache-cleanup".into()).spawn(media::prune_caches);
    }
    if let Some(dir) = headless {
        backend::headless(move |ctx| app::App::new(ctx, demo), &dir);
        return;
    }
    let (rgba, width, height) = icon::rgba(64);
    let viewport = egui::ViewportBuilder::default()
        .with_title(sys::TITLE)
        .with_app_id("whatsapp-rs")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([720.0, 480.0])
        .with_icon(egui::IconData { rgba, width, height });
    // started with Windows by "Background notifications": no window until you open it
    if let Err(e) = backend::run(viewport, hidden, move |ctx| app::App::new(ctx, demo)) {
        eprintln!("{e}");
    }
}

/// This app's warnings and errors, and what calls do, in whatsapp.log next to the session (a
/// fresh file each run; the one before is kept as whatsapp.previous.log), so a failure that
/// only shows as "didn't work" in the UI leaves a reason behind.
struct FileLog(std::sync::Mutex<std::fs::File>);

impl FileLog {
    fn install() {
        let path = store::data_dir().join("whatsapp.log");
        // the last run's stays, for a problem noticed only after restarting
        let _ = std::fs::rename(&path, path.with_extension("previous.log"));
        let Ok(f) = std::fs::File::create(&path) else { return };
        if log::set_boxed_logger(Box::new(FileLog(std::sync::Mutex::new(f)))).is_ok() {
            log::set_max_level(log::LevelFilter::Info);
        }
    }
}

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        let t = m.target();
        // (the binary is `whatsapp`, so that's this app's module path, not `whatsapp_rs`)
        let ours = t == "whatsapp" || t.starts_with("whatsapp::");
        // the protocol library's own words about calls and refused stanzas, so a call that
        // "didn't work" says why
        let calls = t.contains("voip") || t.contains("call") || t == "Client/Ack" || t == "Client/TcToken";
        m.level() <= log::Level::Info && (ours || calls)
    }
    fn log(&self, r: &log::Record) {
        if self.enabled(r.metadata()) {
            use std::io::Write;
            let t = chrono::Local::now().format("%Y-%m-%d %H:%M:%S");
            if let Ok(mut f) = self.0.lock() {
                let _ = writeln!(f, "{t} {} {}", r.level(), r.args());
            }
        }
    }
    fn flush(&self) {}
}
