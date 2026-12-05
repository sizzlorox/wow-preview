use super::{Action, Backend, Preview, Window, WindowId, source_size, thumbnail};
use std::{mem::size_of, ptr::null_mut};
use windows_sys::Win32::{
    Foundation::{HWND, LPARAM, RECT},
    Graphics::{
        Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute},
        Gdi::{
            BI_RGB, BITMAPINFO, BITMAPINFOHEADER, CreateCompatibleDC, CreateDIBSection,
            DIB_RGB_COLORS, DeleteDC, DeleteObject, GdiFlush, SelectObject,
        },
    },
    Storage::Xps::PrintWindow,
    UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetForegroundWindow, GetWindow, GetWindowRect, GetWindowTextW,
        GetWindowThreadProcessId, IsIconic, IsWindowVisible, PW_RENDERFULLCONTENT, SW_MINIMIZE,
        SW_RESTORE, SetForegroundWindow, ShowWindowAsync,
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

    fn preview(&self, id: WindowId, title: &str) -> Result<Preview, String> {
        let handle = id.native as HWND;
        if inspect(handle, null_mut()).is_none_or(|w| w.id != id || w.minimized || w.title != title)
        {
            return Err("That window changed, is minimized, or is no longer available.".into());
        }
        // All GDI resources below belong to the capture worker; no desktop DC is read.
        unsafe {
            let mut rect = RECT::default();
            if GetWindowRect(handle, &mut rect) == 0 {
                return Err("Cannot get the window dimensions.".into());
            }
            let w = rect.right.saturating_sub(rect.left).max(0);
            let h = rect.bottom.saturating_sub(rect.top).max(0);
            source_size(w as usize, h as usize)?;
            let dc = CreateCompatibleDC(null_mut());
            if dc.is_null() {
                return Err("Cannot allocate a Windows capture context.".into());
            }
            let info = BITMAPINFO {
                bmiHeader: BITMAPINFOHEADER {
                    biSize: size_of::<BITMAPINFOHEADER>() as u32,
                    biWidth: w,
                    biHeight: -h,
                    biPlanes: 1,
                    biBitCount: 32,
                    biCompression: BI_RGB,
                    ..Default::default()
                },
                ..Default::default()
            };
            let mut bits = null_mut();
            let bitmap = CreateDIBSection(dc, &info, DIB_RGB_COLORS, &mut bits, null_mut(), 0);
            let result = if bitmap.is_null() || bits.is_null() {
                Err("Cannot allocate the window bitmap.".into())
            } else {
                let old = SelectObject(dc, bitmap);
                if old.is_null() || old as isize == -1 {
                    Err("Cannot select the window bitmap.".into())
                } else {
                    bits.cast::<u8>()
                        .write_bytes(0, w as usize * h as usize * 4);
                    // PrintWindow requests an OS-rendered copy of this HWND, not the desktop.
                    let captured = PrintWindow(handle, dc, PW_RENDERFULLCONTENT) != 0;
                    GdiFlush();
                    let result = if captured {
                        let (w, h) = (w as usize, h as usize);
                        let data = std::slice::from_raw_parts(bits.cast::<u8>(), w * h * 4);
                        thumbnail(w, h, |x, y| {
                            let p = (y * w + x) * 4;
                            [data[p + 2], data[p + 1], data[p], 255]
                        })
                        .and_then(|frame| {
                            if frame
                                .rgba
                                .as_chunks::<4>()
                                .0
                                .iter()
                                .any(|p| p[0..3] != [0, 0, 0])
                            {
                                Ok(frame)
                            } else {
                                Err("Windows returned a blank preview. Try windowed mode.".into())
                            }
                        })
                    } else {
                        Err("Windows could not capture this window. Try windowed mode or check privilege levels.".into())
                    };
                    SelectObject(dc, old);
                    result
                }
            };
            if !bitmap.is_null() {
                DeleteObject(bitmap);
            }
            DeleteDC(dc);
            result
        }
    }
}
