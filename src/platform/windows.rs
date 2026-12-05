use super::{Action, Backend, Window, WindowId};

use raw_window_handle::RawWindowHandle;
use std::{
    mem::size_of,
    ptr::{null, null_mut},
};
use windows_sys::{
    Win32::{
        Foundation::{HWND, LPARAM},
        Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        System::Com::{
            CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
        },
        UI::WindowsAndMessaging::{
            EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowTextW,
            GetWindowThreadProcessId, IsIconic, IsWindowVisible, SW_RESTORE, SW_SHOWMINNOACTIVE,
            SetForegroundWindow, ShowWindowAsync,
        },
    },
    core::{GUID, HRESULT},
};

#[path = "windows_thumbs.rs"]
mod thumbs;
pub use thumbs::NativeThumbnails;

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

/// The shell's `ITaskbarList`, which windows-sys does not wrap; the same interface backs winit's `skip_taskbar`.
#[repr(C)]
struct TaskbarList {
    vtbl: *const TaskbarListVtbl,
}

#[repr(C)]
struct TaskbarListVtbl {
    _query_interface: usize,
    _add_ref: usize,
    release: unsafe extern "system" fn(*mut TaskbarList) -> u32,
    hr_init: unsafe extern "system" fn(*mut TaskbarList) -> HRESULT,
    add_tab: unsafe extern "system" fn(*mut TaskbarList, HWND) -> HRESULT,
    delete_tab: unsafe extern "system" fn(*mut TaskbarList, HWND) -> HRESULT,
}

const CLSID_TASKBAR_LIST: GUID = GUID::from_u128(0x56fdf344_fd6d_11d0_958a_006097c9a090);
const IID_ITASKBAR_LIST: GUID = GUID::from_u128(0x56fdf342_fd6d_11d0_958a_006097c9a090);

fn set_taskbar_button(handle: HWND, visible: bool) -> Result<(), String> {
    unsafe {
        // winit already initialises COM on the UI thread; this only guarantees it. The
        // reference is deliberately kept for the life of the thread.
        let _ = CoInitializeEx(null(), COINIT_APARTMENTTHREADED as u32);
        let mut list: *mut TaskbarList = null_mut();
        if CoCreateInstance(
            &CLSID_TASKBAR_LIST,
            null_mut(),
            CLSCTX_INPROC_SERVER,
            &IID_ITASKBAR_LIST,
            (&raw mut list).cast(),
        ) < 0
            || list.is_null()
        {
            return Err("The Windows taskbar is unavailable.".into());
        }
        let vtbl = &*(*list).vtbl;
        let result = match (vtbl.hr_init)(list) {
            error if error < 0 => error,
            _ if visible => (vtbl.add_tab)(list, handle),
            _ => (vtbl.delete_tab)(list, handle),
        };
        (vtbl.release)(list);
        if result < 0 {
            Err("Windows refused to change the panel's taskbar button.".into())
        } else {
            Ok(())
        }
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
    const TRAY_KEEPS_PANEL_MINIMIZED: bool = true;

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
                    if ShowWindowAsync(handle, SW_SHOWMINNOACTIVE) == 0 {
                        return Err("Windows refused the minimize request.".into());
                    }
                }
            }
        }
        Ok(())
    }

    fn set_panel_in_tray(&self, panel: RawWindowHandle, in_tray: bool) -> Result<(), String> {
        let RawWindowHandle::Win32(handle) = panel else {
            return Err("The panel has no Win32 window.".into());
        };
        set_taskbar_button(handle.hwnd.get() as HWND, !in_tray)
    }
}
