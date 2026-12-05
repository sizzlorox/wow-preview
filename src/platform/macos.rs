use super::{Action, Backend, Preview, Window, WindowId};
use std::ffi::{CStr, CString, c_char, c_void};

type Callback = unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, bool);

unsafe extern "C" {
    fn wp_windows(context: *mut c_void, callback: Callback) -> bool;
    fn wp_focus(window: u32, pid: u32) -> i32;
    fn wp_capture_permission(request: bool) -> bool;
    fn wp_preview(
        window: u32,
        pid: u32,
        title: *const c_char,
        rgba: *mut u8,
        width: *mut usize,
        height: *mut usize,
    ) -> bool;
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

    fn preview(&self, id: WindowId, title: &str) -> Result<Preview, String> {
        if !unsafe { wp_capture_permission(false) } {
            return Err("Grant Screen Recording in System Settings → Privacy & Security.".into());
        }
        const EDGE: usize = super::MAX_THUMBNAIL_EDGE;
        let title = CString::new(title).map_err(|_| "Window title is invalid.")?;
        let mut rgba = vec![0; EDGE * EDGE * 4];
        let (mut width, mut height) = (0, 0);
        let ok = unsafe {
            wp_preview(
                id.native as u32,
                id.owner,
                title.as_ptr(),
                rgba.as_mut_ptr(),
                &mut width,
                &mut height,
            )
        };
        if !ok || !(1..=EDGE).contains(&width) || !(1..=EDGE).contains(&height) {
            return Err("ScreenCaptureKit could not capture this window. Check permission and make sure the window is on the current Space.".into());
        }
        rgba.truncate(width * height * 4);
        Ok(Preview {
            size: [width, height],
            rgba,
        })
    }

    fn request_capture_permission(&self) {
        unsafe { wp_capture_permission(true) };
    }
}
