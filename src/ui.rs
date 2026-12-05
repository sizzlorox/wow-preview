use crate::{
    app::{Clients, Hotkeys, layout_key, matches_title, snap, thumb_specs},
    config::{MAX_HIGHLIGHT_WIDTH, Settings, Store, THUMBNAIL_HEIGHT, THUMBNAIL_WIDTH},
    platform::{
        Action, Backend, MAX_THUMBNAIL, MIN_THUMBNAIL, Native, NativeThumbnails, ThumbEvent,
        ThumbStyle, Thumbnails, WindowId,
    },
};
use eframe::egui::{self, RichText};
use std::{
    sync::Arc,
    time::{Duration, Instant},
};

pub struct Panel {
    store: Store,
    settings: Settings,
    draft: Settings,
    backend: Result<Native, String>,
    thumbnails: Result<NativeThumbnails, String>,
    clients: Clients,
    hotkeys: Hotkeys,
    last_scan: Option<Instant>,
    discovery_error: Option<String>,
    config_notice: Option<String>,
    settings_error: Option<String>,
    action_status: Option<String>,
    observed_size: Option<[f32; 2]>,
}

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
        let backend = Native::open();
        let mut hotkeys = Hotkeys::new(backend.is_ok(), ctx);
        hotkeys.apply(&settings);
        let thumbnails = if backend.is_ok() {
            let ctx = ctx.clone();
            NativeThumbnails::open(Arc::new(move || ctx.request_repaint()))
        } else {
            Err("Desktop window management is unavailable in this session.".into())
        };
        Self {
            store,
            draft: settings.clone(),
            settings,
            backend,
            thumbnails,
            clients: Clients::default(),
            hotkeys,
            last_scan: None,
            discovery_error: None,
            config_notice,
            settings_error: None,
            action_status: None,
            observed_size: None,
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
            backend.act(id, action)
        })();
        self.action_status = result.err();
        self.last_scan = None;
    }

    /// Saves settings changed by thumbnail interaction without touching unsaved edits in the form.
    fn persist(&mut self) {
        self.draft.layout = self.settings.layout.clone();
        self.draft.thumbnail_size = self.settings.thumbnail_size;
        if let Err(error) = self.store.save(&self.settings) {
            self.config_notice = Some(error);
        }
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
                    let size = self.draft.thumbnail_size.map(u32::from);
                    let others: Vec<_> = thumb_specs(&self.clients, &self.thumbnail_settings())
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
                    self.draft.thumbnail_size = self.settings.thumbnail_size;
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
        self.draft.panel_size = self.observed_size.unwrap_or(self.settings.panel_size);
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

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Settings", |ui| {
            ui.label("Title prefix (exact, or followed by a delimiter such as “ - ”):");
            ui.add(egui::TextEdit::singleline(&mut self.draft.title_prefix).char_limit(128));
            ui.separator();
            ui.label(RichText::new("Thumbnails").strong());
            let [w, h] = &mut self.draft.thumbnail_size;
            ui.add(egui::Slider::new(w, THUMBNAIL_WIDTH).suffix(" px").text("Width"));
            ui.add(egui::Slider::new(h, THUMBNAIL_HEIGHT).suffix(" px").text("Height"));
            ui.add(egui::Slider::new(&mut self.draft.thumbnail_opacity, 20..=100).suffix(" %").text("Opacity"));
            #[cfg(target_os = "linux")]
            ui.small("Transparency on X11 needs a compositing manager (KWin, Mutter, picom, …).");
            ui.small("Changes preview live. Drag a thumbnail with left+right mouse buttons to resize.");
            ui.add(egui::Slider::new(&mut self.draft.preview_fps, 1..=60).suffix(" fps").text("Max refresh (Linux/macOS)"));
            ui.checkbox(&mut self.draft.show_labels, "Show client name on thumbnails");
            ui.horizontal(|ui| {
                ui.checkbox(&mut self.draft.highlight_active, "Highlight the active client");
                ui.add_enabled_ui(self.draft.highlight_active, |ui| {
                    ui.color_edit_button_srgb(&mut self.draft.highlight_color);
                    ui.add(egui::Slider::new(&mut self.draft.highlight_width, 0..=MAX_HIGHLIGHT_WIDTH).suffix(" px"));
                });
            });
            ui.checkbox(&mut self.draft.hide_active, "Hide the active client's thumbnail");
            ui.checkbox(&mut self.draft.hide_when_inactive, "Hide thumbnails when no client is active");
            ui.checkbox(&mut self.draft.lock_positions, "Lock thumbnail positions");
            if ui.button("Reset thumbnail layout").clicked() {
                self.settings.layout.clear();
                self.persist();
            }
            ui.separator();
            ui.checkbox(&mut self.draft.always_on_top, "Keep this panel on top");
            ui.collapsing("Global hotkeys (optional)", |ui| {
                ui.label("Example: Ctrl+Alt+1. Blank disables a slot. Hotkeys may be reserved by your OS.");
                for (i, key) in self.draft.hotkeys.iter_mut().enumerate() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(format!("Slot {}", i + 1));
                        ui.add(egui::TextEdit::singleline(key).char_limit(80).desired_width(140.));
                        if let Some(error) = &self.hotkeys.errors[i] {
                            ui.colored_label(ui.visuals().error_fg_color, error);
                        }
                    });
                }
            });
            if ui.button("Apply and save").clicked() {
                self.save(&ui.ctx().clone());
            }
            if let Some(error) = &self.settings_error {
                ui.colored_label(ui.visuals().error_fg_color, error);
            }
        });
    }

    fn client_ui(&self, ui: &mut egui::Ui, id: WindowId) -> (Option<Action>, bool) {
        let client = &self.clients.entries[&id];
        let window = &client.window;
        let mut action = None;
        let mut hidden = false;
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let slot = client.slot.map_or("–".into(), |n| format!("{}", n + 1));
                ui.label(RichText::new(slot).strong().monospace());
                let status = if window.minimized {
                    "Minimized"
                } else if window.active {
                    "Active"
                } else {
                    "Inactive"
                };
                ui.add(egui::Label::new(&window.title).truncate())
                    .on_hover_text(&window.title);
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    hidden = ui.small_button("Hide").clicked();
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
                    ui.weak(status);
                });
            });
        });
        (action, hidden)
    }
}

impl eframe::App for Panel {
    fn update(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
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
        let (minimized, viewport_size) = ctx.input(|i| {
            let viewport = i.viewport();
            (
                viewport.minimized.unwrap_or(false),
                viewport.inner_rect.map(|r| r.size()),
            )
        });
        if !minimized
            && let Some(size) = viewport_size
            && size.is_finite()
        {
            self.observed_size = Some([
                size.x.clamp(360., 3840.).round(),
                size.y.clamp(240., 2160.).round(),
            ]);
        }
        let mut displayed: Vec<_> = self
            .clients
            .entries
            .iter()
            .map(|(&id, c)| (c.slot, id))
            .collect();
        displayed.sort_unstable_by_key(|(slot, id)| (slot.unwrap_or(usize::MAX), *id));
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.heading("WoW Preview & Switcher");
                ui.label("Live floating thumbnails. Left-click to focus, Ctrl+click to minimize, right-drag to move, left+right drag to resize.");
                if let Some(notice) = &self.config_notice { ui.label(notice); }
                if let Err(error) = &self.thumbnails {
                    ui.colored_label(ui.visuals().warn_fg_color, error);
                }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(if self.settings.pause_previews { "Show thumbnails" } else { "Hide thumbnails" }).clicked() {
                        self.settings.pause_previews = !self.settings.pause_previews;
                        self.draft.pause_previews = self.settings.pause_previews;
                        self.persist();
                    }
                    if self.clients.suppressed > 0 && ui.button("Show hidden candidates").clicked() {
                        self.clients.unhide();
                        self.last_scan = None;
                    }
                    #[cfg(target_os = "macos")]
                    if ui.button("Request Screen Recording access").clicked() && let Ok(backend) = &self.backend {
                        backend.request_capture_permission();
                        self.last_scan = None;
                    }
                });
                if self.hotkeys.errors.iter().any(Option::is_some) {
                    ui.colored_label(ui.visuals().warn_fg_color, "Some hotkeys are unavailable. See Settings → Global hotkeys.");
                }
                if let Some(status) = &self.action_status { ui.label(status); }
                ui.separator();
                if let Some(error) = &self.discovery_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                } else if displayed.is_empty() {
                    ui.label("No matching windows. Start a windowed WoW client or check the title filter in Settings.");
                } else {
                    for &(_, id) in &displayed {
                        if !self.clients.entries.contains_key(&id) { continue; }
                        let (action, hidden) = self.client_ui(ui, id);
                        if hidden {
                            self.clients.hide(id);
                        } else if let Some(action) = action {
                            self.perform(id, action);
                        }
                    }
                }
                ui.separator();
                self.settings_ui(ui);
                ui.collapsing("Platform help and local diagnostics", |ui| {
                    ui.label(Native::GUIDANCE);
                    ui.monospace(format!(
                        "OS: {}\nDiscovery: {}\nVisible candidates: {}\nLive thumbnails: {}",
                        std::env::consts::OS,
                        if self.discovery_error.is_some() { "unavailable" } else { "available" },
                        self.clients.entries.len(),
                        if self.thumbnails.is_ok() { "available" } else { "unavailable" },
                    ));
                    ui.small("Shown only here; diagnostics are not collected or uploaded.");
                });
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
                    highlight_rgb: [0; 3],
                    highlight_width: 0,
                    locked: true,
                    max_fps: 1,
                },
            );
        }
        if let Some(size) = self.observed_size
            && size != self.settings.panel_size
            && let Err(error) = self.store.save_panel_size(size)
        {
            eprintln!("Could not save panel size: {error}");
        }
    }
}
