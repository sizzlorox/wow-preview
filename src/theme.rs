//! Dark "game companion" look for the control panel, plus a few small styled widgets.

use eframe::egui::{
    self, Color32, CornerRadius, FontId, Margin, RichText, Stroke, TextStyle, Theme, Visuals,
};

/// Matches the live thumbnail highlight default (GreenYellow).
pub const ACCENT: Color32 = Color32::from_rgb(173, 255, 47);
pub const ACCENT_DIM: Color32 = Color32::from_rgb(38, 52, 24);
const SELECTION: Color32 = Color32::from_rgb(66, 94, 30);
pub const ON_ACCENT: Color32 = Color32::from_rgb(16, 22, 8);
pub const BG: Color32 = Color32::from_rgb(17, 20, 27);
pub const HEADER: Color32 = Color32::from_rgb(12, 14, 19);
pub const CARD: Color32 = Color32::from_rgb(25, 30, 39);
pub const CARD_BORDER: Color32 = Color32::from_rgb(37, 44, 56);
pub const TEXT: Color32 = Color32::from_rgb(208, 213, 222);
pub const MUTED: Color32 = Color32::from_rgb(130, 139, 154);
pub const WARN: Color32 = Color32::from_rgb(255, 190, 80);
pub const ERROR: Color32 = Color32::from_rgb(255, 110, 100);
pub const INFO: Color32 = Color32::from_rgb(120, 180, 255);

/// Installs the panel style once; eframe keeps it for every later frame.
pub fn apply(ctx: &egui::Context) {
    ctx.set_theme(Theme::Dark);
    ctx.style_mut_of(Theme::Dark, |style| {
        let v = &mut style.visuals;
        *v = Visuals::dark();
        v.panel_fill = BG;
        v.window_fill = CARD;
        v.faint_bg_color = CARD;
        v.extreme_bg_color = HEADER;
        v.code_bg_color = HEADER;
        v.hyperlink_color = ACCENT;
        v.warn_fg_color = WARN;
        v.error_fg_color = ERROR;
        v.window_corner_radius = CornerRadius::same(10);
        v.window_stroke = line(1., CARD_BORDER);
        v.selection.bg_fill = SELECTION;
        v.selection.stroke = line(1., ACCENT);
        v.slider_trailing_fill = true;
        let radius = CornerRadius::same(4);
        let w = &mut v.widgets;
        w.noninteractive.bg_stroke = line(1., CARD_BORDER);
        w.noninteractive.fg_stroke = line(1., TEXT);
        for (state, fill, stroke) in [
            (&mut w.inactive, Color32::from_rgb(36, 43, 55), CARD_BORDER),
            (
                &mut w.hovered,
                Color32::from_rgb(46, 55, 70),
                Color32::from_rgb(78, 92, 112),
            ),
            (&mut w.active, Color32::from_rgb(56, 67, 85), ACCENT),
            (&mut w.open, Color32::from_rgb(46, 55, 70), CARD_BORDER),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
            state.bg_stroke = line(1., stroke);
            state.corner_radius = radius;
        }
        w.inactive.fg_stroke = line(1., TEXT);
        w.hovered.fg_stroke = line(1.5, Color32::WHITE);
        w.active.fg_stroke = line(1.5, Color32::WHITE);

        let s = &mut style.spacing;
        s.item_spacing = egui::vec2(8., 6.);
        s.button_padding = egui::vec2(10., 4.);
        s.interact_size.y = 24.;
        s.window_margin = Margin::same(12);
        s.indent = 14.;

        use egui::FontFamily::{Monospace, Proportional};
        style.text_styles = [
            (TextStyle::Heading, FontId::new(19., Proportional)),
            (TextStyle::Body, FontId::new(14., Proportional)),
            (TextStyle::Button, FontId::new(14., Proportional)),
            (TextStyle::Small, FontId::new(11.5, Proportional)),
            (TextStyle::Monospace, FontId::new(12.5, Monospace)),
        ]
        .into();
    });
}

pub fn card(selected: bool) -> egui::Frame {
    egui::Frame::new()
        .fill(if selected { ACCENT_DIM } else { CARD })
        .stroke(line(
            1.,
            if selected {
                ACCENT.gamma_multiply(0.45)
            } else {
                CARD_BORDER
            },
        ))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 7))
}

/// Small rounded chip with a filled background.
pub fn pill(ui: &mut egui::Ui, text: impl Into<String>, fill: Color32, color: Color32) {
    egui::Frame::new()
        .fill(fill)
        .corner_radius(9)
        .inner_margin(Margin::symmetric(7, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().strong().color(color));
        });
}

pub fn primary_button(text: &str) -> egui::Button<'_> {
    egui::Button::new(RichText::new(text).strong().color(ON_ACCENT))
        .fill(ACCENT)
        .stroke(Stroke::NONE)
        .corner_radius(7)
        .min_size(egui::vec2(0., 28.))
}

/// Uppercase section caption, e.g. "CLIENTS".
pub fn caption(ui: &mut egui::Ui, text: &str) {
    ui.label(
        RichText::new(text.to_uppercase())
            .small()
            .strong()
            .color(MUTED),
    );
}

#[derive(Clone, Copy)]
pub enum Tone {
    Info,
    Warn,
    Error,
}

/// Full-width inline banner for notices, warnings, and errors; `add` appends optional controls.
pub fn banner(ui: &mut egui::Ui, tone: Tone, text: &str, add: impl FnOnce(&mut egui::Ui)) {
    let (color, icon) = match tone {
        Tone::Info => (INFO, "ℹ"),
        Tone::Warn => (WARN, "⚠"),
        Tone::Error => (ERROR, "⛔"),
    };
    egui::Frame::new()
        .fill(color.gamma_multiply(0.10))
        .stroke(line(1., color.gamma_multiply(0.35)))
        .corner_radius(8)
        .inner_margin(Margin::symmetric(10, 7))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(icon).color(color).strong());
                ui.label(RichText::new(text).color(TEXT));
                add(ui);
            });
        });
}

/// Clickable section heading that toggles `open`, with an optional trailing note.
pub fn disclosure(ui: &mut egui::Ui, open: &mut bool, title: &str, note: Option<(&str, Color32)>) {
    ui.horizontal(|ui| {
        let icon = if *open { "⏷" } else { "⏵" };
        let text = RichText::new(format!("{icon}  {title}"))
            .strong()
            .color(Color32::WHITE);
        if ui.add(egui::Button::new(text).frame(false)).clicked() {
            *open = !*open;
        }
        if let Some((note, color)) = note {
            dot(ui, color);
            ui.label(RichText::new(note).small().color(color));
        }
    });
}

fn line(width: f32, color: Color32) -> Stroke {
    Stroke::new(width, color)
}

/// Small filled status dot (painted, so it does not depend on font glyph coverage).
pub fn dot(ui: &mut egui::Ui, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8., 8.), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 3.5, color);
}
