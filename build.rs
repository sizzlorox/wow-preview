#[path = "src/icon.rs"]
#[allow(dead_code)]
mod icon;

fn main() {
    println!("cargo:rerun-if-changed=src/platform/macos.m");
    println!("cargo:rerun-if-changed=src/icon.rs");
    match std::env::var("CARGO_CFG_TARGET_OS").as_deref() {
        Ok("macos") => macos(),
        Ok("windows") => windows(),
        _ => {}
    }
}

fn macos() {
    cc::Build::new()
        .file("src/platform/macos.m")
        .flags(["-fobjc-arc", "-fblocks", "-mmacosx-version-min=14.0"])
        .compile("wow_preview_macos");
    for framework in [
        "AppKit",
        "ApplicationServices",
        "CoreGraphics",
        "CoreMedia",
        "CoreVideo",
        "IOSurface",
        "QuartzCore",
        "ScreenCaptureKit",
    ] {
        println!("cargo:rustc-link-lib=framework={framework}");
    }
}

/// Embeds the app icon and version details so Explorer and the taskbar show them for the .exe.
fn windows() {
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    let ico = out.join("wow-preview.ico");
    std::fs::write(&ico, ico_file(&[16, 20, 24, 32, 40, 48, 64, 96, 128, 256])).unwrap();
    let version = std::env::var("CARGO_PKG_VERSION").unwrap();
    let numeric = version
        .split(['.', '-', '+'])
        .take(3)
        .map(|part| part.parse::<u16>().unwrap_or(0).to_string())
        .collect::<Vec<_>>()
        .join(",");
    let rc = format!(
        r#"1 ICON "{ico}"
1 VERSIONINFO
FILEVERSION {numeric},0
PRODUCTVERSION {numeric},0
FILEOS 0x40004
FILETYPE 0x1
BEGIN
  BLOCK "StringFileInfo"
  BEGIN
    BLOCK "040904B0"
    BEGIN
      VALUE "FileDescription", "WoW Preview"
      VALUE "ProductName", "WoW Preview"
      VALUE "FileVersion", "{version}"
      VALUE "ProductVersion", "{version}"
      VALUE "OriginalFilename", "wow-preview.exe"
    END
  END
  BLOCK "VarFileInfo"
  BEGIN
    VALUE "Translation", 0x409, 1200
  END
END
"#,
        ico = ico.display().to_string().replace('\\', "\\\\"),
    );
    let rc_path = out.join("wow-preview.rc");
    std::fs::write(&rc_path, rc).unwrap();
    windows_resource(&rc_path);
}

#[cfg(windows)]
fn windows_resource(rc: &std::path::Path) {
    embed_resource::compile(rc, embed_resource::NONE)
        .manifest_required()
        .unwrap();
}

/// Cross-compiling from another OS has no resource compiler; the .exe then has no icon.
#[cfg(not(windows))]
fn windows_resource(_rc: &std::path::Path) {
    println!("cargo:warning=Not embedding the Windows icon: build on Windows to include it.");
}

/// An .ico with one 32-bit BGRA bitmap per size.
fn ico_file(sizes: &[u32]) -> Vec<u8> {
    let images: Vec<Vec<u8>> = sizes.iter().map(|&size| bitmap(size)).collect();
    let mut file = Vec::new();
    file.extend_from_slice(&[0, 0, 1, 0]);
    file.extend_from_slice(&(sizes.len() as u16).to_le_bytes());
    let mut offset = 6 + 16 * sizes.len() as u32;
    for (&size, image) in sizes.iter().zip(&images) {
        let dimension = if size >= 256 { 0 } else { size as u8 };
        file.extend_from_slice(&[dimension, dimension, 0, 0]);
        file.extend_from_slice(&1u16.to_le_bytes());
        file.extend_from_slice(&32u16.to_le_bytes());
        file.extend_from_slice(&(image.len() as u32).to_le_bytes());
        file.extend_from_slice(&offset.to_le_bytes());
        offset += image.len() as u32;
    }
    for image in images {
        file.extend_from_slice(&image);
    }
    file
}

/// BITMAPINFOHEADER, bottom-up BGRA pixels, then an empty AND mask.
fn bitmap(size: u32) -> Vec<u8> {
    let rgba = icon::rgba(size);
    let mask_row = size.div_ceil(32) * 4;
    let mut image = Vec::new();
    for value in [40, size, size * 2] {
        image.extend_from_slice(&value.to_le_bytes());
    }
    image.extend_from_slice(&1u16.to_le_bytes());
    image.extend_from_slice(&32u16.to_le_bytes());
    let pixel_bytes = size * size * 4 + mask_row * size;
    for value in [0, pixel_bytes, 0, 0, 0, 0] {
        image.extend_from_slice(&value.to_le_bytes());
    }
    for row in rgba.chunks_exact(size as usize * 4).rev() {
        for &[r, g, b, a] in row.as_chunks::<4>().0 {
            image.extend_from_slice(&[b, g, r, a]);
        }
    }
    image.resize(image.len() + (mask_row * size) as usize, 0);
    image
}
