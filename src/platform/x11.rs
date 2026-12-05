use super::{Action, Backend, Preview, Window, WindowId, source_size, thumbnail};
use x11rb::{
    NONE,
    connection::Connection,
    protocol::{
        composite::{ConnectionExt as _, Redirect},
        xproto::{
            Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, GetPropertyReply,
            ImageFormat, ImageOrder, MapState, VisualClass, WindowClass,
        },
    },
    rust_connection::RustConnection,
};

pub struct Native {
    conn: RustConnection,
    screen: usize,
    atoms: Atoms,
}

struct Atoms {
    clients: Atom,
    name: Atom,
    utf8: Atom,
    pid: Atom,
    active: Atom,
    supported: Atom,
    state: Atom,
    change_state: Atom,
}

impl Native {
    fn root(&self) -> u32 {
        self.conn.setup().roots[self.screen].root
    }

    fn prop(&self, window: u32, property: Atom, ty: impl Into<Atom>) -> Option<GetPropertyReply> {
        self.conn
            .get_property(false, window, property, ty, 0, 4096)
            .ok()?
            .reply()
            .ok()
    }

    fn pid(&self, window: u32) -> u32 {
        self.prop(window, self.atoms.pid, AtomEnum::CARDINAL)
            .and_then(|r| r.value32()?.next())
            .unwrap_or_default()
    }

    fn window(&self, id: u32, active: u32) -> Option<Window> {
        let attrs = self.conn.get_window_attributes(id).ok()?.reply().ok()?;
        if attrs.override_redirect || attrs.class != WindowClass::INPUT_OUTPUT {
            return None;
        }
        let minimized = self
            .prop(id, self.atoms.state, self.atoms.state)
            .and_then(|r| r.value32()?.next())
            == Some(3); // ICCCM IconicState
        if attrs.map_state != MapState::VIEWABLE && !minimized {
            return None;
        }
        let name = self
            .prop(id, self.atoms.name, self.atoms.utf8)
            .filter(|r| r.format == 8 && !r.value.is_empty())
            .or_else(|| {
                self.prop(id, AtomEnum::WM_NAME.into(), AtomEnum::STRING)
                    .filter(|r| r.format == 8)
            })?;
        let title = String::from_utf8_lossy(&name.value);
        let title = title.trim_matches('\0').trim();
        if title.is_empty() {
            return None;
        }
        let owner = self.pid(id);
        if owner == std::process::id() {
            return None;
        }
        Some(Window {
            id: WindowId {
                native: id as usize,
                owner,
            },
            title: title.chars().take(512).collect(),
            active: id == active,
            minimized,
        })
    }

    fn capture_pixmap(
        &self,
        pixmap: u32,
        visual_id: u32,
    ) -> Result<Preview, Box<dyn std::error::Error>> {
        let geometry = self.conn.get_geometry(pixmap)?.reply()?;
        let (w, h) = (usize::from(geometry.width), usize::from(geometry.height));
        source_size(w, h)?;
        let setup = self.conn.setup();
        let fmt = setup
            .pixmap_formats
            .iter()
            .find(|f| f.depth == geometry.depth)
            .ok_or("Unknown X11 pixmap format.")?;
        let visual = setup.roots[self.screen]
            .allowed_depths
            .iter()
            .flat_map(|d| &d.visuals)
            .find(|v| v.visual_id == visual_id && v.class == VisualClass::TRUE_COLOR)
            .ok_or("Preview requires a TrueColor X11 visual.")?;
        if !matches!(fmt.bits_per_pixel, 16 | 24 | 32) || fmt.scanline_pad == 0 {
            return Err("Unsupported X11 pixel format.".into());
        }
        let bpp = usize::from(fmt.bits_per_pixel);
        let pad = usize::from(fmt.scanline_pad);
        let stride = (w * bpp).div_ceil(pad) * pad / 8;
        let data = self
            .conn
            .get_image(
                ImageFormat::Z_PIXMAP,
                pixmap,
                0,
                0,
                geometry.width,
                geometry.height,
                u32::MAX,
            )?
            .reply()?
            .data;
        if stride < w * (bpp / 8) || data.len() < stride * h {
            return Err("X11 returned a truncated preview.".into());
        }
        let channel = |pixel: u32, mask: u32| {
            if mask == 0 {
                return 0;
            }
            let shift = mask.trailing_zeros();
            let value = u64::from((pixel & mask) >> shift);
            (value * 255 / u64::from(mask >> shift)) as u8
        };
        Ok(thumbnail(w, h, |x, y| {
            let offset = y * stride + x * (bpp / 8);
            let mut raw = [0; 4];
            let bytes = &data[offset..offset + bpp / 8];
            let pixel = if setup.image_byte_order == ImageOrder::LSB_FIRST {
                raw[..bytes.len()].copy_from_slice(bytes);
                u32::from_le_bytes(raw)
            } else {
                raw[4 - bytes.len()..].copy_from_slice(bytes);
                u32::from_be_bytes(raw)
            };
            [
                channel(pixel, visual.red_mask),
                channel(pixel, visual.green_mask),
                channel(pixel, visual.blue_mask),
                255,
            ]
        })?)
    }
}

impl Backend for Native {
    const GUIDANCE: &'static str = "Linux requires an X11 session and a window manager for switching; XComposite is required for previews. Native Wayland and XWayland sessions are not supported.";
    const CAN_MINIMIZE: bool = true;

    fn open() -> Result<Self, String> {
        if std::env::var("XDG_SESSION_TYPE").is_ok_and(|s| s.eq_ignore_ascii_case("wayland"))
            || std::env::var_os("WAYLAND_DISPLAY").is_some_and(|s| !s.is_empty())
        {
            return Err(Self::GUIDANCE.into());
        }
        let (conn, screen) =
            x11rb::connect(None).map_err(|e| format!("Cannot connect to X11: {e}"))?;
        let atom = |name: &[u8]| -> Result<Atom, String> {
            conn.intern_atom(false, name)
                .map_err(|e| e.to_string())?
                .reply()
                .map(|r| r.atom)
                .map_err(|e| e.to_string())
        };
        let atoms = Atoms {
            clients: atom(b"_NET_CLIENT_LIST")?,
            name: atom(b"_NET_WM_NAME")?,
            utf8: atom(b"UTF8_STRING")?,
            pid: atom(b"_NET_WM_PID")?,
            active: atom(b"_NET_ACTIVE_WINDOW")?,
            supported: atom(b"_NET_SUPPORTED")?,
            state: atom(b"WM_STATE")?,
            change_state: atom(b"WM_CHANGE_STATE")?,
        };
        Ok(Self {
            conn,
            screen,
            atoms,
        })
    }

    fn windows(&self) -> Result<Vec<Window>, String> {
        let root = self.root();
        let active = self
            .prop(root, self.atoms.active, AtomEnum::WINDOW)
            .and_then(|r| r.value32()?.next())
            .unwrap_or(NONE);
        let clients = match self
            .prop(root, self.atoms.clients, AtomEnum::WINDOW)
            .and_then(|r| Some(r.value32()?.collect::<Vec<_>>()))
        {
            Some(clients) => clients,
            None => {
                self.conn
                    .query_tree(root)
                    .map_err(|e| e.to_string())?
                    .reply()
                    .map_err(|e| e.to_string())?
                    .children
            }
        };
        Ok(clients
            .into_iter()
            .filter_map(|id| self.window(id, active))
            .collect())
    }

    fn act(&self, id: WindowId, action: Action) -> Result<(), String> {
        let window = id.native as u32;
        if self
            .window(window, NONE)
            .is_none_or(|current| current.id != id)
        {
            return Err("That window is no longer available.".into());
        }
        let (message, data) = match action {
            Action::Focus => {
                let supported = self
                    .prop(self.root(), self.atoms.supported, AtomEnum::ATOM)
                    .is_some_and(|r| {
                        r.value32()
                            .is_some_and(|mut a| a.any(|v| v == self.atoms.active))
                    });
                if !supported {
                    return Err(
                        "The X11 window manager does not advertise window activation.".into(),
                    );
                }
                (self.atoms.active, [2, 0, 0, 0, 0])
            }
            Action::Minimize => (self.atoms.change_state, [3, 0, 0, 0, 0]),
        };
        self.conn
            .send_event(
                false,
                self.root(),
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                ClientMessageEvent::new(32, window, message, data),
            )
            .map_err(|e| e.to_string())?
            .check()
            .map_err(|e| e.to_string())
    }

    fn preview(&self, id: WindowId, title: &str) -> Result<Preview, String> {
        let capture = || -> Result<Preview, Box<dyn std::error::Error>> {
            let window = id.native as u32;
            if self
                .window(window, NONE)
                .is_none_or(|w| w.id != id || w.minimized || w.title != title)
            {
                return Err("That window changed or is no longer visible.".into());
            }
            let visual = self.conn.get_window_attributes(window)?.reply()?.visual;
            let version = self.conn.composite_query_version(0, 4)?.reply()?;
            if (version.major_version, version.minor_version) < (0, 2) {
                return Err("XComposite 0.2 or newer is required.".into());
            }
            let pixmap = self.conn.generate_id()?;
            let name_pixmap = || -> Result<(), Box<dyn std::error::Error>> {
                self.conn
                    .composite_name_window_pixmap(window, pixmap)?
                    .check()?;
                Ok(())
            };
            let redirected_here = if name_pixmap().is_ok() {
                false
            } else {
                self.conn
                    .composite_redirect_window(window, Redirect::AUTOMATIC)?
                    .check()?;
                true
            };
            let result = if redirected_here {
                name_pixmap()
            } else {
                Ok(())
            }
            .and_then(|()| {
                let result = self.capture_pixmap(pixmap, visual);
                let _ = self.conn.free_pixmap(pixmap).map(|cookie| cookie.check());
                result
            });
            if redirected_here {
                let _ = self
                    .conn
                    .composite_unredirect_window(window, Redirect::AUTOMATIC)
                    .map(|cookie| cookie.check());
            }
            result
        };
        capture().map_err(|e| format!("XComposite preview unavailable: {e}"))
    }
}

#[cfg(test)]
#[path = "x11_tests.rs"]
mod tests;
