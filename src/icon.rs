//! The app icon, drawn in code so the window, tray, and executable icons stay identical.
//! Std-only: `build.rs` includes this file to embed the icon in the Windows executable.

const BACKGROUND: [u8; 3] = [12, 14, 19];
const TILE: [u8; 3] = [130, 139, 154];
const ACCENT: [u8; 3] = [173, 255, 47];
/// Samples per axis for anti-aliased edges.
const SAMPLES: u32 = 4;

/// A rounded dark square with a 2×2 grid of tiles, the top-left one highlighted.
/// Returns straight (non-premultiplied) RGBA rows, top to bottom.
pub fn rgba(size: u32) -> Vec<u8> {
    let s = size as f32;
    let (radius, margin, gap) = (s * 0.22, s * 0.16, s * 0.08);
    let tile = (s - 2. * margin - gap) / 2.;
    let cell = |v: f32| {
        let v = v - margin;
        (v >= 0. && v < 2. * tile + gap && !(tile..tile + gap).contains(&v)).then_some(v >= tile)
    };
    let sample = |px: f32, py: f32| {
        // Distance outside the rounded background square.
        let dx = (radius - px).max(px - (s - radius)).max(0.);
        let dy = (radius - py).max(py - (s - radius)).max(0.);
        if dx.hypot(dy) > radius {
            return None;
        }
        Some(match (cell(px), cell(py)) {
            (Some(false), Some(false)) => ACCENT,
            (Some(_), Some(_)) => TILE,
            _ => BACKGROUND,
        })
    };
    let mut pixels = Vec::with_capacity((size * size * 4) as usize);
    for y in 0..size {
        for x in 0..size {
            let (mut sum, mut covered) = ([0u32; 3], 0u32);
            for sy in 0..SAMPLES {
                for sx in 0..SAMPLES {
                    let px = x as f32 + (sx as f32 + 0.5) / SAMPLES as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SAMPLES as f32;
                    if let Some(color) = sample(px, py) {
                        for (total, channel) in sum.iter_mut().zip(color) {
                            *total += u32::from(channel);
                        }
                        covered += 1;
                    }
                }
            }
            if covered == 0 {
                pixels.extend_from_slice(&[0; 4]);
            } else {
                let [r, g, b] = sum.map(|total| (total / covered) as u8);
                let alpha = (covered * 255 / (SAMPLES * SAMPLES)) as u8;
                pixels.extend_from_slice(&[r, g, b, alpha]);
            }
        }
    }
    pixels
}
