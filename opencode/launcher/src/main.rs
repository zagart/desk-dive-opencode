#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

use deskdive_opencode_launcher::app::App;

fn main() -> eframe::Result<()> {
    let options = eframe::NativeOptions {
        viewport: eframe::egui::ViewportBuilder::default()
            .with_inner_size([780.0, 648.0])
            .with_min_inner_size([620.0, 520.0])
            .with_title("DeskDive + OpenCode Setup"),
        centered: true,
        persist_window: false,
        ..Default::default()
    };
    eframe::run_native(
        "DeskDive + OpenCode Setup",
        options,
        Box::new(|_cc| Ok(Box::new(App::new()))),
    )
}
