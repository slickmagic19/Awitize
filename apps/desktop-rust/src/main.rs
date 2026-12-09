// Awitize — native Rust desktop player. No webview, no JavaScript: egui paints
// the shell and the Rust music-api sidecar answers every data call.

mod api;
mod app;
mod audio;
mod icons;
mod jobs;
mod lyrics;
mod model;
mod motion;
mod sidecar;
mod store;
mod sync;
mod theme;
mod updater;
mod ui;

use std::path::PathBuf;

use eframe::egui;

fn main() -> eframe::Result {
    // A downloaded update lands on the next boot, once the old process is gone.
    let _ = updater::apply_pending();
    let dir = std::env::var("AWITIZE_DATA_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| store::default_dir());
    let base = std::env::var("AWITIZE_API").unwrap_or_else(|_| "http://127.0.0.1:8765".to_string());
    let mut owned = sidecar::ensure(&base);
    // The shipped app icon, taken from the release we are porting.
    let icon = eframe::icon_data::from_png_bytes(include_bytes!("../assets/icon.png")).ok();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size([1200.0, 760.0])
            .with_min_inner_size([1100.0, 680.0])
            .with_maximized(true)
            .with_visible(true)
            .with_icon(icon.unwrap_or_default())
            .with_title("Awitize")
            .with_app_id("com.awitize.player"),
        ..Default::default()
    };
    let result = eframe::run_native(
        "Awitize",
        options,
        Box::new(move |cc| Ok(Box::new(app::App::new(cc, dir)))),
    );
    if let Some(child) = owned.as_mut() {
        let _ = child.kill();
    }
    result
}
