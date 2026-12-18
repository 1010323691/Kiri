fn main() {
    slint_build::compile("../ui/overlay.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos" {
        println!("cargo:rerun-if-changed=../platform/macos/capture.m");
        println!("cargo:rerun-if-changed=../platform/macos/playback.m");
        println!("cargo:rerun-if-changed=../platform/macos/record.m");
        for file in ["macos_media.m", "video_export.m", "macos_startup.m"] {
            println!("cargo:rerun-if-changed=../src-tauri/src/{file}");
        }
        cc::Build::new()
            .define("KIRI_SLINT", "1")
            .file("../src-tauri/src/macos_media.m")
            .file("../src-tauri/src/video_export.m")
            .file("../src-tauri/src/macos_startup.m")
            .flag("-fobjc-arc")
            .flag("-fmodules")
            .flag("-Wno-deprecated-declarations")
            .compile("kiri_media");
        let mut cc = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_PROBE").is_some() {
            cc.define("KIRI_PROBE", "1");
        }
        cc.file("../platform/macos/capture.m")
            .file("../platform/macos/playback.m")
            .file("../platform/macos/record.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("kiri_capture");
        for framework in [
            "AVFoundation",
            "ServiceManagement",
            "CoreServices",
            "CoreGraphics",
            "Foundation",
            "ImageIO",
            "UniformTypeIdentifiers",
            "Metal",
            "CoreImage",
            "QuartzCore",
            "CoreMedia",
            "CoreVideo",
            "ScreenCaptureKit",
            "AppKit",
        ] {
            println!("cargo:rustc-link-lib=framework={framework}");
        }
    }
    if std::env::var_os("CARGO_FEATURE_PROBE").is_some()
        && std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos"
    {
        println!("cargo:rerun-if-changed=../tests/present.m");
        cc::Build::new()
            .file("../tests/present.m")
            .flag("-fobjc-arc")
            .compile("present_probe");
        println!("cargo:rustc-link-lib=framework=QuartzCore");
        println!("cargo:rustc-link-lib=framework=IOKit");
    }
}
