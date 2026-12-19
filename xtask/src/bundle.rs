//! Local development bundle only. Never install or replace an application.
use super::*;
fn sign(identity: &str, path: &Path) -> Result<()> {
    ensure!(
        Command::new("/usr/bin/codesign")
            .args(["--force", "--sign", identity, "--timestamp=none"])
            .arg(path)
            .status()?
            .success(),
        "signing failed"
    );
    Ok(())
}
pub fn build(diagnostic: bool) -> Result<std::path::PathBuf> {
    ensure!(cfg!(target_os = "macos"), "requires macOS");
    let id = std::env::var("KIRI_SIGNING_IDENTITY").context("KIRI_SIGNING_IDENTITY required")?;
    ensure!(
        id.len() == 40 && id.bytes().all(|c| c.is_ascii_hexdigit()),
        "provide certificate SHA-1"
    );
    let triple = if cfg!(target_arch = "aarch64") {
        "aarch64-apple-darwin"
    } else {
        "x86_64-apple-darwin"
    };
    prepare::run(triple, true)?;
    let translation = translate::run(triple, true)?;
    let extra: &[&str] = if diagnostic {
        &["--features", "probe", "--example", "real_capture"]
    } else {
        &[]
    };
    ensure!(
        Command::new("cargo")
            .args(["build", "--release", "--locked", "-p", "kiri-desktop"])
            .args(extra)
            .status()?
            .success(),
        "app build failed"
    );
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "target".into());
    let runtime = Path::new("target/ocr-runtime").join(triple);
    let stage = tempfile::Builder::new()
        .prefix("mac-test-")
        .tempdir_in("target")?;
    let app = stage.path().join("Kiri Slint.app");
    let mac = app.join("Contents/MacOS");
    let resources = app.join("Contents/Resources");
    fs::create_dir_all(resources.join("models"))?;
    fs::create_dir_all(&mac)?;
    fs::copy(
        target.join(if diagnostic {
            "release/examples/real_capture"
        } else {
            "release/kiri-desktop"
        }),
        mac.join("kiri-slint"),
    )?;
    fs::copy("LICENSE", resources.join("Kiri-LICENSE"))?;
    fs::copy("src-tauri/icons/icon.icns", resources.join("icon.icns"))?;
    for name in [
        "PP-OCRv6_small_det.mnn",
        "PP-OCRv6_small_rec.mnn",
        "ppocr_keys_v6_small.txt",
    ] {
        fs::copy(
            runtime.join("models").join(name),
            resources.join("models").join(name),
        )?;
    }
    for name in ["LICENSE", "NOTICE.txt"] {
        fs::copy(runtime.join(name), resources.join(name))?;
    }
    let engine = mac.join("kiri-ocr-engine");
    fs::copy(runtime.join("kiri-ocr-engine"), &engine)?;
    sign(&id, &engine)?;
    for (name, _, _) in translate::MODELS {
        let file = Path::new("models/translate").join(name);
        fs::create_dir_all(resources.join(&file).parent().unwrap())?;
        fs::copy(translation.join(&file), resources.join(&file))?;
    }
    for name in ["translate-NOTICE.txt", "translate-LICENSE"] {
        fs::copy(translation.join(name), resources.join(name))?;
    }
    let translator = mac.join("kiri-translate");
    fs::copy(translation.join("kiri-translate"), &translator)?;
    sign(&id, &translator)?;
    fs::write(
        app.join("Contents/Info.plist"),
        include_str!("../../platform/macos/Info.plist"),
    )?;
    sign(&id, &app)?;
    ensure!(
        Command::new("/usr/bin/codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&app)
            .status()?
            .success(),
        "invalid signature"
    );
    let _ = stage.keep();
    println!("{}", app.canonicalize()?.display());
    Ok(app)
}
