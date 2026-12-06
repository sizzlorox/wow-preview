use crate::theme::{self, Tone};
use crate::{
    app::{Clients, Hotkeys, layout_key, matches_title, snap, thumb_specs},
    config::{MAX_HIGHLIGHT_WIDTH, Settings, Store, THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH},
    platform::{
        Action, Backend, MAX_THUMBNAIL, MIN_THUMBNAIL, Native, NativeThumbnails, ThumbEvent,
        ThumbStyle, Thumbnails, WindowId,
    },
    tray::{self, MenuState, Tray},
};
use eframe::egui::{self, Color32, RichText, ViewportCommand};
use raw_window_handle::HasWindowHandle;
use std::{
    sync::Arc,
    time::{Duration, Instant},
};
use sync::SyncPanel;

mod sync;

pub struct Panel {
    store: Store,
    settings: Settings,
    draft: Settings,
    backend: Result<Native, String>,
    thumbnails: Result<NativeThumbnails, String>,
    clients: Clients,
    hotkeys: Hotkeys,
    tray: Result<Tray, String>,
    /// The panel is hidden and only reachable from the tray icon.
    in_tray: bool,
    was_minimized: bool,
    start_in_tray: bool,
    last_scan: Option<Instant>,
    discovery_error: Option<String>,
    config_notice: Option<String>,
    settings_error: Option<String>,
    action_status: Option<String>,
    settings_open: bool,
    diagnostics_open: bool,
    tab: Tab,
    sync: SyncPanel,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Thumbnails,
    Behavior,
    Hotkeys,
    Sync,
}

/// The panel has a fixed size; its content scrolls vertically and wraps to this width.
pub const PANEL_SIZE: [f32; 2] = [460., 640.];
const SCAN_INTERVAL: Duration = Duration::from_millis(500);
/// egui wakes up to one predicted frame early, so work this close to its deadline is treated as due.
const WAKE_SLACK: Duration = Duration::from_millis(25);

pub fn level(always_on_top: bool) -> egui::WindowLevel {
    if always_on_top {
        egui::WindowLevel::AlwaysOnTop
    } else {
        egui::WindowLevel::Normal
    }
}

impl Panel {
    pub fn new(
        ctx: &egui::Context,
        store: Store,
        settings: Settings,
        config_notice: Option<String>,
    ) -> Self {
        theme::apply(ctx);
        let backend = Native::open();
        let mut hotkeys = Hotkeys::new(backend.is_ok(), ctx);
        hotkeys.apply(&settings);
        let thumbnails = if backend.is_ok() {
            let ctx = ctx.clone();
            NativeThumbnails::open(Arc::new(move || ctx.request_repaint()))
        } else {
            Err("Desktop window management is unavailable in this session.".into())
        };
        let tray = if backend.is_ok() {
            Tray::open(
                ctx,
                MenuState {
                    panel_hidden: false,
                    thumbnails_paused: settings.pause_previews,
                },
            )
        } else {
            Err("Desktop window management is unavailable in this session.".into())
        };
        let settings_folder = settings.wow_folder.clone();
        Self {
            store,
            start_in_tray: settings.start_in_tray,
            draft: settings.clone(),
            settings,
            backend,
            thumbnails,
            clients: Clients::default(),
            hotkeys,
            tray,
            in_tray: false,
            was_minimized: false,
            last_scan: None,
            discovery_error: None,
            config_notice,
            settings_error: None,
            action_status: None,
            settings_open: false,
            diagnostics_open: false,
            tab: Tab::Thumbnails,
            sync: SyncPanel::new(&settings_folder),
        }
    }

    fn scan(&mut self, now: Instant) {
        self.last_scan = Some(now);
        match self
            .backend
            .as_ref()
            .map_err(Clone::clone)
            .and_then(Backend::windows)
        {
            Ok(windows) => {
                self.clients.reconcile(windows, &self.settings.title_prefix);
                self.discovery_error = None;
            }
            Err(error) => {
                self.clients
                    .reconcile(Vec::new(), &self.settings.title_prefix);
                self.discovery_error = Some(error);
            }
        }
    }

    fn perform(&mut self, id: WindowId, action: Action) {
        let result = (|| {
            let backend = self.backend.as_ref().map_err(Clone::clone)?;
            // Revalidate against fresh OS metadata before issuing any window request.
            if !backend.windows()?.iter().any(|w| {
                w.id == id
                    && matches_title(&w.title, &self.settings.title_prefix)
                    && (!matches!(action, Action::Minimize) || !w.active)
            }) {
                return Err("The candidate changed or is no longer available.".into());
            }
            backend.act(id, action)?;
            if matches!(action, Action::Focus)
                && self.settings.minimize_inactive
                && Native::CAN_MINIMIZE
            {
                self.minimize_others(backend, id)?;
            }
            Ok(())
        })();
        self.action_status = result.err();
        self.last_scan = None;
    }

    /// Minimizes every listed client except `keep`, revalidating each against fresh OS metadata.
    fn minimize_others(&self, backend: &Native, keep: WindowId) -> Result<(), String> {
        let mut failed = 0;
        for window in backend.windows()? {
            if window.id != keep
                && !window.minimized
                && self.clients.entries.contains_key(&window.id)
                && matches_title(&window.title, &self.settings.title_prefix)
                && backend.act(window.id, Action::Minimize).is_err()
            {
                failed += 1;
            }
        }
        match failed {
            0 => Ok(()),
            1 => Err("Could not minimize 1 inactive client.".into()),
            n => Err(format!("Could not minimize {n} inactive clients.")),
        }
    }

    /// Saves settings changed by thumbnail interaction without touching unsaved edits in the form.
    fn persist(&mut self) {
        self.draft.layout = self.settings.layout.clone();
        self.draft.thumbnail_size = self.settings.thumbnail_size;
        if let Err(error) = self.store.save(&self.settings) {
            self.config_notice = Some(error);
        }
    }

    /// Remembers the Sync tab's game folder immediately, like thumbnail positions.
    fn save_wow_folder(&mut self, folder: String) {
        if folder == self.settings.wow_folder || folder.chars().count() > 1024 {
            return;
        }
        self.settings.wow_folder = folder.clone();
        self.draft.wow_folder = folder;
        self.persist();
    }

    fn thumbnail_events(&mut self) {
        let Ok(thumbnails) = &mut self.thumbnails else {
            return;
        };
        let events = thumbnails.events();
        for event in events {
            match event {
                ThumbEvent::Activate(id) => self.perform(id, Action::Focus),
                ThumbEvent::Minimize(id) if Native::CAN_MINIMIZE => {
                    self.perform(id, Action::Minimize)
                }
                ThumbEvent::Minimize(_) => {}
                ThumbEvent::Moved(id, position) => {
                    let Some(key) = layout_key(&self.clients, id) else {
                        continue;
                    };
                    let view = self.thumbnail_settings();
                    let size = view.thumbnail_size.map(u32::from);
                    let others: Vec<_> = thumb_specs(&self.clients, &view)
                        .into_iter()
                        .filter(|spec| spec.id != id)
                        .map(|spec| spec.rect)
                        .collect();
                    let position = snap(position, size, &others).map(|v| {
                        v.clamp(
                            -crate::config::POSITION_LIMIT,
                            crate::config::POSITION_LIMIT,
                        )
                    });
                    if self.settings.layout.len() < crate::config::MAX_LAYOUT_ENTRIES
                        || self.settings.layout.contains_key(&key)
                    {
                        self.settings.layout.insert(key, position);
                        self.persist();
                    }
                }
                ThumbEvent::Resized(_, size) => {
                    let width = size[0].clamp(MIN_THUMBNAIL[0], MAX_THUMBNAIL[0]) as u16;
                    let height = size[1].clamp(MIN_THUMBNAIL[1], MAX_THUMBNAIL[1]) as u16;
                    self.settings.thumbnail_size = [
                        width.clamp(*THUMBNAIL_WIDTH.start(), *THUMBNAIL_WIDTH.end()),
                        height.clamp(*THUMBNAIL_HEIGHT.start(), *THUMBNAIL_HEIGHT.end()),
                    ];
                    self.persist();
                }
            }
        }
    }

    /// Saved settings with the draft's thumbnail appearance, so edits preview live before saving.
    fn thumbnail_settings(&self) -> Settings {
        let d = &self.draft;
        Settings {
            thumbnail_size: d.thumbnail_size,
            thumbnail_opacity: d.thumbnail_opacity,
            preview_fps: d.preview_fps,
            show_labels: d.show_labels,
            highlight_active: d.highlight_active,
            highlight_color: d.highlight_color,
            highlight_width: d.highlight_width,
            hide_active: d.hide_active,
            hide_when_inactive: d.hide_when_inactive,
            lock_positions: d.lock_positions,
            ..self.settings.clone()
        }
    }

    fn sync_thumbnails(&mut self) {
        if self.thumbnails.is_err() {
            return;
        }
        let view = self.thumbnail_settings();
        let specs = if self.discovery_error.is_some() {
            Vec::new()
        } else {
            thumb_specs(&self.clients, &view)
        };
        let style = ThumbStyle {
            opacity: view.thumbnail_opacity,
            show_label: view.show_labels,
            highlight_active: view.highlight_active,
            highlight_rgb: view.highlight_color,
            highlight_width: view.highlight_width,
            locked: view.lock_positions,
            max_fps: view.preview_fps,
        };
        if let Ok(thumbnails) = &mut self.thumbnails {
            thumbnails.sync(&specs, style);
        }
    }

    fn save(&mut self, ctx: &egui::Context) {
        self.draft.title_prefix = self.draft.title_prefix.trim().to_owned();
        self.draft.layout = self.settings.layout.clone();
        if let Err(error) = self.store.save(&self.draft) {
            self.settings_error = Some(error);
            return;
        }
        if self.settings.hotkeys != self.draft.hotkeys
            || self.hotkeys.errors.iter().any(Option::is_some)
        {
            self.hotkeys.apply(&self.draft);
        }
        ctx.send_viewport_cmd(egui::ViewportCommand::WindowLevel(level(
            self.draft.always_on_top,
        )));
        self.settings = self.draft.clone();
        self.settings_error = None;
        self.scan(Instant::now());
    }

    fn toggle_thumbnails(&mut self) {
        self.settings.pause_previews = !self.settings.pause_previews;
        self.draft.pause_previews = self.settings.pause_previews;
        self.persist();
    }

    /// Whether the panel can be hidden in the tray right now.
    fn tray_ready(&self, frame: &eframe::Frame) -> bool {
        self.backend.is_ok()
            && self.tray.as_ref().is_ok_and(Tray::available)
            && frame
                .window_handle()
                .is_ok_and(|handle| Native::can_hide_panel(handle.as_raw()))
    }

    fn set_in_tray(&mut self, ctx: &egui::Context, frame: &eframe::Frame, in_tray: bool) {
        if !in_tray && !self.in_tray {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
            return;
        }
        if in_tray == self.in_tray {
            return;
        }
        if in_tray && !self.tray_ready(frame) {
            self.action_status =
                Some("The system tray is unavailable, so the panel stays open.".into());
            return;
        }
        let result = self
            .backend
            .as_ref()
            .map_err(Clone::clone)
            .and_then(|backend| {
                let handle = frame.window_handle().map_err(|e| e.to_string())?;
                backend.set_panel_in_tray(handle.as_raw(), in_tray)
            });
        // Bringing the panel back must not fail, even if its taskbar button cannot be restored.
        if in_tray && result.is_err() {
            self.action_status = result.err();
            return;
        }
        self.action_status = result.err();
        self.in_tray = in_tray;
        if !in_tray {
            ctx.send_viewport_cmd(ViewportCommand::Visible(true));
            ctx.send_viewport_cmd(ViewportCommand::Minimized(false));
            ctx.send_viewport_cmd(ViewportCommand::Focus);
        } else if Native::TRAY_KEEPS_PANEL_MINIMIZED {
            ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
        } else {
            ctx.send_viewport_cmd(ViewportCommand::Visible(false));
        }
    }

    fn tray_events(&mut self, ctx: &egui::Context, frame: &eframe::Frame, minimized: bool) {
        let commands = self.tray.as_ref().map(Tray::commands).unwrap_or_default();
        for command in commands {
            match command {
                tray::Command::ShowPanel => self.set_in_tray(ctx, frame, false),
                tray::Command::TogglePanel => self.set_in_tray(ctx, frame, !self.in_tray),
                tray::Command::ToggleThumbnails => self.toggle_thumbnails(),
                tray::Command::Quit => ctx.send_viewport_cmd(ViewportCommand::Close),
            }
        }
        // Commands from the first frame run after eframe shows the window, so this is not undone.
        if std::mem::take(&mut self.start_in_tray) {
            if self.tray_ready(frame) {
                self.set_in_tray(ctx, frame, true);
            } else {
                ctx.send_viewport_cmd(ViewportCommand::Minimized(true));
            }
        } else if minimized
            && !self.was_minimized
            && !self.in_tray
            && self.settings.minimize_to_tray
            && self.tray_ready(frame)
        {
            self.set_in_tray(ctx, frame, true);
        } else if self.in_tray
            && (!self.tray.as_ref().is_ok_and(Tray::available)
                || (Native::TRAY_KEEPS_PANEL_MINIMIZED && self.was_minimized && !minimized))
        {
            // Never leave the panel hidden without a tray icon, and follow a restore from
            // elsewhere such as Alt+Tab.
            self.set_in_tray(ctx, frame, false);
        }
        self.was_minimized = minimized;
        let state = MenuState {
            panel_hidden: self.in_tray,
            thumbnails_paused: self.settings.pause_previews,
        };
        if let Ok(tray) = &mut self.tray {
            tray.set_state(state);
        }
    }

    fn open_settings(&mut self, tab: Tab) {
        self.settings_open = true;
        self.tab = tab;
    }

    fn header_ui(&mut self, ui: &mut egui::Ui) {
        let count = match self.clients.entries.len() {
            1 => "1 client".to_owned(),
            n => format!("{n} clients"),
        };
        let (dot, state) = if self.discovery_error.is_some() {
            (theme::ERROR, "discovery unavailable")
        } else if self.thumbnails.is_err() {
            (theme::WARN, "thumbnails unavailable")
        } else if self.settings.pause_previews {
            (theme::MUTED, "thumbnails hidden")
        } else {
            (theme::ACCENT, "thumbnails live")
        };
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if self.settings.pause_previews {
                "Show thumbnails"
            } else {
                "Hide thumbnails"
            };
            if ui
                .add(theme::primary_button(label))
                .on_hover_text("Show or hide all floating thumbnails")
                .clicked()
            {
                self.toggle_thumbnails();
            }
            ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                ui.spacing_mut().item_spacing.y = 2.;
                let title = RichText::new("WoW Preview")
                    .heading()
                    .strong()
                    .color(Color32::WHITE);
                ui.add(egui::Label::new(title).truncate());
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 5.;
                    theme::dot(ui, dot);
                    let status = RichText::new(format!("{count} · {state}"))
                        .small()
                        .color(theme::MUTED);
                    ui.add(egui::Label::new(status).truncate());
                });
            });
        });
    }

    fn banners_ui(&mut self, ui: &mut egui::Ui) {
        if let Some(notice) = &self.config_notice {
            theme::banner(ui, Tone::Info, notice, |_| {});
        }
        if let Err(error) = &self.thumbnails {
            theme::banner(ui, Tone::Warn, error, |_| {});
        }
        if self.hotkeys.errors.iter().any(Option::is_some) {
            let mut review = false;
            theme::banner(ui, Tone::Warn, "Some hotkeys are unavailable.", |ui| {
                review = ui.link("Review hotkeys").clicked();
            });
            if review {
                self.open_settings(Tab::Hotkeys);
            }
        }
        if let Some(status) = &self.action_status {
            theme::banner(ui, Tone::Error, status, |_| {});
        }
    }

    fn clients_ui(&mut self, ui: &mut egui::Ui, displayed: &[(Option<usize>, WindowId)]) {
        ui.horizontal(|ui| {
            theme::caption(ui, "Clients");
            theme::pill(
                ui,
                displayed.len().to_string(),
                theme::CARD_BORDER,
                theme::TEXT,
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                if self.clients.suppressed > 0
                    && ui
                        .small_button(format!("Show hidden ({})", self.clients.suppressed))
                        .clicked()
                {
                    self.clients.unhide();
                    self.last_scan = None;
                }
                #[cfg(target_os = "macos")]
                if ui.small_button("Request Screen Recording access").clicked()
                    && let Ok(backend) = &self.backend
                {
                    backend.request_capture_permission();
                    self.last_scan = None;
                }
            });
        });
        if let Some(error) = &self.discovery_error {
            theme::banner(ui, Tone::Error, error, |_| {});
        } else if displayed.is_empty() {
            let mut change = false;
            theme::card(false).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.vertical_centered(|ui| {
                    ui.add_space(4.);
                    ui.label(
                        RichText::new("No WoW clients found")
                            .strong()
                            .color(Color32::WHITE),
                    );
                    ui.label(
                        RichText::new(format!(
                            "Start World of Warcraft in windowed mode. Windows are matched by the title prefix “{}”.",
                            self.settings.title_prefix
                        ))
                        .small()
                        .color(theme::MUTED),
                    );
                    change = ui.link("Change title prefix").clicked();
                    ui.add_space(4.);
                });
            });
            if change {
                self.open_settings(Tab::Behavior);
            }
        } else {
            for &(_, id) in displayed {
                if !self.clients.entries.contains_key(&id) {
                    continue;
                }
                let (action, hidden) = self.client_ui(ui, id);
                if hidden {
                    self.clients.hide(id);
                } else if let Some(action) = action {
                    self.perform(id, action);
                }
            }
        }
        ui.label(
            RichText::new(
                "Left-click focus · Ctrl+click minimize · Right-drag move · Left+Right drag resize",
            )
            .small()
            .color(theme::MUTED),
        );
    }

    fn client_ui(&self, ui: &mut egui::Ui, id: WindowId) -> (Option<Action>, bool) {
        let client = &self.clients.entries[&id];
        let window = &client.window;
        let mut action = None;
        let mut hidden = false;
        let (status, color) = if window.minimized {
            ("Minimized", theme::WARN)
        } else if window.active {
            ("Active", theme::ACCENT)
        } else {
            ("Inactive", theme::MUTED)
        };
        let mut actions = |ui: &mut egui::Ui| {
            hidden = ui
                .small_button("Hide")
                .on_hover_text("Remove from this list until “Show hidden” is used")
                .clicked();
            if Native::CAN_MINIMIZE
                && !window.minimized
                && !window.active
                && ui.small_button("Minimize").clicked()
            {
                action = Some(Action::Minimize);
            }
            if ui
                .small_button(if window.minimized { "Restore" } else { "Focus" })
                .clicked()
            {
                action = Some(Action::Focus);
            }
        };
        theme::card(window.active).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let narrow = ui.available_width() < 400.;
            ui.horizontal(|ui| {
                let slot = client.slot.map_or("–".into(), |n| format!("{}", n + 1));
                let (fill, text) = if window.active {
                    (theme::ACCENT, theme::ON_ACCENT)
                } else {
                    (theme::CARD_BORDER, theme::TEXT)
                };
                theme::pill(ui, slot, fill, text);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if !narrow {
                        actions(ui);
                    }
                    theme::pill(ui, status, color.gamma_multiply(0.15), color);
                    ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                        let name = display_name(&window.title, &self.settings.title_prefix);
                        let name = RichText::new(name).color(if window.active {
                            Color32::WHITE
                        } else {
                            theme::TEXT
                        });
                        ui.add(egui::Label::new(name).truncate())
                            .on_hover_text(&window.title);
                    });
                });
            });
            if narrow {
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), actions);
            }
        });
        (action, hidden)
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        let dirty = self.draft != self.settings;
        let note = dirty.then_some(("unsaved", theme::WARN));
        theme::disclosure(ui, &mut self.settings_open, "Settings", note);
        if !self.settings_open {
            return;
        }
        let hotkey_errors = self.hotkeys.errors.iter().any(Option::is_some);
        theme::card(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal_wrapped(|ui| {
                for (tab, name) in [
                    (Tab::Thumbnails, "Thumbnails"),
                    (Tab::Behavior, "Behavior"),
                    (
                        Tab::Hotkeys,
                        if hotkey_errors {
                            "Hotkeys ⚠"
                        } else {
                            "Hotkeys"
                        },
                    ),
                ] {
                    ui.selectable_value(&mut self.tab, tab, name);
                }
                ui.selectable_value(&mut self.tab, Tab::Sync, "Sync")
                    .on_hover_text("Copy game and addon settings between accounts");
            });
            ui.separator();
            match self.tab {
                Tab::Thumbnails => self.thumbnail_settings_ui(ui),
                Tab::Behavior => self.behavior_settings_ui(ui),
                Tab::Hotkeys => self.hotkey_settings_ui(ui),
                Tab::Sync => {
                    let running = self.clients.entries.len() + self.clients.suppressed;
                    if let Some(folder) = self.sync.ui(ui, running) {
                        self.save_wow_folder(folder);
                    }
                }
            }
        });
        if !dirty && self.settings_error.is_none() {
            self.apply_bar_ui(ui);
        }
    }

    fn thumbnail_settings_ui(&mut self, ui: &mut egui::Ui) {
        let hint = |ui: &mut egui::Ui, text: &str| {
            ui.label(RichText::new(text).small().color(theme::MUTED));
        };
        ui.spacing_mut().slider_width = (ui.available_width() - 170.).clamp(70., 260.);
        egui::Grid::new("thumbnail_settings")
            .num_columns(2)
            .spacing([12., 6.])
            .show(ui, |ui| {
                let [w, h] = &mut self.draft.thumbnail_size;
                ui.add(egui::Label::new("Width").extend());
                ui.add(egui::Slider::new(w, THUMBNAIL_WIDTH).suffix(" px"));
                ui.end_row();
                ui.add(egui::Label::new("Height").extend());
                ui.add(egui::Slider::new(h, THUMBNAIL_HEIGHT).suffix(" px"));
                ui.end_row();
                ui.label("");
                hint(ui, "or drag with left+right mouse on a thumbnail");
                ui.end_row();
                ui.add(egui::Label::new("Opacity").extend());
                ui.add(egui::Slider::new(&mut self.draft.thumbnail_opacity, 20..=100).suffix(" %"));
                ui.end_row();
                ui.label("");
                hint(
                    ui,
                    "Changes preview live; Linux X11 needs a compositor for opacity",
                );
                ui.end_row();
                ui.add(egui::Label::new("Max refresh").extend())
                    .on_hover_text("Applies to Linux and macOS thumbnails");
                ui.add(egui::Slider::new(&mut self.draft.preview_fps, 1..=60).suffix(" fps"));
                ui.end_row();
            });
        ui.add_space(4.);
        ui.checkbox(
            &mut self.draft.show_labels,
            "Show client name on thumbnails",
        );
        ui.checkbox(
            &mut self.draft.highlight_active,
            "Highlight the active client",
        );
        ui.add_enabled_ui(self.draft.highlight_active, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.add_space(ui.spacing().icon_width + ui.spacing().icon_spacing);
                ui.label("Border");
                ui.color_edit_button_srgb(&mut self.draft.highlight_color)
                    .on_hover_text("Highlight color");
                ui.add(
                    egui::Slider::new(&mut self.draft.highlight_width, 0..=MAX_HIGHLIGHT_WIDTH)
                        .suffix(" px")
                        .custom_formatter(|v, _| {
                            if v == 0. {
                                "off".into()
                            } else {
                                format!("{v}")
                            }
                        }),
                )
                .on_hover_text("Border width; 0 disables the border");
            });
        });
        ui.add_space(4.);
        ui.horizontal_wrapped(|ui| {
            if ui.button("Reset thumbnail layout").clicked() {
                self.settings.layout.clear();
                self.persist();
            }
            hint(ui, "Forgets saved positions; applies immediately.");
        });
    }

    fn behavior_settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.label("Client title prefix");
        ui.add(
            egui::TextEdit::singleline(&mut self.draft.title_prefix)
                .char_limit(128)
                .desired_width(f32::INFINITY),
        );
        ui.label(
            RichText::new("Matches exactly, or followed by a delimiter such as “ - ”.")
                .small()
                .color(theme::MUTED),
        );
        ui.add_space(4.);
        ui.checkbox(
            &mut self.draft.hide_active,
            "Hide the active client's thumbnail",
        );
        ui.checkbox(
            &mut self.draft.hide_when_inactive,
            "Hide thumbnails when no client is active",
        );
        ui.checkbox(&mut self.draft.lock_positions, "Lock thumbnail positions");
        ui.checkbox(&mut self.draft.always_on_top, "Keep this panel on top");
        ui.add_enabled_ui(Native::CAN_MINIMIZE, |ui| {
            ui.checkbox(
                &mut self.draft.minimize_inactive,
                "Minimize inactive clients when switching",
            );
        });
        let note = if Native::CAN_MINIMIZE {
            "Applies to thumbnail clicks, hotkeys, and Focus. Minimized clients show no live thumbnail."
        } else {
            "Minimizing clients is not supported on this platform."
        };
        ui.label(RichText::new(note).small().color(theme::MUTED));
        ui.add_space(4.);
        let tray_error = match &self.tray {
            Err(_) if cfg!(target_os = "linux") => Some(
                "No system tray host was found. KDE, XFCE, and most panels include one; on GNOME, install the AppIndicator extension. Details are under Platform help.",
            ),
            Err(_) => Some("The tray icon could not be created. Details are under Platform help."),
            Ok(tray) if !tray.available() => Some("The system tray has gone away."),
            Ok(_) => None,
        };
        ui.add_enabled_ui(tray_error.is_none(), |ui| {
            ui.checkbox(
                &mut self.draft.minimize_to_tray,
                "Minimize this panel to the system tray",
            );
            ui.checkbox(
                &mut self.draft.start_in_tray,
                "Start with this panel in the system tray",
            );
        });
        let note =
            tray_error.unwrap_or("Click the tray icon or use its menu to show the panel again.");
        ui.label(RichText::new(note).small().color(theme::MUTED));
    }

    fn hotkey_settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(
            RichText::new(
                "Focus a client by slot, e.g. Ctrl+Alt+1. Leave blank to disable. Your OS may reserve some combinations.",
            )
            .small()
            .color(theme::MUTED),
        );
        ui.add_space(4.);
        for (i, key) in self.draft.hotkeys.iter_mut().enumerate() {
            let error = &self.hotkeys.errors[i];
            let fill = if error.is_some() {
                theme::ERROR.gamma_multiply(0.2)
            } else {
                theme::CARD_BORDER
            };
            ui.horizontal(|ui| {
                theme::pill(ui, format!("{}", i + 1), fill, theme::TEXT);
                ui.add(
                    egui::TextEdit::singleline(key)
                        .char_limit(80)
                        .hint_text("Not set")
                        .desired_width(ui.available_width().min(220.)),
                );
            });
            if let Some(error) = error {
                ui.add(egui::Label::new(RichText::new(error).small().color(theme::ERROR)).wrap());
            }
        }
    }

    fn apply_bar_ui(&mut self, ui: &mut egui::Ui) {
        let dirty = self.draft != self.settings;
        if let Some(error) = &self.settings_error {
            theme::banner(ui, Tone::Error, error, |_| {});
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            if ui.add(theme::primary_button("Apply and save")).clicked() {
                self.save(&ui.ctx().clone());
            }
            if dirty && ui.button("Revert").clicked() {
                self.draft = self.settings.clone();
            }
            if dirty {
                let text = RichText::new("Unsaved changes").small().color(theme::WARN);
                ui.add(egui::Label::new(text).truncate());
                theme::dot(ui, theme::WARN);
            } else {
                let text = RichText::new("All changes saved")
                    .small()
                    .color(theme::MUTED);
                ui.add(egui::Label::new(text).truncate());
            }
        });
    }

    fn diagnostics_ui(&mut self, ui: &mut egui::Ui) {
        theme::disclosure(
            ui,
            &mut self.diagnostics_open,
            "Platform help and local diagnostics",
            None,
        );
        if !self.diagnostics_open {
            return;
        }
        theme::card(false).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.label(Native::GUIDANCE);
            ui.add_space(2.);
            egui::Frame::new()
                .fill(theme::HEADER)
                .corner_radius(6)
                .inner_margin(egui::Margin::symmetric(8, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.monospace(format!(
                        "OS: {}\nDiscovery: {}\nVisible candidates: {}\nLive thumbnails: {}\nSystem tray: {}",
                        std::env::consts::OS,
                        if self.discovery_error.is_some() {
                            "unavailable"
                        } else {
                            "available"
                        },
                        self.clients.entries.len(),
                        if self.thumbnails.is_ok() {
                            "available"
                        } else {
                            "unavailable"
                        },
                        match &self.tray {
                            Ok(tray) if tray.available() => "available".to_owned(),
                            Ok(_) => "gone away".to_owned(),
                            Err(error) => format!("unavailable ({error})"),
                        },
                    ));
                });
            ui.label(
                RichText::new("Shown only here; diagnostics are not collected or uploaded.")
                    .small()
                    .color(theme::MUTED),
            );
        });
    }
}

/// The part of a title after the matched prefix (e.g. the character name), or the full title.
fn display_name<'a>(title: &'a str, prefix: &str) -> &'a str {
    let (title, prefix) = (title.trim(), prefix.trim());
    title
        .get(..prefix.len())
        .filter(|head| !prefix.is_empty() && head.eq_ignore_ascii_case(prefix))
        .and_then(|_| title.get(prefix.len()..))
        .map(|rest| rest.trim_start_matches(|c: char| c.is_whitespace() || ":-–—".contains(c)))
        .filter(|rest| !rest.is_empty())
        .unwrap_or(title)
}

impl eframe::App for Panel {
    fn update(&mut self, ctx: &egui::Context, frame: &mut eframe::Frame) {
        let now = Instant::now();
        if self
            .last_scan
            .is_none_or(|scan| now.duration_since(scan) + WAKE_SLACK >= SCAN_INTERVAL)
        {
            self.scan(now);
        }
        for slot in self.hotkeys.pressed() {
            if self.discovery_error.is_none()
                && let Some((&id, _)) = self
                    .clients
                    .entries
                    .iter()
                    .find(|(_, c)| c.slot == Some(slot))
            {
                self.perform(id, Action::Focus);
            }
        }
        self.thumbnail_events();
        let minimized = ctx.input(|i| i.viewport().minimized.unwrap_or(false));
        self.tray_events(ctx, frame, minimized);
        let mut displayed: Vec<_> = self
            .clients
            .entries
            .iter()
            .map(|(&id, c)| (c.slot, id))
            .collect();
        displayed.sort_unstable_by_key(|(slot, id)| (slot.unwrap_or(usize::MAX), *id));
        let dirty = self.draft != self.settings;
        egui::TopBottomPanel::top("header")
            .frame(
                egui::Frame::new()
                    .fill(theme::HEADER)
                    .inner_margin(egui::Margin::symmetric(14, 10)),
            )
            .show(ctx, |ui| self.header_ui(ui));
        // Pending changes keep "Apply and save" pinned; otherwise it sits at the end of Settings.
        if dirty || self.settings_error.is_some() {
            egui::TopBottomPanel::bottom("apply")
                .frame(
                    egui::Frame::new()
                        .fill(theme::HEADER)
                        .inner_margin(egui::Margin::symmetric(14, 8)),
                )
                .show(ctx, |ui| self.apply_bar_ui(ui));
        }
        egui::CentralPanel::default()
            .frame(
                egui::Frame::central_panel(&ctx.style())
                    .inner_margin(egui::Margin::symmetric(12, 10)),
            )
            .show(ctx, |ui| {
                // The panel cannot be resized, so all text wraps to its width instead of widening it.
                ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
                egui::ScrollArea::vertical()
                    .auto_shrink([false; 2])
                    .show(ui, |ui| {
                        self.banners_ui(ui);
                        self.clients_ui(ui, &displayed);
                        ui.add_space(6.);
                        self.settings_ui(ui);
                        self.diagnostics_ui(ui);
                    });
            });
        self.sync_thumbnails();
        // Hotkeys and thumbnail input wake the UI; otherwise only wake for the next scan.
        let scan_due = self.last_scan.map_or(Duration::ZERO, |scan| {
            SCAN_INTERVAL.saturating_sub(scan.elapsed())
        });
        ctx.request_repaint_after(scan_due);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Ok(thumbnails) = &mut self.thumbnails {
            thumbnails.sync(
                &[],
                ThumbStyle {
                    opacity: 100,
                    show_label: false,
                    highlight_active: false,
                    highlight_rgb: self.settings.highlight_color,
                    highlight_width: 0,
                    locked: true,
                    max_fps: 1,
                },
            );
        }
    }
}
