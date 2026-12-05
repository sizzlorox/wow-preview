//! System tray icon and menu, like EVE-O Preview's notification area icon.

use eframe::egui;
use std::sync::{
    Arc,
    mpsc::{self, Receiver},
};

pub const TITLE: &str = "WoW Preview";

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Command {
    /// Bring the panel back, e.g. after a click on the tray icon.
    /// macOS menu bar items open their menu on click instead.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    ShowPanel,
    TogglePanel,
    ToggleThumbnails,
    Quit,
}

/// State reflected in the tray menu's labels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct MenuState {
    pub panel_hidden: bool,
    pub thumbnails_paused: bool,
}

impl MenuState {
    fn labels(self) -> [&'static str; 2] {
        [
            if self.panel_hidden {
                "Show panel"
            } else {
                "Hide panel to tray"
            },
            if self.thumbnails_paused {
                "Show thumbnails"
            } else {
                "Hide thumbnails"
            },
        ]
    }
}

type Notify = Arc<dyn Fn(Command) + Send + Sync>;

pub struct Tray {
    native: native::Icon,
    commands: Receiver<Command>,
    state: MenuState,
}

impl Tray {
    /// Tray input wakes the UI so it does not need to poll for it.
    pub fn open(ctx: &egui::Context, state: MenuState) -> Result<Self, String> {
        let (sender, commands) = mpsc::channel();
        let ctx = ctx.clone();
        let notify: Notify = Arc::new(move |command| {
            if sender.send(command).is_ok() {
                ctx.request_repaint();
            }
        });
        Ok(Self {
            native: native::Icon::open(notify, state)?,
            commands,
            state,
        })
    }

    /// False when the desktop's tray host has gone away since the icon was created.
    pub fn available(&self) -> bool {
        self.native.available()
    }

    pub fn commands(&self) -> Vec<Command> {
        self.commands.try_iter().take(32).collect()
    }

    pub fn set_state(&mut self, state: MenuState) {
        if state != self.state {
            self.state = state;
            self.native.set_state(state);
        }
    }
}

#[cfg(any(target_os = "windows", target_os = "macos"))]
mod native {
    use super::{Command, MenuState, Notify, TITLE};
    use crate::icon;
    use tray_icon::{
        TrayIcon, TrayIconBuilder,
        menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem},
    };

    pub struct Icon {
        _tray: TrayIcon,
        panel: MenuItem,
        thumbnails: MenuItem,
    }

    impl Icon {
        pub fn open(notify: Notify, state: MenuState) -> Result<Self, String> {
            let [panel, thumbnails] = state.labels();
            let panel = MenuItem::with_id("panel", panel, true, None);
            let thumbnails = MenuItem::with_id("thumbnails", thumbnails, true, None);
            let menu = Menu::new();
            menu.append_items(&[
                &panel,
                &thumbnails,
                &PredefinedMenuItem::separator(),
                &MenuItem::with_id("quit", "Quit", true, None),
            ])
            .map_err(|e| e.to_string())?;
            let size = 64;
            let icon = tray_icon::Icon::from_rgba(icon::rgba(size), size, size)
                .map_err(|e| e.to_string())?;
            let on_menu = notify.clone();
            MenuEvent::set_event_handler(Some(move |event: MenuEvent| match event.id.0.as_str() {
                "panel" => on_menu(Command::TogglePanel),
                "thumbnails" => on_menu(Command::ToggleThumbnails),
                "quit" => on_menu(Command::Quit),
                _ => {}
            }));
            // A left click restores the panel on Windows; macOS menu bar items open their menu instead.
            #[cfg(target_os = "windows")]
            tray_icon::TrayIconEvent::set_event_handler(Some(
                move |event: tray_icon::TrayIconEvent| {
                    if let tray_icon::TrayIconEvent::Click {
                        button: tray_icon::MouseButton::Left,
                        button_state: tray_icon::MouseButtonState::Up,
                        ..
                    } = event
                    {
                        notify(Command::ShowPanel);
                    }
                },
            ));
            let tray = TrayIconBuilder::new()
                .with_id("wow-preview")
                .with_tooltip(TITLE)
                .with_icon(icon)
                .with_menu(Box::new(menu))
                .with_menu_on_left_click(cfg!(target_os = "macos"))
                .build()
                .map_err(|e| format!("The system tray icon could not be created: {e}"))?;
            Ok(Self {
                _tray: tray,
                panel,
                thumbnails,
            })
        }

        pub fn available(&self) -> bool {
            true
        }

        pub fn set_state(&mut self, state: MenuState) {
            let [panel, thumbnails] = state.labels();
            self.panel.set_text(panel);
            self.thumbnails.set_text(thumbnails);
        }
    }
}

/// Linux uses the freedesktop StatusNotifierItem protocol over D-Bus, without GTK.
#[cfg(target_os = "linux")]
mod native {
    use super::{Command, MenuState, Notify, TITLE};
    use crate::icon;
    use ksni::blocking::{Handle, TrayMethods};
    use std::sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    };

    struct Item {
        state: MenuState,
        notify: Notify,
        online: Arc<AtomicBool>,
    }

    impl ksni::Tray for Item {
        fn id(&self) -> String {
            "wow-preview".into()
        }

        fn title(&self) -> String {
            TITLE.into()
        }

        fn icon_pixmap(&self) -> Vec<ksni::Icon> {
            [32, 64]
                .into_iter()
                .map(|size| {
                    let mut data = icon::rgba(size);
                    // RGBA to ARGB in network byte order.
                    for pixel in data.as_chunks_mut::<4>().0 {
                        pixel.rotate_right(1);
                    }
                    ksni::Icon {
                        width: size as i32,
                        height: size as i32,
                        data,
                    }
                })
                .collect()
        }

        fn tool_tip(&self) -> ksni::ToolTip {
            ksni::ToolTip {
                title: TITLE.into(),
                ..Default::default()
            }
        }

        fn activate(&mut self, _x: i32, _y: i32) {
            (self.notify)(Command::ShowPanel);
        }

        fn menu(&self) -> Vec<ksni::MenuItem<Self>> {
            use ksni::menu::StandardItem;
            let [panel, thumbnails] = self.state.labels();
            let item = |label: &str, command: Command| {
                StandardItem {
                    label: label.into(),
                    activate: Box::new(move |this: &mut Self| (this.notify)(command)),
                    ..Default::default()
                }
                .into()
            };
            vec![
                item(panel, Command::TogglePanel),
                item(thumbnails, Command::ToggleThumbnails),
                ksni::MenuItem::Separator,
                item("Quit", Command::Quit),
            ]
        }

        fn watcher_online(&self) {
            self.online.store(true, Ordering::Relaxed);
        }

        fn watcher_offline(&self, _reason: ksni::OfflineReason) -> bool {
            self.online.store(false, Ordering::Relaxed);
            // Never leave the panel hidden without a way back.
            (self.notify)(Command::ShowPanel);
            true
        }
    }

    pub struct Icon {
        handle: Handle<Item>,
        online: Arc<AtomicBool>,
    }

    impl Icon {
        pub fn open(notify: Notify, state: MenuState) -> Result<Self, String> {
            let online = Arc::new(AtomicBool::new(true));
            let handle = Item {
                state,
                notify,
                online: online.clone(),
            }
            .spawn()
            .map_err(|e| format!("No system tray is available: {e}"))?;
            Ok(Self { handle, online })
        }

        pub fn available(&self) -> bool {
            self.online.load(Ordering::Relaxed) && !self.handle.is_closed()
        }

        pub fn set_state(&mut self, state: MenuState) {
            self.handle.update(|item| item.state = state);
        }
    }

    impl Drop for Icon {
        fn drop(&mut self) {
            drop(self.handle.shutdown());
        }
    }
}
