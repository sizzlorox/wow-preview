use crate::platform::{
    MAX_THUMBNAIL, MIN_THUMBNAIL, Rect, ThumbEvent, ThumbSpec, ThumbStyle, Thumbnails, Wake,
    WindowId,
};
use std::{
    cell::{Cell, RefCell},
    collections::BTreeMap,
    mem::size_of,
    ptr::{null, null_mut},
    rc::Rc,
    time::{Duration, Instant},
};
use windows_sys::{
    Win32::{
        Foundation::{
            COLORREF, ERROR_CLASS_ALREADY_EXISTS, GetLastError, HINSTANCE, HWND, LPARAM, LRESULT,
            POINT, RECT, WPARAM,
        },
        Graphics::{
            Dwm::{
                DWM_THUMBNAIL_PROPERTIES, DWM_TNP_OPACITY, DWM_TNP_RECTDESTINATION,
                DWM_TNP_SOURCECLIENTAREAONLY, DWM_TNP_VISIBLE, DwmIsCompositionEnabled,
                DwmRegisterThumbnail, DwmUnregisterThumbnail, DwmUpdateThumbnailProperties,
            },
            Gdi::{
                BeginPaint, CLIP_DEFAULT_PRECIS, CreateFontW, CreateSolidBrush, DEFAULT_CHARSET,
                DT_END_ELLIPSIS, DT_NOPREFIX, DT_SINGLELINE, DeleteObject, DrawTextW, EndPaint,
                FF_SWISS, FW_BOLD, FillRect, InvalidateRect, NONANTIALIASED_QUALITY,
                OUT_DEFAULT_PRECIS, PAINTSTRUCT, SelectObject, SetBkMode, SetTextColor,
                TRANSPARENT,
            },
        },
        System::{
            LibraryLoader::GetModuleHandleW,
            SystemServices::{MK_CONTROL, MK_LBUTTON, MK_RBUTTON},
        },
        UI::{
            HiDpi::GetDpiForWindow,
            Input::KeyboardAndMouse::{GetCapture, ReleaseCapture, SetCapture},
            WindowsAndMessaging::{
                CS_HREDRAW, CS_VREDRAW, CreateWindowExW, DefWindowProcW, DestroyWindow,
                GWLP_USERDATA, GetClientRect, GetCursorPos, GetWindowLongPtrW, GetWindowRect,
                HTTRANSPARENT, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA, LWA_COLORKEY, LoadCursorW,
                MA_NOACTIVATE, RegisterClassExW, SW_HIDE, SW_SHOWNOACTIVATE, SWP_NOACTIVATE,
                SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_SHOWWINDOW, SetLayeredWindowAttributes,
                SetWindowLongPtrW, SetWindowPos, SetWindowTextW, ShowWindow, WM_CAPTURECHANGED,
                WM_ERASEBKGND, WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_MOUSEMOVE, WM_NCHITTEST,
                WM_PAINT, WM_RBUTTONDOWN, WM_RBUTTONUP, WM_WINDOWPOSCHANGED, WNDCLASSEXW,
                WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST,
                WS_EX_TRANSPARENT, WS_POPUP,
            },
        },
    },
    core::PCWSTR,
    w,
};

const THUMB_CLASS: PCWSTR = w!("WowPreviewThumbnail");
const OVERLAY_CLASS: PCWSTR = w!("WowPreviewThumbnailLabel");
const COLOR_KEY: COLORREF = rgb([255, 0, 255]);
const RETRY: Duration = Duration::from_secs(1);

const fn rgb([r, g, b]: [u8; 3]) -> COLORREF {
    r as u32 | (g as u32) << 8 | (b as u32) << 16
}

fn int(value: u32) -> i32 {
    i32::try_from(value).unwrap_or(i32::MAX)
}

fn wide(text: &str) -> Vec<u16> {
    text.encode_utf16().chain([0]).collect()
}

#[derive(Clone, Copy)]
struct Drag {
    resize: bool,
    cursor: POINT,
    rect: RECT,
    moved: bool,
    resized: bool,
}

/// State reachable from both window procedures via `GWLP_USERDATA`; only shared references exist.
struct Shared {
    id: WindowId,
    queue: Rc<RefCell<Vec<ThumbEvent>>>,
    wake: Wake,
    overlay: Cell<HWND>,
    thumbnail: Cell<isize>,
    /// Border color and width while the active-client highlight is shown.
    highlight: Cell<Option<(COLORREF, i32)>>,
    locked: Cell<bool>,
    drag: Cell<Option<Drag>>,
    /// Set when a drag ends so `sync` re-applies the spec rectangle.
    dropped: Cell<bool>,
    label: RefCell<Vec<u16>>,
}

impl Shared {
    fn push(&self, events: &[ThumbEvent]) {
        if !events.is_empty() {
            self.queue.borrow_mut().extend_from_slice(events);
            (self.wake)();
        }
    }
}

fn shared<'a>(hwnd: HWND) -> Option<&'a Shared> {
    // The pointer is cleared before the owning `Box<Shared>` is dropped.
    unsafe { (GetWindowLongPtrW(hwnd, GWLP_USERDATA) as *const Shared).as_ref() }
}

fn update_thumbnail(hwnd: HWND, shared: &Shared) {
    let thumbnail = shared.thumbnail.get();
    if thumbnail == 0 {
        return;
    }
    let mut rect = RECT::default();
    unsafe { GetClientRect(hwnd, &mut rect) };
    if let Some((_, inset)) = shared.highlight.get() {
        rect.left += inset;
        rect.top += inset;
        rect.right = (rect.right - inset).max(rect.left);
        rect.bottom = (rect.bottom - inset).max(rect.top);
    }
    // Window opacity comes from the layered destination window, as in EVE-O Preview.
    let properties = DWM_THUMBNAIL_PROPERTIES {
        dwFlags: DWM_TNP_RECTDESTINATION
            | DWM_TNP_VISIBLE
            | DWM_TNP_OPACITY
            | DWM_TNP_SOURCECLIENTAREAONLY,
        rcDestination: rect,
        rcSource: RECT::default(),
        opacity: 255,
        fVisible: 1,
        fSourceClientAreaOnly: 1,
    };
    // Fails harmlessly once the source window has closed.
    unsafe { DwmUpdateThumbnailProperties(thumbnail, &properties) };
}

fn layout(hwnd: HWND, shared: &Shared) {
    let mut rect = RECT::default();
    unsafe {
        GetWindowRect(hwnd, &mut rect);
        SetWindowPos(
            shared.overlay.get(),
            null_mut(),
            rect.left,
            rect.top,
            rect.right - rect.left,
            rect.bottom - rect.top,
            SWP_NOZORDER | SWP_NOACTIVATE,
        );
    }
    update_thumbnail(hwnd, shared);
}

fn begin_drag(hwnd: HWND, shared: &Shared, resize: bool) {
    let mut drag = Drag {
        resize,
        cursor: POINT::default(),
        rect: RECT::default(),
        moved: false,
        resized: false,
    };
    unsafe {
        if GetCursorPos(&mut drag.cursor) == 0 || GetWindowRect(hwnd, &mut drag.rect) == 0 {
            return;
        }
        SetCapture(hwnd);
    }
    shared.drag.set(Some(drag));
}

fn drag_to(hwnd: HWND, shared: &Shared, buttons: u32) {
    let Some(mut drag) = shared.drag.get() else {
        return;
    };
    let mut cursor = POINT::default();
    if unsafe { GetCapture() } != hwnd || unsafe { GetCursorPos(&mut cursor) } == 0 {
        return;
    }
    let resize = buttons & MK_LBUTTON != 0 && buttons & MK_RBUTTON != 0;
    if resize != drag.resize {
        // Rebase so switching between move and resize mid-drag does not jump.
        if unsafe { GetWindowRect(hwnd, &mut drag.rect) } == 0 {
            return;
        }
        drag.cursor = cursor;
        drag.resize = resize;
    }
    let (dx, dy) = (cursor.x - drag.cursor.x, cursor.y - drag.cursor.y);
    if resize {
        let width = (drag.rect.right - drag.rect.left + dx)
            .clamp(int(MIN_THUMBNAIL[0]), int(MAX_THUMBNAIL[0]));
        let height = (drag.rect.bottom - drag.rect.top + dy)
            .clamp(int(MIN_THUMBNAIL[1]), int(MAX_THUMBNAIL[1]));
        drag.resized |= dx != 0 || dy != 0;
        shared.drag.set(Some(drag));
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                0,
                0,
                width,
                height,
                SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    } else {
        drag.moved |= dx != 0 || dy != 0;
        shared.drag.set(Some(drag));
        unsafe {
            SetWindowPos(
                hwnd,
                null_mut(),
                drag.rect.left + dx,
                drag.rect.top + dy,
                0,
                0,
                SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE,
            )
        };
    }
}

fn end_drag(hwnd: HWND, shared: &Shared) {
    let Some(drag) = shared.drag.take() else {
        return;
    };
    let mut rect = RECT::default();
    if unsafe { GetWindowRect(hwnd, &mut rect) } == 0 {
        return;
    }
    shared.dropped.set(true);
    let mut events = Vec::new();
    if drag.moved {
        events.push(ThumbEvent::Moved(shared.id, [rect.left, rect.top]));
    }
    if drag.resized {
        let size = [rect.right - rect.left, rect.bottom - rect.top].map(|v| v.max(0) as u32);
        events.push(ThumbEvent::Resized(shared.id, size));
    }
    shared.push(&events);
}

fn paint(hwnd: HWND, draw: impl FnOnce(&PAINTSTRUCT, RECT)) {
    let mut paint = PAINTSTRUCT::default();
    let mut rect = RECT::default();
    unsafe {
        BeginPaint(hwnd, &mut paint);
        GetClientRect(hwnd, &mut rect);
    }
    draw(&paint, rect);
    unsafe { EndPaint(hwnd, &paint) };
}

fn fill(paint: &PAINTSTRUCT, rect: &RECT, color: COLORREF) {
    unsafe {
        let brush = CreateSolidBrush(color);
        FillRect(paint.hdc, rect, brush);
        DeleteObject(brush);
    }
}

unsafe extern "system" fn thumb_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    let shared = shared(hwnd);
    let buttons = wparam as u32;
    match (message, shared) {
        (WM_MOUSEACTIVATE, _) => return MA_NOACTIVATE as LRESULT,
        (WM_ERASEBKGND, _) => return 1,
        (WM_PAINT, _) => {
            // DWM composes the live image over this; only the highlight border stays visible.
            let color = shared
                .and_then(|shared| shared.highlight.get())
                .map_or(0, |(color, _)| color);
            paint(hwnd, |paint, rect| fill(paint, &rect, color));
            return 0;
        }
        (WM_WINDOWPOSCHANGED, Some(shared)) => layout(hwnd, shared),
        (WM_LBUTTONDOWN, Some(shared)) => {
            if shared.drag.get().is_none() {
                shared.push(&[if buttons & MK_CONTROL != 0 {
                    ThumbEvent::Minimize(shared.id)
                } else {
                    ThumbEvent::Activate(shared.id)
                }]);
            }
            return 0;
        }
        (WM_RBUTTONDOWN, Some(shared)) => {
            if !shared.locked.get() && shared.drag.get().is_none() {
                begin_drag(hwnd, shared, buttons & MK_LBUTTON != 0);
            }
            return 0;
        }
        (WM_MOUSEMOVE, Some(shared)) => {
            drag_to(hwnd, shared, buttons);
            return 0;
        }
        (WM_RBUTTONUP, Some(_)) => {
            if unsafe { GetCapture() } == hwnd {
                unsafe { ReleaseCapture() };
            }
            return 0;
        }
        (WM_CAPTURECHANGED, Some(shared)) => end_drag(hwnd, shared),
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

unsafe extern "system" fn overlay_proc(
    hwnd: HWND,
    message: u32,
    wparam: WPARAM,
    lparam: LPARAM,
) -> LRESULT {
    match message {
        WM_NCHITTEST => return HTTRANSPARENT as LRESULT,
        WM_MOUSEACTIVATE => return MA_NOACTIVATE as LRESULT,
        WM_ERASEBKGND => return 1,
        WM_PAINT => {
            paint(hwnd, |paint, rect| {
                fill(paint, &rect, COLOR_KEY);
                let Some(shared) = shared(hwnd) else {
                    return;
                };
                let label = shared.label.borrow();
                let scale =
                    |value: i32| value * unsafe { GetDpiForWindow(hwnd) }.max(96) as i32 / 96;
                // Antialiasing would blend glyph edges with the color key and leave a fringe.
                let font = unsafe {
                    CreateFontW(
                        -scale(14),
                        0,
                        0,
                        0,
                        FW_BOLD as i32,
                        0,
                        0,
                        0,
                        DEFAULT_CHARSET as u32,
                        OUT_DEFAULT_PRECIS as u32,
                        CLIP_DEFAULT_PRECIS as u32,
                        NONANTIALIASED_QUALITY as u32,
                        FF_SWISS as u32,
                        w!("Segoe UI"),
                    )
                };
                let border = shared.highlight.get().map_or(0, |(_, width)| width);
                let margin = scale(4) + border;
                let format = DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS;
                let len = label.len() as i32 - 1;
                unsafe {
                    let previous = SelectObject(paint.hdc, font);
                    SetBkMode(paint.hdc, TRANSPARENT as i32);
                    for (offset, color) in [(scale(1), rgb([16, 16, 16])), (0, rgb([255; 3]))] {
                        let mut text = RECT {
                            left: rect.left + margin + offset,
                            top: rect.top + margin + offset,
                            right: rect.right - margin + offset,
                            bottom: rect.bottom - margin + offset,
                        };
                        SetTextColor(paint.hdc, color);
                        DrawTextW(paint.hdc, label.as_ptr(), len, &mut text, format);
                    }
                    SelectObject(paint.hdc, previous);
                    DeleteObject(font);
                }
            });
            return 0;
        }
        _ => {}
    }
    unsafe { DefWindowProcW(hwnd, message, wparam, lparam) }
}

type Procedure = unsafe extern "system" fn(HWND, u32, WPARAM, LPARAM) -> LRESULT;

fn register_class(instance: HINSTANCE, name: PCWSTR, procedure: Procedure) -> bool {
    let class = WNDCLASSEXW {
        cbSize: size_of::<WNDCLASSEXW>() as u32,
        style: CS_HREDRAW | CS_VREDRAW,
        lpfnWndProc: Some(procedure),
        hInstance: instance,
        hCursor: unsafe { LoadCursorW(null_mut(), IDC_ARROW) },
        lpszClassName: name,
        ..Default::default()
    };
    unsafe { RegisterClassExW(&class) != 0 || GetLastError() == ERROR_CLASS_ALREADY_EXISTS }
}

struct Thumb {
    hwnd: HWND,
    shared: Box<Shared>,
    rect: Rect,
    label: String,
    style: Option<ThumbStyle>,
    retry: Instant,
}

impl Thumb {
    fn create(spec: &ThumbSpec, style: ThumbStyle, owner: &NativeThumbnails) -> Option<Self> {
        let shared = Box::new(Shared {
            id: spec.id,
            queue: owner.queue.clone(),
            wake: owner.wake.clone(),
            overlay: Cell::new(null_mut()),
            thumbnail: Cell::new(0),
            highlight: Cell::new(None),
            locked: Cell::new(style.locked),
            drag: Cell::new(None),
            dropped: Cell::new(false),
            label: RefCell::new(vec![0]),
        });
        unsafe {
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                THUMB_CLASS,
                null(),
                WS_POPUP,
                spec.rect.x,
                spec.rect.y,
                int(spec.rect.width),
                int(spec.rect.height),
                null_mut(),
                null_mut(),
                owner.instance,
                null(),
            );
            if hwnd.is_null() {
                return None;
            }
            let overlay = CreateWindowExW(
                WS_EX_LAYERED
                    | WS_EX_TRANSPARENT
                    | WS_EX_TOOLWINDOW
                    | WS_EX_NOACTIVATE
                    | WS_EX_TOPMOST,
                OVERLAY_CLASS,
                null(),
                WS_POPUP,
                spec.rect.x,
                spec.rect.y,
                int(spec.rect.width),
                int(spec.rect.height),
                hwnd,
                null_mut(),
                owner.instance,
                null(),
            );
            if overlay.is_null() {
                DestroyWindow(hwnd);
                return None;
            }
            shared.overlay.set(overlay);
            let pointer = &raw const *shared as isize;
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, pointer);
            SetWindowLongPtrW(overlay, GWLP_USERDATA, pointer);
            let mut thumb = Self {
                hwnd,
                shared,
                rect: spec.rect,
                label: String::new(),
                style: None,
                retry: Instant::now(),
            };
            // Layered windows stay invisible until their attributes are set.
            thumb.set_opacity(style.opacity);
            thumb.register();
            SetWindowPos(
                hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW,
            );
            thumb.update(spec, style);
            Some(thumb)
        }
    }

    fn register(&mut self) {
        self.retry = Instant::now() + RETRY;
        let mut thumbnail = 0;
        // Fails when the source window has just closed; `update` retries periodically.
        if unsafe { DwmRegisterThumbnail(self.hwnd, self.shared.id.native as HWND, &mut thumbnail) }
            == 0
        {
            self.shared.thumbnail.set(thumbnail);
            update_thumbnail(self.hwnd, &self.shared);
        }
    }

    fn update(&mut self, spec: &ThumbSpec, style: ThumbStyle) {
        if self.shared.thumbnail.get() == 0 && Instant::now() >= self.retry {
            self.register();
        }
        let shared = &*self.shared;
        let overlay = shared.overlay.get();
        let previous = self.style.replace(style);
        if previous.map(|p| p.opacity) != Some(style.opacity) {
            self.set_opacity(style.opacity);
        }
        shared.locked.set(style.locked);
        let highlight = (style.highlight_active && spec.active && style.highlight_width > 0)
            .then(|| (rgb(style.highlight_rgb), i32::from(style.highlight_width)));
        if highlight != shared.highlight.get() {
            shared.highlight.set(highlight);
            update_thumbnail(self.hwnd, shared);
            unsafe {
                InvalidateRect(self.hwnd, null(), 0);
                InvalidateRect(overlay, null(), 0);
            }
        }
        let dropped = shared.dropped.take();
        if (dropped || spec.rect != self.rect) && shared.drag.get().is_none() {
            self.rect = spec.rect;
            unsafe {
                SetWindowPos(
                    self.hwnd,
                    null_mut(),
                    spec.rect.x,
                    spec.rect.y,
                    int(spec.rect.width),
                    int(spec.rect.height),
                    SWP_NOZORDER | SWP_NOACTIVATE,
                )
            };
        }
        let label = if spec.minimized {
            format!("{} (minimized)", spec.label)
        } else {
            spec.label.clone()
        };
        if label != self.label {
            *shared.label.borrow_mut() = wide(&label);
            self.label = label;
            unsafe {
                SetWindowTextW(self.hwnd, shared.label.borrow().as_ptr());
                InvalidateRect(overlay, null(), 0);
            }
        }
        if previous.map(|p| p.show_label) != Some(style.show_label) {
            let show = if style.show_label {
                SW_SHOWNOACTIVATE
            } else {
                SW_HIDE
            };
            unsafe { ShowWindow(overlay, show) };
        }
    }

    fn set_opacity(&self, opacity: u8) {
        let alpha = (u32::from(opacity.min(100)) * 255 / 100) as u8;
        // EVE-O keeps the label more legible than the image when translucent.
        let label_alpha = if opacity > 80 {
            255
        } else {
            (u32::from(100 + opacity) * 255 / 200) as u8
        };
        // The window stays layered so the DWM thumbnail, a child of its visual, fades with it and
        // toggling the style never interrupts the registered thumbnail.
        unsafe {
            SetLayeredWindowAttributes(self.hwnd, 0, alpha, LWA_ALPHA);
            SetLayeredWindowAttributes(
                self.shared.overlay.get(),
                COLOR_KEY,
                label_alpha,
                LWA_COLORKEY | LWA_ALPHA,
            );
        }
    }

    fn raise(&self) {
        unsafe {
            SetWindowPos(
                self.hwnd,
                HWND_TOPMOST,
                0,
                0,
                0,
                0,
                SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE,
            )
        };
    }
}

impl Drop for Thumb {
    fn drop(&mut self) {
        let overlay = self.shared.overlay.get();
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, 0);
            SetWindowLongPtrW(overlay, GWLP_USERDATA, 0);
            if self.shared.thumbnail.get() != 0 {
                DwmUnregisterThumbnail(self.shared.thumbnail.get());
            }
            DestroyWindow(overlay);
            DestroyWindow(self.hwnd);
        }
    }
}

/// One DWM-composited, topmost, non-activating popup per client, as in EVE-O Preview.
pub struct NativeThumbnails {
    instance: HINSTANCE,
    queue: Rc<RefCell<Vec<ThumbEvent>>>,
    wake: Wake,
    thumbs: BTreeMap<WindowId, Thumb>,
    active: Vec<WindowId>,
}

impl Thumbnails for NativeThumbnails {
    fn open(wake: Wake) -> Result<Self, String> {
        let mut enabled = 0;
        if unsafe { DwmIsCompositionEnabled(&mut enabled) } != 0 || enabled == 0 {
            return Err(
                "Desktop composition (DWM) is unavailable, so live thumbnails cannot be shown."
                    .into(),
            );
        }
        let instance = unsafe { GetModuleHandleW(null()) };
        if !register_class(instance, THUMB_CLASS, thumb_proc)
            || !register_class(instance, OVERLAY_CLASS, overlay_proc)
        {
            return Err("Windows could not register the thumbnail window classes.".into());
        }
        Ok(Self {
            instance,
            queue: Rc::default(),
            wake,
            thumbs: BTreeMap::new(),
            active: Vec::new(),
        })
    }

    fn sync(&mut self, specs: &[ThumbSpec], style: ThumbStyle) {
        self.thumbs
            .retain(|id, _| specs.iter().any(|spec| spec.id == *id));
        for spec in specs {
            if let Some(thumb) = self.thumbs.get_mut(&spec.id) {
                thumb.update(spec, style);
            } else if let Some(thumb) = Thumb::create(spec, style, self) {
                self.thumbs.insert(spec.id, thumb);
            }
        }
        let active: Vec<_> = specs
            .iter()
            .filter(|spec| spec.active)
            .map(|spec| spec.id)
            .collect();
        if active != self.active {
            // Games may raise themselves above other topmost windows when activated.
            self.thumbs.values().for_each(Thumb::raise);
            self.active = active;
        }
    }

    fn events(&mut self) -> Vec<ThumbEvent> {
        self.queue.take()
    }
}
