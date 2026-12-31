mod ai;
mod backup;
mod classifier;
mod clipboard;
mod database;
mod history;
mod image_store;
mod macos;
mod models;
mod nl_search;
mod ocr;
mod related;
mod screenshot_intel;
mod screenshot_source;
mod shortcuts;
mod ui;
mod workflows;

use eframe::egui;

fn main() -> eframe::Result {
    let start_hidden = std::env::args().any(|arg| arg == "--background");

    let mut viewport = egui::ViewportBuilder::default()
        .with_title("ClipMind")
        .with_inner_size([560.0, 560.0])
        .with_min_inner_size([460.0, 400.0])
        .with_fullsize_content_view(true)
        .with_titlebar_shown(false)
        .with_titlebar_buttons_shown(false)
        .with_title_shown(false)
        .with_visible(!start_hidden);

    if let Some((rgba, width, height)) = macos::load_app_icon_rgba() {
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
            macos::set_regular_policy();
            Ok(Box::new(ui::ClipMindApp::new(cc, start_hidden)))
        }),
    )
}
