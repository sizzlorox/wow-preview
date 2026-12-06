// Release builds are GUI-only on Windows; do not open a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod config;
mod icon;
mod platform;
mod theme;
mod tray;
mod ui;
mod wtf;

use eframe::egui;

fn main() -> eframe::Result {
    let (store, settings, notice) = config::Store::open();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(ui::PANEL_SIZE)
            .with_resizable(false)
            .with_maximize_button(false)
            .with_window_level(ui::level(settings.always_on_top))
            .with_icon(egui::IconData {
                rgba: icon::rgba(64),
                width: 64,
                height: 64,
            }),
        ..Default::default()
    };
    eframe::run_native(
        tray::TITLE,
        options,
        Box::new(move |cc| {
            Ok(Box::new(ui::Panel::new(
                &cc.egui_ctx,
                store,
                settings,
                notice,
            )))
        }),
    )
}
