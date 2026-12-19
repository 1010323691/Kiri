use super::*;
pub(super) const MODELS: &[(&str, &str)] = &[
    (
        "PP-OCRv6_small_det.mnn",
        "2c6277abbbddb4c77a790f4650cdd7f8ab33512db38fac372ed5471538070619",
    ),
    (
        "PP-OCRv6_small_rec.mnn",
        "ed59cc294fe2d564bd64f929b5356b70abd0977f99e7e60e3b08cfeef4ef72be",
    ),
    (
        "ppocr_keys_v6_small.txt",
        "b5f2bfe2bdd9448429e3e82b51c789775d9b42f2403d082b00662eb77e401c5d",
    ),
];
const BUILDS: &[(&str, &str, &str)] = &[
    (
        "x86_64-pc-windows-msvc",
        "78fb6fe4a963fea9e2273c8fb6b8926cb8929ae4a10dd96dba8c549fabd6a8df",
        "11e8ca14a406f20cc1545b8c4e15a0117a45ea9b5224376407f9b7237102a527",
    ),
    (
        "aarch64-apple-darwin",
        "cf587aeb9ce7df44eb6d89d515d06ceef3ac5566dee81936f15d0e37b6c20744",
        "42c7c86a8a133c83f599ce1079fa710daf2902a88503420dc40ba1a59ecb1129",
    ),
    (
        "x86_64-apple-darwin",
        "a7f89f50897d8bfd00f020e205fb9c5265ac2807d146ca87e7898a67675cb4b0",
        "f5938ca888358e631c5eec1fb38af347567c55e4bcb5e36024c2ad84c8068abb",
    ),
    (
        "aarch64-unknown-linux-gnu",
        "555145384af2c004fdc2bde25226ccc60b03669e2f3f6b222605dfa882b2d7ea",
        "c5c63745f17a9025ade874095506bf3b6af82d8143e3de6b555739d41d51d08f",
    ),
    (
        "x86_64-unknown-linux-gnu",
        "5e34f9c4d076e2e7034f655836e1031ec99abe287ffd0d375fda35cdec10eabc",
        "966fab697dc5f4c3f79fc04aae77468ed12c6cc13a416ba1a67c491e193f8bdf",
    ),
];

fn valid(path: &Path, digest: &str) -> bool {
    fs::read(path).is_ok_and(|bytes| format!("{:x}", Sha256::digest(bytes)) == digest)
}
pub(super) fn download(url: &str, path: &Path) -> Result<()> {
    ensure!(
        Command::new("curl")
            .args([
                "--fail",
                "--silent",
                "--show-error",
                "--location",
                "--proto",
                "=https",
                "--proto-redir",
                "=https",
                "--retry",
                "3",
                "--max-time",
                "120",
                "--output"
            ])
            .arg(path)
            .arg(url)
            .status()?
            .success(),
        "download failed"
    );
    Ok(())
}
pub(super) fn install(
    path: &Path,
    legacy: &Path,
    digest: &str,
    offline: bool,
    create: impl FnOnce(&Path) -> Result<()>,
) -> Result<()> {
    if valid(path, digest) {
        return Ok(());
    }
    let dir = path.parent().unwrap();
    fs::create_dir_all(dir)?;
    let mut temp = tempfile::NamedTempFile::new_in(dir)?;
    if valid(legacy, digest) {
        std::io::copy(&mut fs::File::open(legacy)?, temp.as_file_mut())?;
    } else {
        ensure!(!offline, "no valid offline cache for {}", path.display());
        create(temp.path())?;
    }
    ensure!(
        valid(temp.path(), digest),
        "SHA-256 mismatch for {}",
        path.display()
    );
    temp.persist(path)?;
    Ok(())
}
pub fn run(target: &str, offline: bool) -> Result<()> {
    let &(_, archive, binary) = BUILDS
        .iter()
        .find(|b| b.0 == target)
        .context("unsupported OCR platform")?;
    let legacy = Path::new("src-tauri/target/ocr-runtime");
    let out = Path::new("target/ocr-runtime").join(target);
    for &(name, digest) in MODELS {
        install(
            &out.join("models").join(name),
            &legacy.join("models").join(name),
            digest,
            offline,
            |path| {
                download(
                    &format!(
                        "https://raw.githubusercontent.com/zibo-chen/ocr-rs/7368dfa292ab988e8431de4ec952f015bec40635/models/{name}"
                    ),
                    path,
                )
            },
        )?;
    }
    let win = target.contains("windows");
    let old = if win {
        "nbocr.exe".into()
    } else {
        format!("kiri-ocr-engine-{target}")
    };
    let engine = out.join(if win {
        "models/nbocr.exe"
    } else {
        "kiri-ocr-engine"
    });
    install(&engine, &legacy.join(old), binary, offline, |path| {
        let stem = format!("newbee_ocr_cli-{target}");
        let suffix = if win { "zip" } else { "tar.xz" };
        let file = tempfile::NamedTempFile::new_in(&out)?;
        download(
            &format!(
                "https://github.com/zibo-chen/newbee-ocr-cli/releases/download/v0.2.3/{stem}.{suffix}"
            ),
            file.path(),
        )?;
        ensure!(valid(file.path(), archive), "OCR archive SHA-256 mismatch");
        let member = if win {
            "nbocr.exe".into()
        } else {
            format!("{stem}/nbocr")
        };
        let (tool, flag) = if win && !cfg!(windows) {
            ("unzip", "-p")
        } else {
            ("tar", "-xOf")
        };
        ensure!(
            Command::new(tool)
                .arg(flag)
                .arg(file.path())
                .arg(member)
                .stdout(fs::File::create(path)?)
                .status()?
                .success(),
            "extraction failed"
        );
        Ok(())
    })?;
    #[cfg(unix)]
    if !win {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(engine, fs::Permissions::from_mode(0o755))?;
    }
    for name in ["LICENSE", "NOTICE.txt"] {
        fs::copy(Path::new("src-tauri/ocr").join(name), out.join(name))?;
    }
    println!("Verified 3 models and nbocr 0.2.3 for {target}");
    Ok(())
}
#[test]
fn corrupted_cache_cannot_replace_verified_output() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("existing");
    fs::write(&path, b"existing").unwrap();
    let missing = dir.path().join("missing");
    assert!(
        install(&path, &missing, "invalid", false, |p| Ok(fs::write(
            p,
            b"unverified"
        )?))
        .is_err()
    );
    assert_eq!(fs::read(path).unwrap(), b"existing");
}

#[test]
fn known_good_offline_file_repairs_corrupted_cache() {
    let dir = tempfile::tempdir().unwrap();
    let dest = dir.path().join("cached");
    let legacy = dir.path().join("legacy");
    fs::write(&dest, b"damaged").unwrap();
    fs::write(&legacy, b"verified").unwrap();
    let digest = format!("{:x}", Sha256::digest(b"verified"));
    install(&dest, &legacy, &digest, true, |_| {
        panic!("unexpected network")
    })
    .unwrap();
    assert_eq!(fs::read(dest).unwrap(), b"verified");
}
