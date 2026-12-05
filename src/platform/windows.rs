use super::{Action, Backend, Window, WindowId};
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM},
    Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
    UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_MINIMIZE, SW_RESTORE,
        SetForegroundWindow, ShowWindowAsync,
    },
};

pub struct Native;

fn inspect(handle: HWND, foreground: HWND) -> Option<Window> {
    // EnumWindows delivers HWNDs, which may cease to exist between individual API calls.
    unsafe {
        let mut owner = 0;
        if IsWindowVisible(handle) == 0
            || !GetWindow(handle, GW_OWNER).is_null()
            || GetWindowThreadProcessId(handle, &mut owner) == 0
            || owner == std::process::id()
        {
            return None;
        }
        let mut cloaked = 0_u32;
        if DwmGetWindowAttribute(
            handle,
            DWMWA_CLOAKED as u32,
            (&raw mut cloaked).cast(),
            size_of::<u32>() as u32,
        ) == 0
            && cloaked != 0
        {
            return None;
        }
        let mut title = [0; 513];
        let len = GetWindowTextW(handle, title.as_mut_ptr(), title.len() as i32);
        (len > 0).then(|| Window {
            id: WindowId {
                native: handle as usize,
                owner,
            },
            title: String::from_utf16_lossy(&title[..len as usize]),
            active: handle == foreground,
            minimized: IsIconic(handle) != 0,
        })
    }
}

unsafe extern "system" fn collect(handle: HWND, context: LPARAM) -> i32 {
    // The stack context stays alive for the synchronous EnumWindows callback.
    let (windows, foreground) = unsafe { &mut *(context as *mut (Vec<Window>, HWND)) };
    if let Some(window) = inspect(handle, *foreground) {
        windows.push(window);
    }
    1
}

impl Backend for Native {
    const GUIDANCE: &'static str = "Windows may refuse foreground requests or capture of elevated, minimized, protected, or hardware-rendered windows. Use windowed mode and run both applications at the same privilege level.";
    const CAN_MINIMIZE: bool = true;

    fn open() -> Result<Self, String> {
        Ok(Self)
    }

    fn windows(&self) -> Result<Vec<Window>, String> {
        let mut context = (Vec::new(), unsafe { GetForegroundWindow() });
        if unsafe { EnumWindows(Some(collect), (&raw mut context) as LPARAM) } == 0 {
            return Err("Windows could not enumerate desktop windows.".into());
        }
        Ok(context.0)
    }

    fn act(&self, id: WindowId, action: Action) -> Result<(), String> {
        let handle = id.native as HWND;
        let window = inspect(handle, null_mut())
            .filter(|window| window.id == id)
            .ok_or("That window is no longer available.")?;
        unsafe {
            match action {
                Action::Focus => {
                    if window.minimized && ShowWindowAsync(handle, SW_RESTORE) == 0 {
                        return Err("Windows refused the restore request.".into());
                    }
                    if SetForegroundWindow(handle) == 0 {
                        return Err("Windows refused to focus the client. Select it from the taskbar or check privilege levels.".into());
                    }
                }
                Action::Minimize => {
                    if ShowWindowAsync(handle, SW_MINIMIZE) == 0 {
                        return Err("Windows refused the minimize request.".into());
                    }
                }
            }
        }
        Ok(())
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
