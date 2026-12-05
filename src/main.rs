mod app;
mod config;
mod platform;
mod ui;

use eframe::egui;

fn main() -> eframe::Result {
    let (store, settings, notice) = config::Store::open();
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_inner_size(settings.panel_size)
            .with_min_inner_size([360., 240.])
            .with_max_inner_size([3840., 2160.])
            .with_window_level(ui::level(settings.always_on_top)),
        ..Default::default()
    };
    eframe::run_native(
        "WoW Preview & Switcher",
        options,
        Box::new(move |_| Ok(Box::new(ui::Panel::new(store, settings, notice)))),
    )
}
