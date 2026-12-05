use super::{ThumbEvent, ThumbSpec, ThumbStyle, Thumbnails, Wake};

/// Placeholder until the native live thumbnail backend lands.
pub struct NativeThumbnails;

impl Thumbnails for NativeThumbnails {
    fn open(_wake: Wake) -> Result<Self, String> {
        Err("Live thumbnails are not implemented on this platform yet.".into())
    }

    fn sync(&mut self, _specs: &[ThumbSpec], _style: ThumbStyle) {}

    fn events(&mut self) -> Vec<ThumbEvent> {
        Vec::new()
    }
}
