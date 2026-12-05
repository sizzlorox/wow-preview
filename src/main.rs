// Release builds are GUI-only on Windows; do not open a console window.
#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod app;
mod config;
mod platform;
mod theme;
mod tray;
mod ui;

use eframe::egui;

fn main() -> eframe::Result {
    let (store, settings, notice) = config::Store::open();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(settings.panel_size)
            .with_min_inner_size([360., 240.])
            .with_max_inner_size([3840., 2160.])
            .with_window_level(ui::level(settings.always_on_top))
            .with_icon(egui::IconData {
                rgba: tray::icon_rgba(64),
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
