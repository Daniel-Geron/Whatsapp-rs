#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(deprecated)]

mod app;
mod audio;
mod backend;
mod bidi;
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
mod raster;
mod sounds;
mod store;
mod sys;
mod theme;
mod video;

fn main() {
    let demo = std::env::args().any(|a| a == "--demo");
    let hidden = std::env::args().any(|a| a == "--background");
    // (a hidden start at sign-in leaves an already running copy alone)
    if !demo && !sys::claim_main_instance(!hidden) {
        return; // already open; it was brought to the front
    }
    if !demo {
        FileLog::install();
        let _ = std::thread::Builder::new().name("cache-cleanup".into()).spawn(media::prune_caches);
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

/// This app's warnings and errors, in whatsapp.log next to the session (a fresh file each
/// run), so a failure that only shows as "didn't work" in the UI leaves a reason behind.
struct FileLog(std::sync::Mutex<std::fs::File>);

impl FileLog {
    fn install() {
        let Ok(f) = std::fs::File::create(store::data_dir().join("whatsapp.log")) else { return };
        if log::set_boxed_logger(Box::new(FileLog(std::sync::Mutex::new(f)))).is_ok() {
            log::set_max_level(log::LevelFilter::Warn);
        }
    }
}

impl log::Log for FileLog {
    fn enabled(&self, m: &log::Metadata) -> bool {
        m.level() <= log::Level::Warn && m.target().starts_with("whatsapp_rs")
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
