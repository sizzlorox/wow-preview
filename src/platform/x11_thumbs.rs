use super::{
    MAX_THUMBNAIL, MIN_THUMBNAIL, Rect, ThumbEvent, ThumbSpec, ThumbStyle, Thumbnails, Wake,
    WindowId,
};
use std::{
    collections::HashMap,
    sync::{
        Arc, Mutex,
        mpsc::{self, Receiver, RecvTimeoutError, Sender},
    },
    thread,
    time::{Duration, Instant},
};
use x11rb::{
    connection::Connection,
    protocol::{
        Event,
        composite::{ConnectionExt as _, Redirect},
        damage::{ConnectionExt as _, ReportLevel},
        render::{self, ConnectionExt as _, CreatePictureAux, PictOp, Pictformat, Transform},
        xproto::{
            AtomEnum, ButtonPressEvent, ChangeWindowAttributesAux, ClientMessageEvent,
            ConfigureWindowAux, ConnectionExt as _, CreateGCAux, CreateWindowAux, EventMask,
            KeyButMask, MapState, PropMode, Rectangle, StackMode, SubwindowMode, Window,
            WindowClass,
        },
    },
    rust_connection::RustConnection,
    wrapper::ConnectionExt as _,
};

/// Live thumbnails drawn by the X server: each client window is redirected with Composite,
/// scaled into an override-redirect window with Render, and redrawn only when Damage reports
/// changes, capped at `max_fps`.
pub struct NativeThumbnails {
    commands: Sender<Message>,
    events: Arc<Mutex<Vec<ThumbEvent>>>,
    applied: Option<(Vec<ThumbSpec>, ThumbStyle)>,
    worker: Option<thread::JoinHandle<()>>,
}

enum Message {
    Sync(Vec<ThumbSpec>, ThumbStyle),
    X(Event),
    Quit,
}

impl Thumbnails for NativeThumbnails {
    fn open(wake: Wake) -> Result<Self, String> {
        let (conn, screen) =
            x11rb::connect(None).map_err(|e| format!("Cannot connect to X11: {e}"))?;
        let conn = Arc::new(conn);
        let server = Server::new(Arc::clone(&conn), screen)?;
        let (commands, inbox) = mpsc::channel();
        let forward = commands.clone();
        let control = server.control;
        let reader = Arc::clone(&conn);
        thread::Builder::new()
            .name("x11-thumbnail-events".into())
            .spawn(move || {
                while let Ok(event) = reader.wait_for_event() {
                    if matches!(&event, Event::ClientMessage(e) if e.window == control) {
                        break;
                    }
                    if forward.send(Message::X(event)).is_err() {
                        break;
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        let events = Arc::new(Mutex::new(Vec::new()));
        let queue = Arc::clone(&events);
        let worker = thread::Builder::new()
            .name("x11-thumbnails".into())
            .spawn(move || server.run(inbox, &queue, &wake))
            .map_err(|e| e.to_string())?;
        Ok(Self {
            commands,
            events,
            applied: None,
            worker: Some(worker),
        })
    }

    fn sync(&mut self, specs: &[ThumbSpec], style: ThumbStyle) {
        if self
            .applied
            .as_ref()
            .is_some_and(|(s, st)| s == specs && *st == style)
        {
            return;
        }
        self.applied = Some((specs.to_vec(), style));
        let _ = self.commands.send(Message::Sync(specs.to_vec(), style));
    }

    fn events(&mut self) -> Vec<ThumbEvent> {
        self.events
            .lock()
            .map(|mut events| std::mem::take(&mut *events))
            .unwrap_or_default()
    }
}

impl Drop for NativeThumbnails {
    fn drop(&mut self) {
        let _ = self.commands.send(Message::Quit);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

struct Server {
    conn: Arc<RustConnection>,
    root: Window,
    root_depth: u8,
    root_visual: u32,
    root_format: Pictformat,
    formats: HashMap<u32, Pictformat>,
    control: Window,
    gc: u32,
    font_ascent: i16,
    opacity_atom: u32,
    thumbs: HashMap<WindowId, Thumb>,
    style: ThumbStyle,
    drag: Option<Drag>,
    next_frame: Instant,
    raise: bool,
}

struct Thumb {
    spec: ThumbSpec,
    window: Window,
    picture: u32,
    source: Window,
    source_picture: Option<u32>,
    damage: u32,
    source_size: [u16; 2],
    mapped: bool,
    dirty: bool,
}

struct Drag {
    id: WindowId,
    origin: [i16; 2],
    start: Rect,
    rect: Rect,
}

impl Server {
    fn new(conn: Arc<RustConnection>, screen: usize) -> Result<Self, String> {
        let fail = |what: &str, e: &dyn std::fmt::Display| format!("{what}: {e}");
        let composite = conn
            .composite_query_version(0, 4)
            .map_err(|e| fail("Composite", &e))?
            .reply()
            .map_err(|_| "The X server lacks the Composite extension.".to_owned())?;
        if (composite.major_version, composite.minor_version) < (0, 2) {
            return Err("Composite 0.2 or newer is required for live thumbnails.".into());
        }
        conn.render_query_version(0, 11)
            .map_err(|e| fail("Render", &e))?
            .reply()
            .map_err(|_| "The X server lacks the Render extension.".to_owned())?;
        conn.damage_query_version(1, 1)
            .map_err(|e| fail("Damage", &e))?
            .reply()
            .map_err(|_| "The X server lacks the Damage extension.".to_owned())?;

        let setup = conn.setup();
        let screen = &setup.roots[screen];
        let (root, root_depth, root_visual) = (screen.root, screen.root_depth, screen.root_visual);
        let pict = conn
            .render_query_pict_formats()
            .map_err(|e| fail("Render formats", &e))?
            .reply()
            .map_err(|e| fail("Render formats", &e))?;
        let formats: HashMap<_, _> = pict
            .screens
            .iter()
            .flat_map(|s| &s.depths)
            .flat_map(|d| &d.visuals)
            .map(|v| (v.visual, v.format))
            .collect();
        let root_format = *formats
            .get(&root_visual)
            .ok_or("No Render format matches the root visual.")?;

        let control = conn.generate_id().map_err(|e| e.to_string())?;
        conn.create_window(
            0,
            control,
            root,
            -1,
            -1,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )
        .map_err(|e| e.to_string())?;

        let font = conn.generate_id().map_err(|e| e.to_string())?;
        conn.open_font(font, b"fixed")
            .map_err(|e| e.to_string())?
            .check()
            .map_err(|e| fail("Label font", &e))?;
        let font_ascent = conn
            .query_font(font)
            .map_err(|e| e.to_string())?
            .reply()
            .map(|f| f.font_ascent)
            .unwrap_or(10);
        let gc = conn.generate_id().map_err(|e| e.to_string())?;
        conn.create_gc(
            gc,
            root,
            &CreateGCAux::new()
                .font(font)
                .foreground(screen.white_pixel)
                .background(screen.black_pixel)
                .graphics_exposures(0),
        )
        .map_err(|e| e.to_string())?;
        conn.close_font(font).map_err(|e| e.to_string())?;

        conn.change_window_attributes(
            root,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::SUBSTRUCTURE_NOTIFY),
        )
        .map_err(|e| e.to_string())?;
        let opacity_atom = conn
            .intern_atom(false, b"_NET_WM_WINDOW_OPACITY")
            .map_err(|e| e.to_string())?
            .reply()
            .map_err(|e| e.to_string())?
            .atom;
        conn.flush().map_err(|e| e.to_string())?;

        Ok(Self {
            conn,
            root,
            root_depth,
            root_visual,
            root_format,
            formats,
            control,
            gc,
            font_ascent,
            opacity_atom,
            thumbs: HashMap::new(),
            style: ThumbStyle {
                opacity: 100,
                show_label: true,
                highlight_active: true,
                highlight_rgb: [173, 255, 47],
                highlight_width: 3,
                locked: false,
                max_fps: 30,
            },
            drag: None,
            next_frame: Instant::now(),
            raise: false,
        })
    }

    fn run(mut self, inbox: Receiver<Message>, queue: &Mutex<Vec<ThumbEvent>>, wake: &Wake) {
        loop {
            let message = if self.thumbs.values().any(|t| t.dirty) || self.raise {
                let wait = self.next_frame.saturating_duration_since(Instant::now());
                match inbox.recv_timeout(wait) {
                    Ok(message) => Some(message),
                    Err(RecvTimeoutError::Timeout) => None,
                    Err(RecvTimeoutError::Disconnected) => break,
                }
            } else {
                match inbox.recv() {
                    Ok(message) => Some(message),
                    Err(_) => break,
                }
            };
            match message {
                Some(Message::Quit) => break,
                Some(Message::Sync(specs, style)) => self.sync(specs, style),
                Some(Message::X(event)) => {
                    let events = self.handle(event);
                    if !events.is_empty() {
                        if let Ok(mut queue) = queue.lock() {
                            queue.extend(events);
                        }
                        wake();
                    }
                }
                None => {}
            }
            if Instant::now() >= self.next_frame {
                self.frame();
            }
            let _ = self.conn.flush();
        }
        self.shutdown();
    }

    fn frame(&mut self) {
        let mut drew = false;
        if self.raise {
            self.raise = false;
            for thumb in self.thumbs.values() {
                let _ = self.conn.configure_window(
                    thumb.window,
                    &ConfigureWindowAux::new().stack_mode(StackMode::ABOVE),
                );
            }
            drew = true;
        }
        let ids: Vec<_> = self
            .thumbs
            .iter()
            .filter(|(_, t)| t.dirty)
            .map(|(id, _)| *id)
            .collect();
        for id in ids {
            self.draw(id);
            drew = true;
        }
        if drew {
            let fps = u64::from(self.style.max_fps.max(1));
            self.next_frame = Instant::now() + Duration::from_micros(1_000_000 / fps);
        }
    }

    fn sync(&mut self, specs: Vec<ThumbSpec>, style: ThumbStyle) {
        let restyled = style != self.style;
        self.style = style;
        let wanted: Vec<_> = specs.iter().map(|s| s.id).collect();
        let stale: Vec<_> = self
            .thumbs
            .keys()
            .filter(|id| !wanted.contains(id))
            .copied()
            .collect();
        for id in stale {
            if let Some(thumb) = self.thumbs.remove(&id) {
                self.destroy(thumb);
            }
            if self.drag.as_ref().is_some_and(|d| d.id == id) {
                self.drag = None;
            }
        }
        for spec in specs {
            let dragging = self.drag.as_ref().is_some_and(|d| d.id == spec.id);
            match self.thumbs.get_mut(&spec.id) {
                Some(thumb) => {
                    if thumb.spec.active != spec.active {
                        self.raise = true;
                    }
                    if thumb.spec.rect != spec.rect && !dragging {
                        let r = spec.rect;
                        let _ = self.conn.configure_window(
                            thumb.window,
                            &ConfigureWindowAux::new()
                                .x(r.x)
                                .y(r.y)
                                .width(r.width.max(1))
                                .height(r.height.max(1)),
                        );
                        thumb.dirty = true;
                    }
                    if thumb.spec != spec || restyled {
                        thumb.dirty = true;
                    }
                    thumb.spec = spec;
                }
                None => {
                    if let Some(thumb) = self.create(spec) {
                        self.thumbs.insert(thumb.spec.id, thumb);
                        self.raise = true;
                    }
                }
            }
        }
        if restyled {
            for thumb in self.thumbs.values() {
                self.set_opacity(thumb.window);
            }
        }
    }

    fn create(&self, spec: ThumbSpec) -> Option<Thumb> {
        let conn = &self.conn;
        let source = u32::try_from(spec.id.native).ok()?;
        let attrs = conn.get_window_attributes(source).ok()?.reply().ok()?;
        let geometry = conn.get_geometry(source).ok()?.reply().ok()?;
        let window = conn.generate_id().ok()?;
        let r = spec.rect;
        conn.create_window(
            self.root_depth,
            window,
            self.root,
            r.x as i16,
            r.y as i16,
            r.width.max(1) as u16,
            r.height.max(1) as u16,
            0,
            WindowClass::INPUT_OUTPUT,
            self.root_visual,
            &CreateWindowAux::new()
                .override_redirect(1)
                .background_pixel(0)
                .event_mask(
                    EventMask::EXPOSURE
                        | EventMask::BUTTON_PRESS
                        | EventMask::BUTTON_RELEASE
                        | EventMask::BUTTON_MOTION,
                ),
        )
        .ok()?;
        let _ = conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_NAME,
            AtomEnum::STRING,
            b"WoW Preview thumbnail",
        );
        let _ = conn.change_property8(
            PropMode::REPLACE,
            window,
            AtomEnum::WM_CLASS,
            AtomEnum::STRING,
            b"wow-preview-thumbnail\0wow-preview\0",
        );
        self.set_opacity(window);
        let picture = conn.generate_id().ok()?;
        let _ =
            conn.render_create_picture(picture, window, self.root_format, &CreatePictureAux::new());

        let _ = conn.composite_redirect_window(source, Redirect::AUTOMATIC);
        let _ = conn.change_window_attributes(
            source,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        );
        let damage = conn.generate_id().ok()?;
        let _ = conn.damage_create(damage, source, ReportLevel::NON_EMPTY);
        let source_picture = self.formats.get(&attrs.visual).and_then(|&format| {
            let id = conn.generate_id().ok()?;
            conn.render_create_picture(
                id,
                source,
                format,
                &CreatePictureAux::new().subwindowmode(SubwindowMode::INCLUDE_INFERIORS),
            )
            .ok()?;
            let _ = conn.render_set_picture_filter(id, b"bilinear", &[]);
            Some(id)
        });
        let _ = conn.map_window(window);
        Some(Thumb {
            spec,
            window,
            picture,
            source,
            source_picture,
            damage,
            source_size: [geometry.width, geometry.height],
            mapped: attrs.map_state == MapState::VIEWABLE,
            dirty: true,
        })
    }

    fn set_opacity(&self, window: Window) {
        let opacity = u32::from(self.style.opacity.clamp(20, 100));
        if opacity >= 100 {
            let _ = self.conn.delete_property(window, self.opacity_atom);
        } else {
            let value = (u64::from(u32::MAX) * u64::from(opacity) / 100) as u32;
            let _ = self.conn.change_property32(
                PropMode::REPLACE,
                window,
                self.opacity_atom,
                AtomEnum::CARDINAL,
                &[value],
            );
        }
    }

    fn destroy(&self, thumb: Thumb) {
        let conn = &self.conn;
        let _ = conn.damage_destroy(thumb.damage);
        if let Some(picture) = thumb.source_picture {
            let _ = conn.render_free_picture(picture);
        }
        let _ = conn.render_free_picture(thumb.picture);
        let _ = conn.destroy_window(thumb.window);
        let _ = conn.change_window_attributes(
            thumb.source,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::NO_EVENT),
        );
        let _ = conn.composite_unredirect_window(thumb.source, Redirect::AUTOMATIC);
    }

    fn draw(&mut self, id: WindowId) {
        let style = self.style;
        let Some(thumb) = self.thumbs.get_mut(&id) else {
            return;
        };
        thumb.dirty = false;
        let conn = &self.conn;
        let (width, height) = match &self.drag {
            Some(drag) if drag.id == id => (drag.rect.width, drag.rect.height),
            _ => (thumb.spec.rect.width, thumb.spec.rect.height),
        };
        let highlighted = style.highlight_active && thumb.spec.active && style.highlight_width > 0;
        let inset = if highlighted {
            u32::from(style.highlight_width)
        } else {
            0
        };
        let inner = [
            width.saturating_sub(2 * inset).max(1),
            height.saturating_sub(2 * inset).max(1),
        ];
        let color = |[r, g, b]: [u8; 3]| render::Color {
            red: u16::from(r) * 257,
            green: u16::from(g) * 257,
            blue: u16::from(b) * 257,
            alpha: 0xffff,
        };
        let full = Rectangle {
            x: 0,
            y: 0,
            width: width as u16,
            height: height as u16,
        };
        let live = thumb.mapped && !thumb.spec.minimized;
        match thumb.source_picture.filter(|_| live) {
            Some(source) => {
                if highlighted {
                    let _ = conn.render_fill_rectangles(
                        PictOp::SRC,
                        thumb.picture,
                        color(style.highlight_rgb),
                        &[full],
                    );
                }
                let scale = |src: u16, dst: u32| {
                    ((f64::from(src.max(1)) / f64::from(dst)) * 65536.0).round() as i32
                };
                let _ = conn.render_set_picture_transform(
                    source,
                    Transform {
                        matrix11: scale(thumb.source_size[0], inner[0]),
                        matrix12: 0,
                        matrix13: 0,
                        matrix21: 0,
                        matrix22: scale(thumb.source_size[1], inner[1]),
                        matrix23: 0,
                        matrix31: 0,
                        matrix32: 0,
                        matrix33: 1 << 16,
                    },
                );
                let _ = conn.render_composite(
                    PictOp::SRC,
                    source,
                    x11rb::NONE,
                    thumb.picture,
                    0,
                    0,
                    0,
                    0,
                    inset as i16,
                    inset as i16,
                    inner[0] as u16,
                    inner[1] as u16,
                );
            }
            None => {
                let _ = conn.render_fill_rectangles(
                    PictOp::SRC,
                    thumb.picture,
                    color([16, 18, 22]),
                    &[full],
                );
                if highlighted {
                    let w = u16::from(style.highlight_width);
                    let (fw, fh) = (full.width, full.height);
                    let _ = conn.render_fill_rectangles(
                        PictOp::SRC,
                        thumb.picture,
                        color(style.highlight_rgb),
                        &[
                            Rectangle {
                                x: 0,
                                y: 0,
                                width: fw,
                                height: w,
                            },
                            Rectangle {
                                x: 0,
                                y: (fh.saturating_sub(w)) as i16,
                                width: fw,
                                height: w,
                            },
                            Rectangle {
                                x: 0,
                                y: 0,
                                width: w,
                                height: fh,
                            },
                            Rectangle {
                                x: (fw.saturating_sub(w)) as i16,
                                y: 0,
                                width: w,
                                height: fh,
                            },
                        ],
                    );
                }
            }
        }
        if style.show_label || !live {
            let mut label: Vec<u8> = if style.show_label {
                thumb.spec.label.chars().map(ascii).collect()
            } else {
                Vec::new()
            };
            if !live {
                if !label.is_empty() {
                    label.push(b' ');
                }
                label.extend_from_slice(if thumb.spec.minimized {
                    b"(minimized)"
                } else {
                    b"(hidden)"
                });
            }
            label.truncate(120);
            let x = inset as i16 + 6;
            let y = inset as i16 + 4 + self.font_ascent;
            let _ = conn.image_text8(thumb.window, self.gc, x, y, &label);
        }
        let _ = conn.damage_subtract(thumb.damage, x11rb::NONE, x11rb::NONE);
    }

    fn handle(&mut self, event: Event) -> Vec<ThumbEvent> {
        match event {
            Event::DamageNotify(e) => {
                if let Some(thumb) = self.thumbs.values_mut().find(|t| t.damage == e.damage) {
                    thumb.dirty = true;
                }
            }
            Event::Expose(e) if e.count == 0 => {
                if let Some(thumb) = self.thumbs.values_mut().find(|t| t.window == e.window) {
                    thumb.dirty = true;
                }
            }
            Event::ConfigureNotify(e) => {
                if let Some(thumb) = self.thumbs.values_mut().find(|t| t.source == e.window) {
                    if thumb.source_size != [e.width, e.height] {
                        thumb.source_size = [e.width, e.height];
                        thumb.dirty = true;
                    }
                } else if e.event == self.root
                    && !self.thumbs.values().any(|t| t.window == e.window)
                {
                    self.raise = !self.thumbs.is_empty();
                }
            }
            Event::MapNotify(e) => {
                if let Some(thumb) = self.thumbs.values_mut().find(|t| t.source == e.window) {
                    thumb.mapped = true;
                    thumb.dirty = true;
                } else if e.event == self.root
                    && !self.thumbs.values().any(|t| t.window == e.window)
                {
                    self.raise = !self.thumbs.is_empty();
                }
            }
            Event::UnmapNotify(e) => {
                if let Some(thumb) = self.thumbs.values_mut().find(|t| t.source == e.window) {
                    thumb.mapped = false;
                    thumb.dirty = true;
                }
            }
            Event::DestroyNotify(e) => {
                if let Some(thumb) = self.thumbs.values_mut().find(|t| t.source == e.window) {
                    thumb.mapped = false;
                    thumb.source_picture = None;
                    thumb.dirty = true;
                }
            }
            Event::ButtonPress(e) => return self.press(&e).into_iter().collect(),
            Event::MotionNotify(e) => {
                let left = e.state.contains(KeyButMask::BUTTON1);
                self.drag_to([e.root_x, e.root_y], left);
            }
            Event::ButtonRelease(e) if e.detail == 3 => return self.release(),
            _ => {}
        }
        Vec::new()
    }

    fn press(&mut self, e: &ButtonPressEvent) -> Option<ThumbEvent> {
        let thumb = self.thumbs.values().find(|t| t.window == e.event)?;
        let id = thumb.spec.id;
        let right_held = e.state.contains(KeyButMask::BUTTON3);
        match e.detail {
            1 if right_held => None,
            1 if e.state.contains(KeyButMask::CONTROL) => Some(ThumbEvent::Minimize(id)),
            1 => Some(ThumbEvent::Activate(id)),
            3 if !self.style.locked => {
                self.drag = Some(Drag {
                    id,
                    origin: [e.root_x, e.root_y],
                    start: thumb.spec.rect,
                    rect: thumb.spec.rect,
                });
                None
            }
            _ => None,
        }
    }

    fn drag_to(&mut self, [x, y]: [i16; 2], resize: bool) {
        let Some(drag) = &mut self.drag else {
            return;
        };
        let dx = i32::from(x) - i32::from(drag.origin[0]);
        let dy = i32::from(y) - i32::from(drag.origin[1]);
        let mut rect = drag.rect;
        if resize {
            // Resize from the size at the start of this resize gesture, keeping the top-left fixed.
            rect.width = (i64::from(drag.rect.width) + i64::from(dx))
                .clamp(i64::from(MIN_THUMBNAIL[0]), i64::from(MAX_THUMBNAIL[0]))
                as u32;
            rect.height = (i64::from(drag.rect.height) + i64::from(dy))
                .clamp(i64::from(MIN_THUMBNAIL[1]), i64::from(MAX_THUMBNAIL[1]))
                as u32;
        } else {
            rect.x += dx;
            rect.y += dy;
        }
        drag.origin = [x, y];
        if rect == drag.rect {
            return;
        }
        drag.rect = rect;
        let id = drag.id;
        if let Some(thumb) = self.thumbs.get_mut(&id) {
            let _ = self.conn.configure_window(
                thumb.window,
                &ConfigureWindowAux::new()
                    .x(rect.x)
                    .y(rect.y)
                    .width(rect.width)
                    .height(rect.height),
            );
            if resize {
                thumb.dirty = true;
            }
        }
    }

    fn release(&mut self) -> Vec<ThumbEvent> {
        let mut events = Vec::new();
        let Some(drag) = self.drag.take() else {
            return events;
        };
        let Some(thumb) = self.thumbs.get_mut(&drag.id) else {
            return events;
        };
        thumb.dirty = true;
        let (start, end) = (drag.start, drag.rect);
        if (end.x, end.y) != (start.x, start.y) {
            events.push(ThumbEvent::Moved(drag.id, [end.x, end.y]));
        }
        if (end.width, end.height) != (start.width, start.height) {
            events.push(ThumbEvent::Resized(drag.id, [end.width, end.height]));
        }
        if !events.is_empty() {
            thumb.spec.rect = end;
        }
        events
    }

    fn shutdown(mut self) {
        for (_, thumb) in std::mem::take(&mut self.thumbs) {
            self.destroy(thumb);
        }
        let _ = self.conn.send_event(
            false,
            self.control,
            EventMask::NO_EVENT,
            ClientMessageEvent::new(32, self.control, AtomEnum::NOTICE, [0u32; 5]),
        );
        let _ = self.conn.destroy_window(self.control);
        let _ = self.conn.flush();
    }
}

/// The core "fixed" font is Latin-1 at best, so labels are reduced to printable ASCII.
fn ascii(c: char) -> u8 {
    match c {
        ' ' => b' ',
        c if c.is_ascii_graphic() => c as u8,
        '·' | '•' | '–' | '—' => b'-',
        _ => b'?',
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn labels_are_reduced_to_ascii() {
        let label: Vec<u8> = "2 · Jaina—Ñ".chars().map(super::ascii).collect();
        assert_eq!(label, b"2 - Jaina-?");
    }
}
