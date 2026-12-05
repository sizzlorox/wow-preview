#[cfg(target_os = "linux")]
mod x11;
#[cfg(target_os = "linux")]
pub use x11::Native;
#[cfg(target_os = "macos")]
mod macos;
#[cfg(target_os = "macos")]
pub use macos::Native;
#[cfg(target_os = "windows")]
mod windows;
#[cfg(target_os = "windows")]
pub use windows::Native;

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

pub struct Preview {
    pub size: [usize; 2],
    pub rgba: Vec<u8>,
}

#[derive(Clone, Copy)]
pub enum Action {
    Focus,
    Minimize,
}

pub trait Backend: Sized {
    const GUIDANCE: &'static str;
    const CAN_MINIMIZE: bool;

    fn open() -> Result<Self, String>;
    fn windows(&self) -> Result<Vec<Window>, String>;
    fn act(&self, id: WindowId, action: Action) -> Result<(), String>;
    fn preview(&self, id: WindowId, title: &str) -> Result<Preview, String>;

    #[cfg(target_os = "macos")]
    fn request_capture_permission(&self);
}

#[cfg(any(not(target_os = "macos"), test))]
const MAX_SOURCE_PIXELS: usize = 16_777_216;
const MAX_THUMBNAIL_EDGE: usize = 512;

#[cfg(any(not(target_os = "macos"), test))]
fn source_size(width: usize, height: usize) -> Result<(), String> {
    if matches!(width.checked_mul(height), Some(1..=MAX_SOURCE_PIXELS)) {
        Ok(())
    } else {
        Err("Window dimensions are not supported for preview.".into())
    }
}

#[cfg(any(not(target_os = "macos"), test))]
fn thumbnail(
    width: usize,
    height: usize,
    mut pixel: impl FnMut(usize, usize) -> [u8; 4],
) -> Result<Preview, String> {
    source_size(width, height)?;
    let longest = width.max(height).max(MAX_THUMBNAIL_EDGE);
    let w = (width * MAX_THUMBNAIL_EDGE / longest).max(1);
    let h = (height * MAX_THUMBNAIL_EDGE / longest).max(1);
    let mut rgba = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            rgba.extend(pixel(x * width / w, y * height / h));
        }
    }
    Ok(Preview { size: [w, h], rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn thumbnails_are_bounded_and_keep_aspect_ratio() {
        let frame = thumbnail(1920, 960, |_, _| [10, 20, 30, 255]).unwrap();
        assert_eq!(frame.size, [512, 256]);
        assert_eq!(frame.rgba.len(), 512 * 256 * 4);
        assert_eq!(&frame.rgba[0..4], &[10, 20, 30, 255]);
        assert!(thumbnail(usize::MAX, 2, |_, _| unreachable!()).is_err());
    }
}
