#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
mod x11_thumbs;
#[cfg(target_os = "linux")]
pub use {x11::Native, x11_thumbs::NativeThumbnails};
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::{Native, NativeThumbnails};
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::{Native, NativeThumbnails};

use raw_window_handle::RawWindowHandle;

#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct WindowId {
    native: usize,
    owner: u32,
}

#[cfg(test)]
impl WindowId {
    pub fn test_id(native: usize) -> Self {
        Self { native, owner: 0 }
    }
}

#[derive(Clone, Debug)]
pub struct Window {
    pub id: WindowId,
    pub title: String,
    pub active: bool,
    pub minimized: bool,
}

#[derive(Clone, Copy)]
pub enum Action {
    Focus,
    Minimize,
}

pub trait Backend: Sized {
    const GUIDANCE: &'static str;
    const CAN_MINIMIZE: bool;
    /// eframe stops running a hidden window on Windows, so a panel in the tray stays minimized instead.
    const TRAY_KEEPS_PANEL_MINIMIZED: bool = false;

    fn open() -> Result<Self, String>;
    fn windows(&self) -> Result<Vec<Window>, String>;
    fn act(&self, id: WindowId, action: Action) -> Result<(), String>;

    /// Whether the panel can be hidden in the tray while the app keeps running.
    fn can_hide_panel(_panel: RawWindowHandle) -> bool {
        true
    }
    /// Removes the panel from the taskbar or Dock, or returns it there.
    /// The window itself is hidden and shown with viewport commands.
    fn set_panel_in_tray(&self, panel: RawWindowHandle, in_tray: bool) -> Result<(), String>;

    #[cfg(target_os = "macos")]
    fn request_capture_permission(&self);
}

/// A screen rectangle in physical pixels.
#[derive(Clone, Copy, Debug, Default, Eq, PartialEq)]
pub struct Rect {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// One floating live thumbnail that should exist for a client window.
#[derive(Clone, Debug, PartialEq)]
pub struct ThumbSpec {
    pub id: WindowId,
    pub label: String,
    pub rect: Rect,
    pub active: bool,
    pub minimized: bool,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ThumbStyle {
    /// 20–100 percent.
    pub opacity: u8,
    pub show_label: bool,
    pub highlight_active: bool,
    pub highlight_rgb: [u8; 3],
    /// Border width in pixels; 0 disables the border.
    pub highlight_width: u8,
    /// When locked, right-drag moving and resizing are ignored.
    pub locked: bool,
    /// Redraw cap for backends that copy frames themselves.
    pub max_fps: u8,
}

pub const MIN_THUMBNAIL: [u32; 2] = [96, 54];
pub const MAX_THUMBNAIL: [u32; 2] = [960, 540];

/// User interaction with a thumbnail, following EVE-O Preview's mouse bindings.
#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum ThumbEvent {
    /// Left click.
    Activate(WindowId),
    /// Ctrl + left click.
    Minimize(WindowId),
    /// Right-drag finished at this top-left position.
    Moved(WindowId, [i32; 2]),
    /// Left+right drag finished with this size.
    Resized(WindowId, [u32; 2]),
}

pub type Wake = std::sync::Arc<dyn Fn() + Send + Sync>;

/// Borderless, always-on-top, live thumbnail windows that are not shown in the taskbar.
pub trait Thumbnails: Sized {
    /// `wake` must be called after queueing events so the UI thread polls `events`.
    fn open(wake: Wake) -> Result<Self, String>;
    /// Creates, moves, restyles, and closes thumbnail windows to match `specs`.
    /// Called on the UI thread every frame; must be cheap when nothing changed.
    fn sync(&mut self, specs: &[ThumbSpec], style: ThumbStyle);
    fn events(&mut self) -> Vec<ThumbEvent>;
}
