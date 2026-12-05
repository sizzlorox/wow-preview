use super::{Action, Backend, Window, WindowId};
use raw_window_handle::RawWindowHandle;
use x11rb::{
    NONE,
    connection::Connection,
    protocol::xproto::{
        Atom, AtomEnum, ClientMessageEvent, ConnectionExt as _, EventMask, GetPropertyReply,
        MapState, UNMAP_NOTIFY_EVENT, UnmapNotifyEvent, WindowClass,
    },
    rust_connection::RustConnection,
};

pub struct Native {
    pub(super) conn: RustConnection,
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
}

impl Backend for Native {
    const GUIDANCE: &'static str = "Linux requires an X11 session and a window manager for switching; XComposite, XRender, and XDamage are required for live thumbnails. Native Wayland and XWayland sessions are not supported.";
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

    fn can_hide_panel(panel: RawWindowHandle) -> bool {
        matches!(panel, RawWindowHandle::Xlib(_) | RawWindowHandle::Xcb(_))
    }

    fn set_panel_in_tray(&self, panel: RawWindowHandle, in_tray: bool) -> Result<(), String> {
        let window = match panel {
            RawWindowHandle::Xlib(handle) => handle.window as u32,
            RawWindowHandle::Xcb(handle) => handle.window.get(),
            _ => return Err("Hiding the panel in the tray needs an X11 window.".into()),
        };
        if !in_tray {
            return Ok(());
        }
        // Unmapping alone leaves a minimized (already unmapped) window in the taskbar.
        // ICCCM 4.1.4 withdraws it with a synthetic UnmapNotify to the root window.
        let root = self.root();
        self.conn
            .send_event(
                false,
                root,
                EventMask::SUBSTRUCTURE_NOTIFY | EventMask::SUBSTRUCTURE_REDIRECT,
                UnmapNotifyEvent {
                    response_type: UNMAP_NOTIFY_EVENT,
                    sequence: 0,
                    event: root,
                    window,
                    from_configure: false,
                },
            )
            .map_err(|e| e.to_string())?
            .check()
            .map_err(|e| e.to_string())
    }
}

#[cfg(test)]
#[path = "x11_tests.rs"]
mod tests;
