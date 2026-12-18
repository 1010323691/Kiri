fn main() {
    slint_build::compile("../ui/overlay.slint").unwrap();
    if std::env::var("CARGO_CFG_TARGET_OS").unwrap() == "macos" {
        println!("cargo:rerun-if-changed=../platform/macos/capture.m");
        let mut cc = cc::Build::new();
        if std::env::var_os("CARGO_FEATURE_PROBE").is_some() {
            cc.define("KIRI_PROBE", "1");
        }
        cc.file("../platform/macos/capture.m")
            .flag("-fobjc-arc")
            .flag("-fblocks")
            .compile("kiri_capture");
        for framework in [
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
