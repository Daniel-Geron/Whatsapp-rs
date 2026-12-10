#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
#![allow(deprecated)]

mod app;
mod audio;
mod backend;
mod bidi;
mod demo;
mod icon;
mod media;
mod net;
mod raster;
mod sounds;
mod store;
mod sys;
mod theme;

fn main() {
    let demo = std::env::args().any(|a| a == "--demo");
    if !demo && !sys::claim_main_instance() {
        return; // already open; it was brought to the front
    }
    let (rgba, width, height) = icon::rgba(64);
    let viewport = egui::ViewportBuilder::default()
        .with_title(sys::TITLE)
        .with_app_id("whatsapp-rs")
        .with_inner_size([1200.0, 800.0])
        .with_min_inner_size([720.0, 480.0])
        .with_icon(egui::IconData { rgba, width, height });
    if let Err(e) = backend::run(viewport, move |ctx| app::App::new(ctx, demo)) {
        eprintln!("{e}");
    }
}
