// Local, non-publishing artifacts. Only stage an explicit allowlist.
use super::*;
use std::path::PathBuf;
const VERSION: &str = "1.7.1";
fn run(cmd: &mut Command) -> Result<()> {
    let tool = cmd.get_program().to_owned();
    ensure!(
        cmd.status()
            .with_context(|| format!("Unable to start {tool:?}"))?
            .success(),
        "{tool:?} failed"
    );
    Ok(())
}
fn triple() -> Result<&'static str> {
    match (std::env::consts::OS, std::env::consts::ARCH) {
        ("windows", "x86_64") => Ok("x86_64-pc-windows-msvc"),
        ("linux", "x86_64") => Ok("x86_64-unknown-linux-gnu"),
        ("linux", "aarch64") => Ok("aarch64-unknown-linux-gnu"),
        ("macos", "aarch64") => Ok("aarch64-apple-darwin"),
        ("macos", "x86_64") => Ok("x86_64-apple-darwin"),
        _ => bail!("Unsupported native packaging host"),
    }
}
fn copy(source: impl AsRef<Path>, dest: impl AsRef<Path>, executable: bool) -> Result<()> {
    let dest = dest.as_ref();
    fs::create_dir_all(dest.parent().unwrap())?;
    fs::copy(source.as_ref(), dest)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(
            dest,
            fs::Permissions::from_mode(if executable { 0o755 } else { 0o644 }),
        )?;
    }
    #[cfg(not(unix))]
    let _ = executable;
    Ok(())
}
fn stage(dest: &Path, bin: &Path, runtime: &Path, translation: Option<&Path>, win: bool) -> Result<()> {
    copy(
        bin,
        dest.join(if win { "kiri-slint.exe" } else { "kiri-slint" }),
        true,
    )?;
    copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../LICENSE"),
        dest.join("LICENSE"),
        false,
    )?;
    for name in ["NOTICE.txt", "LICENSE"] {
        copy(runtime.join(name), dest.join(format!("ocr-{name}")), false)?;
    }
    let helper = if win {
        "models/nbocr.exe"
    } else {
        "kiri-ocr-engine"
    };
    copy(runtime.join(helper), dest.join(helper), true)?;
    for (name, _) in prepare::MODELS {
        let file = Path::new("models").join(name);
        copy(runtime.join(&file), dest.join(&file), false)?;
    }
    if let Some(t) = translation {
        let engine = translate::engine_name(if win { "windows" } else { "unix" });
        copy(t.join(engine), dest.join(engine), true)?;
        for name in ["translate-NOTICE.txt", "translate-LICENSE"] {
            copy(t.join(name), dest.join(name), false)?;
        }
        for (name, _, _) in translate::MODELS {
            let file = Path::new("models/translate").join(name);
            copy(t.join(&file), dest.join(&file), false)?;
        }
    }
    Ok(())
}
fn linux(root: &Path, artifact: &Path) -> Result<()> {
    let arch = if cfg!(target_arch = "x86_64") {
        "amd64"
    } else {
        "arm64"
    };
    let control = root.join("DEBIAN");
    fs::create_dir_all(&control)?;
    fs::write(
        control.join("control"),
        format!(
            "Package: kiri-slint\nVersion: {VERSION}\nArchitecture: {arch}\nMaintainer: Kiri Slint contributors\nSection: graphics\nPriority: optional\nDepends: libpulse0, libxdo3, libvulkan1, libxkbcommon0, libxcb1, libwayland-client0, libgstreamer1.0-0, libgstreamer-plugins-base1.0-0, gstreamer1.0-gl, gstreamer1.0-plugins-base, gstreamer1.0-plugins-good, gstreamer1.0-plugins-bad, gstreamer1.0-plugins-ugly, gstreamer1.0-libav, gstreamer1.0-pipewire, gstreamer1.0-pulseaudio\nDescription: Local capture and annotation with Kiri Slint\n"
        ),
    )?;
    let desktop = root.join("usr/share/applications");
    fs::create_dir_all(&desktop)?;
    fs::write(
        desktop.join("io.github.gao1010323691.kirislint.desktop"),
        "[Desktop Entry]\nType=Application\nName=Kiri Slint\nExec=/opt/kiri-slint/kiri-slint --library\nIcon=kiri-slint\nTerminal=false\nCategories=Graphics;Utility;\n",
    )?;
    copy(
        "src-tauri/icons/128x128.png",
        root.join("usr/share/icons/hicolor/128x128/apps/kiri-slint.png"),
        false,
    )?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        fs::create_dir_all(root.join("usr/bin"))?;
        symlink(
            "/opt/kiri-slint/kiri-slint",
            root.join("usr/bin/kiri-slint"),
        )?;
    }
    run(Command::new("dpkg-deb")
        .arg("--root-owner-group")
        .arg("--build")
        .arg(root)
        .arg(artifact))?;
    run(Command::new("dpkg-deb").arg("--info").arg(artifact))
}
fn windows(root: &Path, artifact: &Path) -> Result<()> {
    let script = root.join("setup.nsi");
    fs::write(
        &script,
        format!(
            r#"Unicode True
Name "Kiri Slint"
OutFile "{}"
RequestExecutionLevel user
InstallDir "$LOCALAPPDATA\Programs\Kiri Slint"
Page directory
Page instfiles
UninstPage uninstConfirm
UninstPage instfiles
Section
 SetOutPath "$INSTDIR"
 File /r "payload\*"
 WriteUninstaller "$INSTDIR\uninstall.exe"
 CreateShortcut "$SMPROGRAMS\Kiri Slint.lnk" "$INSTDIR\kiri-slint.exe" "--library"
 WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiriSlint" "DisplayName" "Kiri Slint"
 WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiriSlint" "DisplayVersion" "{VERSION}"
 WriteRegStr HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiriSlint" "UninstallString" '$\"$INSTDIR\uninstall.exe$\"'
SectionEnd
Section "Uninstall"
 Delete "$SMPROGRAMS\Kiri Slint.lnk"
 Delete "$INSTDIR\kiri-slint.exe"
 Delete "$INSTDIR\LICENSE"
 Delete "$INSTDIR\ocr-LICENSE"
 Delete "$INSTDIR\ocr-NOTICE.txt"
 Delete "$INSTDIR\models\PP-OCRv6_small_det.mnn"
 Delete "$INSTDIR\models\PP-OCRv6_small_rec.mnn"
 Delete "$INSTDIR\models\ppocr_keys_v6_small.txt"
 Delete "$INSTDIR\models\nbocr.exe"
 Delete "$INSTDIR\kiri-translate.exe"
 Delete "$INSTDIR\translate-NOTICE.txt"
 Delete "$INSTDIR\translate-LICENSE"
 RMDir /r "$INSTDIR\models\translate"
 RMDir "$INSTDIR\models"
 Delete "$INSTDIR\uninstall.exe"
 RMDir "$INSTDIR"
 DeleteRegKey HKCU "Software\Microsoft\Windows\CurrentVersion\Uninstall\KiriSlint"
SectionEnd
"#,
            artifact.file_name().unwrap().to_string_lossy()
        ),
    )?;
    run(Command::new("makensis").current_dir(root).arg("setup.nsi"))
}
pub fn package(offline: bool) -> Result<()> {
    let host = triple()?;
    let win = cfg!(windows);
    let mac = cfg!(target_os = "macos");
    prepare::run(host, offline)?;
    // Linux packages ship without local translation for now.
    let translation = if cfg!(target_os = "linux") {
        None
    } else {
        Some(translate::run(host, offline)?)
    };
    let dir = Path::new("target/packages");
    fs::create_dir_all(dir)?;
    let out = tempfile::Builder::new().prefix("local-").tempdir_in(dir)?;
    let ext = if mac {
        "dmg"
    } else if win {
        "exe"
    } else {
        "deb"
    };
    let artifact = out
        .path()
        .join(format!("Kiri-Slint-{VERSION}-{host}.{ext}"));
    if mac {
        let app = bundle::build(false)?;
        let image = out.path().join("image");
        fs::create_dir(&image)?;
        let app_in_image = image.join("Kiri Slint.app");
        fs::rename(&app, &app_in_image)?;
        fs::remove_dir(app.parent().unwrap())?;
        #[cfg(unix)]
        std::os::unix::fs::symlink("/Applications", image.join("Applications"))?;
        run(Command::new("hdiutil")
            .args([
                "create",
                "-quiet",
                "-format",
                "UDZO",
                "-volname",
                "Kiri Slint",
                "-srcfolder",
            ])
            .arg(&image)
            .arg(&artifact))?;
        run(Command::new("hdiutil").arg("verify").arg(&artifact))?;
        run(Command::new("codesign")
            .args(["--verify", "--deep", "--strict"])
            .arg(&app_in_image))?;
    } else {
        run(Command::new("cargo").args(["build", "--release", "--locked", "-p", "kiri-desktop"]))?;
        let bin = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| "target".into())
            .join(if win {
                "release/kiri-desktop.exe"
            } else {
                "release/kiri-desktop"
            });
        let payload = out.path().join(if win {
            "payload"
        } else {
            "root/opt/kiri-slint"
        });
        stage(
            &payload,
            &bin,
            &Path::new("target/ocr-runtime").join(host),
            translation.as_deref(),
            win,
        )?;
        if win {
            windows(out.path(), &artifact)?;
        } else {
            linux(&out.path().join("root"), &artifact)?;
        }
    }
    let mut f = fs::File::open(&artifact)?;
    let mut hash = Sha256::new();
    ensure!(std::io::copy(&mut f, &mut hash)? > 0, "Empty artifact");
    let digest = hash.finalize();
    fs::write(
        out.path().join("SHA256SUMS"),
        format!(
            "{digest:x}  {}\n",
            artifact.file_name().unwrap().to_string_lossy()
        ),
    )?;
    let _ = out.keep();
    println!("Local QA only: {}", artifact.display());
    Ok(())
}
#[test]
fn packaging_never_includes_unlisted_files() -> Result<()> {
    let dir = tempfile::tempdir()?;
    let base = dir.path();
    fs::create_dir(base.join("models"))?;
    for name in [
        "test-app",
        "LICENSE",
        "NOTICE.txt",
        "kiri-ocr-engine",
        "models/nbocr.exe",
        "models/private.txt",
    ] {
        fs::write(base.join(name), b"fixture")?;
    }
    for (file, _) in prepare::MODELS {
        fs::write(base.join("models").join(file), b"fixture")?;
    }
    for name in ["kiri-translate.exe", "translate-NOTICE.txt", "translate-LICENSE"] {
        fs::write(base.join(name), b"fixture")?;
    }
    for (file, _, _) in translate::MODELS {
        let path = base.join("models/translate").join(file);
        fs::create_dir_all(path.parent().unwrap())?;
        fs::write(path, b"fixture")?;
    }
    for win in [true, false] {
        let dest = base.join(if win { "win" } else { "linux" });
        stage(&dest, &base.join("test-app"), base, win.then_some(base), win)?;
        assert!(!dest.join("models/private.txt").exists());
        assert_eq!(dest.join("kiri-translate.exe").exists(), win);
        assert!(dest.join("models/translate/ja-en/vocab.spm").exists() == win);
        assert_eq!(dest.join("models/nbocr.exe").exists(), win);
        assert_eq!(dest.join("kiri-ocr-engine").exists(), !win);
    }
    Ok(())
}
