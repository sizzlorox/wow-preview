use super::{Action, Backend, Window, WindowId};
use std::ffi::{CStr, c_char, c_void};

type Callback = unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, bool);

unsafe extern "C" {
    fn wp_windows(context: *mut c_void, callback: Callback) -> bool;
    fn wp_focus(window: u32, pid: u32) -> i32;
    fn wp_capture_permission(request: bool) -> bool;
}

pub struct Native;

unsafe extern "C" fn collect(
    context: *mut c_void,
    native: u32,
    owner: u32,
    title: *const c_char,
    active: bool,
) {
    // Both pointers remain valid for the duration of this synchronous callback.
    let title = unsafe { CStr::from_ptr(title) }.to_string_lossy();
    let windows = unsafe { &mut *context.cast::<Vec<Window>>() };
    windows.push(Window {
        id: WindowId {
            native: native as usize,
            owner,
        },
        title: title.chars().take(512).collect(),
        active,
        minimized: false,
    });
}

impl Backend for Native {
    const GUIDANCE: &'static str = "On macOS 14+, grant Screen Recording for titles and previews, and Accessibility for window switching, under System Settings → Privacy & Security. Restart after granting permission. Minimized windows are not listed.";
    const CAN_MINIMIZE: bool = false;

    fn open() -> Result<Self, String> {
        Ok(Self)
    }

    fn windows(&self) -> Result<Vec<Window>, String> {
        if !unsafe { wp_capture_permission(false) } {
            return Err("Screen Recording permission is needed to discover window titles.".into());
        }
        let mut windows: Vec<Window> = Vec::new();
        if unsafe { wp_windows((&raw mut windows).cast(), collect) } {
            Ok(windows)
        } else {
            Err("macOS could not enumerate windows on the current Space.".into())
        }
    }

    fn act(&self, id: WindowId, action: Action) -> Result<(), String> {
        match action {
            Action::Minimize => Err("Minimizing is not supported on macOS.".into()),
            Action::Focus => match unsafe { wp_focus(id.native as u32, id.owner) } {
                0 => Ok(()),
                1 => Err("Grant Accessibility in System Settings → Privacy & Security, then restart.".into()),
                _ => Err("macOS could not uniquely identify or raise this window. Select it from the Dock or Mission Control.".into()),
            }
        }
    }

    fn request_capture_permission(&self) {
        unsafe { wp_capture_permission(true) };
    }
}

/// Placeholder until the native live thumbnail backend lands.
pub struct NativeThumbnails;

impl super::Thumbnails for NativeThumbnails {
    fn open(_wake: super::Wake) -> Result<Self, String> {
        Err("Live thumbnails are not implemented on this platform yet.".into())
    }

    fn sync(&mut self, _specs: &[super::ThumbSpec], _style: super::ThumbStyle) {}

    fn events(&mut self) -> Vec<super::ThumbEvent> {
        Vec::new()
    }
}
