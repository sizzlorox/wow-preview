fn main() {
    println!("cargo:rerun-if-changed=src/platform/macos.m");
    if std::env::var("CARGO_CFG_TARGET_OS").as_deref() == Ok("macos") {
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
}
