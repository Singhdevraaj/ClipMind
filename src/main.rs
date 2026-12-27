#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod ai;
mod classifier;
mod clipboard;
mod database;
mod history;
mod image_store;
mod models;
mod ocr;
mod platform;
mod shortcuts;
mod ui;

use eframe::egui;

fn main() -> eframe::Result {
    let start_hidden = std::env::args().any(|arg| arg == "--background");

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ClipMind")
        .with_inner_size([580.0, 660.0])
        .with_min_inner_size([520.0, 460.0])
        .with_visible(!start_hidden);

    if let Some((rgba, width, height)) = platform::load_app_icon_rgba() {
        viewport = viewport.with_icon(egui::IconData {
            rgba,
            width,
            height,
        });
    }

    let options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "ClipMind",
        options,
        Box::new(move |cc| {
            platform::set_regular_policy();
            Ok(Box::new(ui::ClipMindApp::new(cc, start_hidden)))
        }),
    )
}
