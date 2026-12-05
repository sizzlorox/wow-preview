use crate::{
    app::{CaptureRequest, CaptureWorker, Clients, Hotkeys, matches_title},
    config::{Settings, Store},
    platform::{Action, Backend, Native, WindowId},
};
use eframe::egui::{self, RichText, Vec2};
use std::{
    collections::{BTreeMap, HashSet},
    sync::mpsc::TryRecvError,
    time::{Duration, Instant},
};

struct Tile {
    generation: u64,
    attempted: Instant,
    image: Option<(egui::TextureHandle, Instant)>,
    error: Option<String>,
}

pub struct Panel {
    store: Store,
    settings: Settings,
    draft: Settings,
    backend: Result<Native, String>,
    clients: Clients,
    hotkeys: Hotkeys,
    worker: Result<CaptureWorker, String>,
    pending: Option<Instant>,
    epoch: u64,
    paused: bool,
    tiles: BTreeMap<WindowId, Tile>,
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
        let worker = if backend.is_ok() {
            CaptureWorker::start(ctx).map_err(|e| format!("Cannot start preview worker: {e}"))
        } else {
            Err("Desktop window management is unavailable in this session.".into())
        };
        Self {
            store,
            draft: settings.clone(),
            settings,
            backend,
            clients: Clients::default(),
            hotkeys,
            worker,
            pending: None,
            epoch: 0,
            paused: true,
            tiles: BTreeMap::new(),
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
                self.discovery_error = Some(error);
            }
        }
        self.tiles.retain(|id, tile| {
            self.discovery_error.is_none()
                && self
                    .clients
                    .entries
                    .get(id)
                    .is_some_and(|c| c.generation == tile.generation && !c.window.minimized)
        });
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
        self.action_status = Some(match result {
            Ok(()) => match action {
                Action::Focus => "Focus requested. Check the active indicator to confirm.".into(),
                Action::Minimize => "Minimize requested.".into(),
            },
            Err(error) => error,
        });
        self.last_scan = None;
    }

    /// Returns how long until the next capture is due, if one is scheduled.
    fn previews(
        &mut self,
        ctx: &egui::Context,
        now: Instant,
        paused: bool,
        eligible: &HashSet<WindowId>,
    ) -> Option<Duration> {
        if paused && !self.paused {
            self.epoch += 1;
            self.tiles.clear();
        }
        self.paused = paused;
        if self.pending.is_some()
            && let Ok(worker) = &self.worker
        {
            match worker.results.try_recv() {
                Ok((request, result)) => {
                    self.pending = None;
                    if !paused
                        && request.epoch == self.epoch
                        && eligible.contains(&request.id)
                        && self.clients.entries[&request.id].window.title == request.title
                        && let Some(tile) = self.tiles.get_mut(&request.id)
                        && request.generation == tile.generation
                    {
                        match result {
                            Ok(image) => {
                                let pixels = egui::ColorImage::from_rgba_unmultiplied(
                                    image.size,
                                    &image.rgba,
                                );
                                if let Some((texture, captured)) = &mut tile.image {
                                    texture.set(pixels, egui::TextureOptions::LINEAR);
                                    *captured = now;
                                } else {
                                    let texture = ctx.load_texture(
                                        "window-preview",
                                        pixels,
                                        egui::TextureOptions::LINEAR,
                                    );
                                    tile.image = Some((texture, now));
                                }
                                tile.error = None;
                            }
                            Err(error) => {
                                tile.image = None;
                                tile.error = Some(error);
                            }
                        }
                    }
                }
                Err(TryRecvError::Disconnected) => {
                    self.pending = None;
                    self.worker = Err("The preview worker stopped; restart to try again.".into());
                }
                Err(TryRecvError::Empty) => {}
            }
        }
        self.tiles.retain(|id, _| eligible.contains(id));
        if paused || self.pending.is_some() {
            return None;
        }
        let Ok(worker) = &self.worker else {
            return None;
        };
        let interval = Duration::from_millis(self.settings.preview_interval_ms);
        let candidate = self
            .clients
            .entries
            .iter()
            .filter(|(id, _)| eligible.contains(id))
            .map(|(&id, client)| {
                (
                    self.tiles.get(&id).map(|t| t.attempted),
                    id,
                    client.generation,
                )
            })
            .min();
        let (last, id, generation) = candidate?;
        if let Some(last) = last
            && now.duration_since(last) + WAKE_SLACK < interval
        {
            return Some(interval - now.duration_since(last));
        }
        {
            let request = CaptureRequest {
                id,
                generation,
                epoch: self.epoch,
                title: self.clients.entries[&id].window.title.clone(),
            };
            if worker.requests.try_send(request).is_ok() {
                self.tiles
                    .entry(id)
                    .or_insert(Tile {
                        generation,
                        attempted: now,
                        image: None,
                        error: None,
                    })
                    .attempted = now;
                self.pending = Some(now);
            } else {
                self.worker = Err("The preview worker stopped; restart to try again.".into());
            }
        }
        None
    }

    fn save(&mut self, ctx: &egui::Context) {
        self.draft.title_prefix = self.draft.title_prefix.trim().to_owned();
        self.draft.panel_size = self.observed_size.unwrap_or(self.settings.panel_size);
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
        self.tiles.clear();
        self.epoch += 1;
        self.scan(Instant::now());
    }

    fn settings_ui(&mut self, ui: &mut egui::Ui) {
        ui.collapsing("Settings", |ui| {
            ui.label("Title prefix (exact, or followed by a delimiter such as “ - ”):");
            ui.add(egui::TextEdit::singleline(&mut self.draft.title_prefix).char_limit(128));
            ui.add(egui::Slider::new(&mut self.draft.preview_interval_ms, 250..=10_000).suffix(" ms").text("Preview interval"));
            ui.add(egui::Slider::new(&mut self.draft.thumbnail_width, 120..=480).suffix(" pt").text("Thumbnail width"));
            ui.checkbox(&mut self.draft.compact, "Wrap thumbnails in a compact grid");
            ui.checkbox(&mut self.draft.always_on_top, "Keep panel on top");
            ui.checkbox(&mut self.draft.hide_active, "Hide active client's thumbnail");
            ui.checkbox(&mut self.draft.hide_panel_when_inactive, "Hide thumbnails when no candidate is active");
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

    fn client_ui(
        &self,
        ui: &mut egui::Ui,
        id: WindowId,
        width: f32,
        now: Instant,
    ) -> (Option<Action>, bool) {
        let client = &self.clients.entries[&id];
        let window = &client.window;
        let mut action = None;
        let mut hidden = false;
        egui::Frame::group(ui.style()).show(ui, |ui| ui.vertical(|ui| {
            ui.set_width(width);
            let status = if window.minimized { "Minimized" } else if window.active { "Active" } else { "Inactive" };
            let slot = client.slot.map_or("No hotkey slot".into(), |n| format!("Slot {}", n + 1));
            ui.label(RichText::new(format!("{slot} · {status}")).strong());
            let title = ui.add(egui::Label::new(&window.title).truncate());
            title.on_hover_text(&window.title);
            let tile = self.tiles.get(&id);
            let valid_for = Duration::from_millis(self.settings.preview_interval_ms * 3).max(Duration::from_secs(5));
            let image = tile.and_then(|tile| tile.image.as_ref())
                .filter(|(_, when)| now.duration_since(*when) < valid_for);
            let mut placeholder = None;
            let button = if let Some((image, _)) = image {
                egui::Button::image(egui::Image::new(image).max_size(Vec2::new(width - 12., width * 0.60)))
            } else {
                let error = tile.and_then(|t| t.error.as_deref())
                    .or_else(|| self.worker.as_ref().err().map(String::as_str));
                let reason = if window.minimized { "Restore to preview" }
                    else if self.paused { "Preview paused" }
                    else if let Some(error) = error { placeholder = Some(error); "Preview unavailable" }
                    else if self.pending.is_some_and(|t| now.duration_since(t) > Duration::from_secs(4)) {
                        placeholder = Some("Capture is not responding. Switching still works; restart to retry capture.");
                        "Preview unavailable"
                    } else { "Waiting for preview…" };
                egui::Button::new(reason)
            };
            if ui.add_sized([width, width * 0.63], button).on_hover_text(placeholder.unwrap_or("Click to focus or restore this window")).clicked() {
                action = Some(Action::Focus);
            }
            if let Some(reason) = placeholder {
                ui.small(reason);
            }
            ui.horizontal_wrapped(|ui| {
                if ui.button(if window.minimized { "Restore / focus" } else { "Focus" }).clicked() {
                    action = Some(Action::Focus);
                }
                if Native::CAN_MINIMIZE && !window.minimized && !window.active && ui.button("Minimize").clicked() {
                    action = Some(Action::Minimize);
                }
                hidden = ui.button("Hide").clicked();
            });
        }));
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
        let any_active = self.clients.entries.values().any(|c| c.window.active);
        let collapsed = self.settings.hide_panel_when_inactive && !any_active;
        let mut displayed: Vec<_> = self
            .clients
            .entries
            .iter()
            .filter(|(_, c)| !self.settings.hide_active || !c.window.active)
            .map(|(&id, c)| (c.slot, id))
            .collect();
        displayed.sort_unstable_by_key(|(slot, id)| (slot.unwrap_or(usize::MAX), *id));
        egui::CentralPanel::default().show(ctx, |ui| {
            egui::ScrollArea::vertical().auto_shrink([false; 2]).show(ui, |ui| {
                ui.heading("WoW Preview & Switcher");
                ui.label("Title-matched candidates; the app does not verify game or account identity.");
                if let Some(notice) = &self.config_notice { ui.label(notice); }
                ui.horizontal_wrapped(|ui| {
                    if ui.button(if self.settings.pause_previews { "Resume previews" } else { "Pause previews" }).clicked() {
                        self.settings.pause_previews = !self.settings.pause_previews;
                        self.draft.pause_previews = self.settings.pause_previews;
                        if let Err(error) = self.store.save(&self.settings) {
                            self.config_notice = Some(error);
                        }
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
                self.settings_ui(ui);
                if let Some(status) = &self.action_status { ui.label(status); }
                ui.collapsing("Platform help and local diagnostics", |ui| {
                    ui.label(Native::GUIDANCE);
                    ui.monospace(format!(
                        "OS: {}\nDiscovery: {}\nVisible candidates: {}\nPreview worker: {}",
                        std::env::consts::OS,
                        if self.discovery_error.is_some() { "unavailable" } else { "available" },
                        self.clients.entries.len(),
                        if self.worker.is_ok() { "started" } else { "unavailable" },
                    ));
                    ui.small("Shown only here; diagnostics are not collected or uploaded.");
                });
                ui.separator();
                if let Some(error) = &self.discovery_error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                } else if collapsed {
                    ui.label("Client panel hidden until a candidate is active. Hotkeys remain available.");
                } else if displayed.is_empty() {
                    ui.label(if any_active { "The active thumbnail is hidden." } else { "No matching windows. Start a windowed WoW client or check the title filter in Settings." });
                } else {
                    let width = f32::from(self.settings.thumbnail_width).min((ui.available_width() - 24.).max(40.));
                    let compact = self.settings.compact;
                    let mut draw = |ui: &mut egui::Ui| {
                        for &(_, id) in &displayed {
                            if !self.clients.entries.contains_key(&id) { continue; }
                            let (action, hidden) = self.client_ui(ui, id, width, now);
                            if hidden {
                                self.clients.hide(id);
                                self.tiles.remove(&id);
                            } else if let Some(action) = action {
                                self.perform(id, action);
                            }
                        }
                    };
                    if compact { ui.horizontal_wrapped(draw); } else { draw(ui); }
                }
            });
        });
        let eligible = if collapsed || self.discovery_error.is_some() {
            HashSet::new()
        } else {
            self.clients
                .entries
                .iter()
                .filter(|(_, c)| {
                    !c.window.minimized && (!self.settings.hide_active || !c.window.active)
                })
                .map(|(&id, _)| id)
                .collect()
        };
        let capture_due = self.previews(
            ctx,
            Instant::now(),
            minimized || self.settings.pause_previews || eligible.is_empty(),
            &eligible,
        );
        // Hotkeys and capture results wake the UI; otherwise only wake for the next scan or capture.
        let scan_due = self.last_scan.map_or(Duration::ZERO, |scan| {
            SCAN_INTERVAL.saturating_sub(scan.elapsed())
        });
        ctx.request_repaint_after(capture_due.map_or(scan_due, |due| due.min(scan_due)));
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        if let Some(size) = self.observed_size
            && size != self.settings.panel_size
            && let Err(error) = self.store.save_panel_size(size)
        {
            eprintln!("Could not save panel size: {error}");
        }
    }
}
