use super::{
    Action, Backend, MAX_THUMBNAIL, MIN_THUMBNAIL, ThumbEvent, ThumbSpec, ThumbStyle, Thumbnails,
    Wake, Window, WindowId,
};
use raw_window_handle::RawWindowHandle;
use std::{
    collections::{HashMap, hash_map::Entry},
    ffi::{CStr, CString, c_char, c_void},
    ptr::NonNull,
    sync::{
        Mutex, PoisonError,
        atomic::{AtomicBool, Ordering},
    },
};

type Callback = unsafe extern "C" fn(*mut c_void, u32, u32, *const c_char, bool);

unsafe extern "C" {
    fn wp_windows(context: *mut c_void, callback: Callback) -> bool;
    fn wp_focus(window: u32, pid: u32) -> i32;
    fn wp_capture_permission(request: bool) -> bool;
    fn wp_set_dock_icon(visible: bool);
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

    fn set_panel_in_tray(&self, _panel: RawWindowHandle, in_tray: bool) -> Result<(), String> {
        unsafe { wp_set_dock_icon(!in_tray) };
        Ok(())
    }

    fn request_capture_permission(&self) {
        unsafe { wp_capture_permission(true) };
    }
}

/// Mirrors `ThumbConfig` in macos.m.
#[repr(C)]
struct ThumbConfig {
    min_width: u32,
    min_height: u32,
    max_width: u32,
    max_height: u32,
}

/// Mirrors `ThumbState` in macos.m. `label` is only read during the call.
#[repr(C)]
struct ThumbState {
    x: i32,
    y: i32,
    width: u32,
    height: u32,
    label: *const c_char,
    active: bool,
    opacity: u8,
    show_label: bool,
    highlight: bool,
    highlight_rgb: [u8; 3],
    highlight_width: u8,
    locked: bool,
    max_fps: u8,
}

type ThumbCallback = unsafe extern "C" fn(*mut c_void, u32, u32, u32, i32, i32);

unsafe extern "C" {
    fn wp_thumbs_set_callback(
        context: *mut c_void,
        callback: Option<ThumbCallback>,
        config: *const ThumbConfig,
    );
    fn wp_thumb_create(window: u32, pid: u32) -> *mut c_void;
    fn wp_thumb_update(thumb: *mut c_void, state: *const ThumbState);
    fn wp_thumb_destroy(thumb: *mut c_void);
}

struct Shared {
    events: Mutex<Vec<ThumbEvent>>,
    wake: Wake,
}

/// Called by macos.m on the main thread from thumbnail mouse handlers.
unsafe extern "C" fn thumb_event(
    context: *mut c_void,
    kind: u32,
    native: u32,
    owner: u32,
    a: i32,
    b: i32,
) {
    // `context` is the boxed `Shared`, which outlives the registration.
    let shared = unsafe { &*context.cast::<Shared>() };
    let id = WindowId {
        native: native as usize,
        owner,
    };
    let event = match kind {
        0 => ThumbEvent::Activate(id),
        1 => ThumbEvent::Minimize(id),
        2 => ThumbEvent::Moved(id, [a, b]),
        3 => ThumbEvent::Resized(id, [a.max(0) as u32, b.max(0) as u32]),
        _ => return,
    };
    shared
        .events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(event);
    (shared.wake)();
}

struct Thumb {
    handle: NonNull<c_void>,
    /// `None` forces the next sync to re-send the spec.
    applied: Option<ThumbSpec>,
}

static THUMBNAILS_OPEN: AtomicBool = AtomicBool::new(false);

/// Floating `NSPanel` thumbnails fed by one ScreenCaptureKit stream each.
///
/// Opening succeeds without Screen Recording permission; thumbnails then stay black, and capture
/// is retried whenever a thumbnail's spec or the style changes.
pub struct NativeThumbnails {
    shared: Box<Shared>,
    thumbs: HashMap<WindowId, Thumb>,
    style: Option<ThumbStyle>,
}

impl Thumbnails for NativeThumbnails {
    fn open(wake: Wake) -> Result<Self, String> {
        if THUMBNAILS_OPEN.swap(true, Ordering::AcqRel) {
            return Err("Live thumbnails are already open.".into());
        }
        let shared = Box::new(Shared {
            events: Mutex::new(Vec::new()),
            wake,
        });
        let config = ThumbConfig {
            min_width: MIN_THUMBNAIL[0],
            min_height: MIN_THUMBNAIL[1],
            max_width: MAX_THUMBNAIL[0],
            max_height: MAX_THUMBNAIL[1],
        };
        let context = (&raw const *shared).cast_mut().cast();
        unsafe { wp_thumbs_set_callback(context, Some(thumb_event), &config) };
        Ok(Self {
            shared,
            thumbs: HashMap::new(),
            style: None,
        })
    }

    fn sync(&mut self, specs: &[ThumbSpec], style: ThumbStyle) {
        let restyle = self.style != Some(style);
        self.style = Some(style);
        self.thumbs.retain(|id, thumb| {
            let keep = specs.iter().any(|spec| spec.id == *id);
            if !keep {
                unsafe { wp_thumb_destroy(thumb.handle.as_ptr()) };
            }
            keep
        });
        for spec in specs {
            let thumb = match self.thumbs.entry(spec.id) {
                Entry::Occupied(entry) => entry.into_mut(),
                Entry::Vacant(entry) => {
                    let handle = unsafe { wp_thumb_create(spec.id.native as u32, spec.id.owner) };
                    let Some(handle) = NonNull::new(handle) else {
                        continue;
                    };
                    entry.insert(Thumb {
                        handle,
                        applied: None,
                    })
                }
            };
            if !restyle && thumb.applied.as_ref() == Some(spec) {
                continue;
            }
            let label = CString::new(spec.label.replace('\0', "")).unwrap_or_default();
            let state = ThumbState {
                x: spec.rect.x,
                y: spec.rect.y,
                width: spec.rect.width,
                height: spec.rect.height,
                label: label.as_ptr(),
                active: spec.active,
                opacity: style.opacity,
                show_label: style.show_label,
                highlight: style.highlight_active && style.highlight_width > 0,
                highlight_rgb: style.highlight_rgb,
                highlight_width: style.highlight_width.min(10),
                locked: style.locked,
                max_fps: style.max_fps.max(1),
            };
            // The label is copied before this returns.
            unsafe { wp_thumb_update(thumb.handle.as_ptr(), &state) };
            thumb.applied = Some(spec.clone());
        }
    }

    fn events(&mut self) -> Vec<ThumbEvent> {
        let events = std::mem::take(
            &mut *self
                .shared
                .events
                .lock()
                .unwrap_or_else(PoisonError::into_inner),
        );
        for event in &events {
            // The panel was dragged away from its spec; re-apply even if the spec is unchanged.
            if let ThumbEvent::Moved(id, _) | ThumbEvent::Resized(id, _) = event
                && let Some(thumb) = self.thumbs.get_mut(id)
            {
                thumb.applied = None;
            }
        }
        events
    }
}

impl Drop for NativeThumbnails {
    fn drop(&mut self) {
        for (_, thumb) in self.thumbs.drain() {
            unsafe { wp_thumb_destroy(thumb.handle.as_ptr()) };
        }
        unsafe { wp_thumbs_set_callback(std::ptr::null_mut(), None, std::ptr::null()) };
        THUMBNAILS_OPEN.store(false, Ordering::Release);
    }
}
