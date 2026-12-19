use super::*;
use kiri_core::core::{
    library::{AssetAvailability, replacement_file_proof},
    library_location::prepare_existing_location,
};
// Library actions named `mac-*` by the UI. Most of them (folders, links,
// trash, paste, missing files) work on every platform; only the system calls
// below differ.
#[cfg(target_os = "macos")]
use std::ffi::{CString, c_char};
use std::process::Command;
#[cfg(target_os = "macos")]
unsafe extern "C" {
    fn kiri_copy_file(path: *const c_char) -> bool;
    fn CGRequestScreenCaptureAccess() -> bool;
    fn CGPreflightScreenCaptureAccess() -> bool;
    fn kiri_dock(show: bool);
    fn kiri_locale() -> *const c_char;
    fn kiri_record_supported() -> bool;
}
#[cfg(target_os = "macos")]
pub fn dock(show: bool) {
    unsafe { kiri_dock(show) }
}
/// Put the file itself (not its pixels) on the clipboard, as Finder or
/// Explorer would when copying it.
fn copy_file(path: &Path) -> Result<()> {
    #[cfg(target_os = "macos")]
    {
        let path = CString::new(path.as_os_str().as_encoded_bytes())?;
        ensure!(unsafe { kiri_copy_file(path.as_ptr()) }, "复制文件失败");
        Ok(())
    }
    #[cfg(not(target_os = "macos"))]
    {
        arboard::Clipboard::new()?
            .set()
            .file_list(&[shell_path(path)])
            .context("复制文件失败")
    }
}
/// The path as the Windows shell accepts it. A relocated library has a
/// canonical root, spelled `\\?\C:\…` or `\\?\UNC\server\…`, which Explorer
/// and clipboard file drops do not understand.
#[cfg(not(target_os = "macos"))]
fn shell_path(path: &Path) -> std::path::PathBuf {
    #[cfg(windows)]
    {
        let text = path.to_string_lossy();
        if let Some(rest) = text.strip_prefix(r"\\?\UNC\") {
            return format!(r"\\{rest}").into();
        }
        if let Some(rest) = text.strip_prefix(r"\\?\") {
            return rest.into();
        }
    }
    path.to_path_buf()
}
/// Video width, height and duration of a replacement file.
fn probe_video(file: &Path) -> Result<(i64, i64, Option<f64>)> {
    #[cfg(target_os = "macos")]
    return kiri_desktop::macos_media::probe_media(file);
    #[cfg(not(target_os = "macos"))]
    {
        let media = kiri_desktop::media_import::prepare(file)?;
        Ok((media.width, media.height, media.duration))
    }
}
fn confirm(message: &str) -> bool {
    crate::feedback::dialog()
        .set_title("Kiri Slint")
        .set_description(message)
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}
#[cfg(target_os = "macos")]
fn open(path: &Path, reveal: bool) -> Result<()> {
    let mut cmd = Command::new("/usr/bin/open");
    if reveal {
        cmd.arg("-R");
    }
    ensure!(cmd.arg(path).status()?.success(), "无法打开目标");
    Ok(())
}
#[cfg(windows)]
fn open(path: &Path, reveal: bool) -> Result<()> {
    use std::os::windows::process::CommandExt;
    let shown = shell_path(path);
    let mut cmd = Command::new("explorer.exe");
    if reveal {
        // `/select,` must reach Explorer unquoted, with the path quoted.
        cmd.raw_arg(format!("/select,\"{}\"", shown.display()));
    } else {
        cmd.arg(&shown);
    }
    // Explorer exits with 1 even when it opened the target.
    cmd.spawn().context("无法打开目标")?;
    Ok(())
}
#[cfg(target_os = "linux")]
fn open(path: &Path, reveal: bool) -> Result<()> {
    let target = if reveal {
        path.parent().unwrap_or(path)
    } else {
        path
    };
    Command::new("xdg-open")
        .arg(target)
        .spawn()
        .context("无法打开目标")?;
    Ok(())
}
fn restore(lib: &mut AssetLibrary, id: Uuid, file: &Path) -> Result<()> {
    let a = lib.asset_by_id(&id).context("找不到素材")?.clone();
    let proof = replacement_file_proof(file, &a)?;
    let (w, h, d) = if a.kind == CaptureKind::Video {
        probe_video(file)?
    } else {
        let fmt = image::ImageReader::open(file)?
            .with_guessed_format()?
            .format();
        ensure!(
            fmt == Some(if a.kind == CaptureKind::Gif {
                image::ImageFormat::Gif
            } else {
                image::ImageFormat::Png
            }),
            "文件类型不匹配"
        );
        let img = decode(file)?;
        (img.width() as _, img.height() as _, a.duration)
    };
    ensure!(
        (a.pixel_width <= 0 || a.pixel_width == w)
            && (a.pixel_height <= 0 || a.pixel_height == h)
            && a.duration
                .is_none_or(|old| d.is_some_and(|new| (new - old).abs() <= 0.25)),
        "替代文件尺寸或时长不符"
    );
    lib.restore_missing_asset(&id, file, &proof)?;
    Ok(())
}
#[cfg(target_os = "macos")]
pub fn capabilities() -> String {
    let language = unsafe { std::ffi::CStr::from_ptr(kiri_locale()) }.to_string_lossy();
    format!(
        "Kiri Slint 1.7.1 · macOS {} · {} · 屏幕权限 {} · 原生录制 {} · 非便携版",
        std::env::consts::ARCH,
        language,
        unsafe { CGPreflightScreenCaptureAccess() },
        unsafe { kiri_record_supported() }
    )
}
#[cfg(not(target_os = "macos"))]
pub fn capabilities() -> String {
    format!(
        "Kiri Slint 1.7.1 · {} {} · {} · 非便携版",
        if cfg!(windows) { "Windows" } else { "Linux" },
        std::env::consts::ARCH,
        locale::code(locale::current()),
    )
}
pub fn action(ui: &Library, key: &str) -> Result<()> {
    let op = key.strip_prefix("mac-").unwrap_or_default().to_string();
    let picked = ui.get_uid().to_string();
    let base = ui.get_location().to_string();
    let mut question = None;
    let mut ids = vec![];
    let mut file = None;
    match op.as_str() {
        "ocr" => return recognition::start_asset(Uuid::parse_str(&picked)?, false),
        "project" | "releases" => {
            webbrowser::open(if op == "project" {
                "https://github.com/1010323691/Kiri"
            } else {
                "https://github.com/1010323691/Kiri/releases"
            })?;
            return Ok(());
        }
        "authorize" => {
            #[cfg(target_os = "macos")]
            if !unsafe { CGRequestScreenCaptureAccess() } {
                webbrowser::open(
                    "x-apple.systempreferences:com.apple.preference.security?Privacy_ScreenCapture",
                )?;
            }
            ui.set_info(capabilities().into());
            return Ok(());
        }
        "support" => {
            #[cfg(target_os = "macos")]
            let text = {
                use kiri_desktop::support_info::{DisplayInfo, report};
                let displays = ui.window().with_winit_window(|w| {
                    w.available_monitors()
                        .map(|m| DisplayInfo {
                            width: m.size().width,
                            height: m.size().height,
                            scale: m.scale_factor(),
                        })
                        .collect::<Vec<_>>()
                });
                format!(
                    "{}\n{}",
                    capabilities(),
                    report(
                        "1.7.1",
                        locale::code(locale::current()),
                        displays.as_deref()
                    )
                )
            };
            #[cfg(not(target_os = "macos"))]
            let text = {
                let displays = ui
                    .window()
                    .with_winit_window(|w| {
                        w.available_monitors()
                            .map(|m| {
                                format!(
                                    "{}×{} @{:.0}%",
                                    m.size().width,
                                    m.size().height,
                                    m.scale_factor() * 100.
                                )
                            })
                            .collect::<Vec<_>>()
                            .join(", ")
                    })
                    .unwrap_or_default();
                format!("{}\n显示器: {displays}", capabilities())
            };
            ui.set_info(text.clone().into());
            desktop(|d| d.jobs.output.try_send(Output::Text(text)))
                .map_err(|_| anyhow::anyhow!("剪贴板忙"))?;
            return Ok(());
        }
        "settings-dir" => return open(&settings::directory(), false),
        "temp-dir" => return open(&std::env::temp_dir(), false),
        "logs" => {
            let dir = settings::directory().join("Diagnostics");
            std::fs::create_dir_all(&dir)?;
            std::fs::write(dir.join("environment.txt"), capabilities())?;
            return open(&dir, false);
        }
        "retry-keys" | "reset-keys" => return settings::retry(ui, op == "reset-keys"),
        "jobs" => {
            let summary = session::status();
            ui.set_info(summary.clone().into());
            crate::feedback::dialog()
                .set_title("Kiri Slint · 录制任务")
                .set_description(summary)
                .show();
            return Ok(());
        }
        "locate" | "default" | "retry" => {
            if session::active() || exporting() || photo::is_open() {
                bail!("请先结束录制、导出或图片编辑")
            }
            if !movie::can_leave() {
                return Ok(());
            }
            if op == "locate" {
                file = rfd::FileDialog::new().pick_folder();
                if file.is_none() {
                    return Ok(());
                }
            }
            if op == "default" && !confirm("将当前素材库迁移回默认目录？") {
                return Ok(());
            }
            if !close_view() {
                return Ok(());
            }
            ui.set_uid("".into());
        }
        "restore" => {
            file = rfd::FileDialog::new().pick_file();
            if file.is_none() {
                return Ok(());
            }
        }
        "forget" => question = Some(("移除记录", "只移除丢失文件的索引记录？".to_owned(), "移除")),
        "purge" | "empty" => {
            ensure!(ui.get_section() == 6, "请先打开回收站");
            ids = ui
                .get_rows()
                .iter()
                .filter(|a| op == "empty" || a.picked)
                .map(|a| Uuid::parse_str(&a.uid))
                .collect::<Result<Vec<_>, _>>()?;
            ensure!(!ids.is_empty(), "未选择素材");
            if op == "empty" {
                ensure!(ui.get_query().trim().is_empty(), "请先清空搜索条件");
            }
            question = Some((
                if op == "empty" {
                    "清空回收站"
                } else {
                    "永久删除"
                },
                format!("永久删除回收站中的 {} 项？此操作无法撤销。", ids.len()),
                "永久删除",
            ));
        }
        _ => {}
    }
    let submit = move || {
        send(move |ctx| {
            if !base.is_empty() {
                ensure!(ctx.root().display().to_string() == base, "素材库已切换")
            }
            match op.as_str() {
                "folder" => return open(ctx.root(), false),
                "retry" => ctx.retry()?,
                "locate" => {
                    let path = file.unwrap();
                    if ctx.root_matches(&path) {
                        ctx.retry()?
                    } else {
                        ctx.begin_locating()?;
                        if let Err(err) = prepare_existing_location(
                            &path,
                            ctx.expected_library_id(),
                            ctx.expected_library_generation(),
                            ctx.root(),
                        )
                        .and_then(|p| ctx.activate_prepared(p))
                        {
                            ctx.cancel_locating();
                            return Err(err.into());
                        }
                    }
                }
                "default" => {
                    if ctx.is_default() {
                        ctx.retry()?
                    } else {
                        let target = ctx.default_root().to_owned();
                        let src = ctx.begin_migration()?;
                        if let Err(err) = migrate_library(&src, &target, true)
                            .and_then(|p| ctx.activate_prepared(p))
                        {
                            ctx.cancel_migration();
                            return Err(err.into());
                        }
                    }
                }
                _ => {
                    let lib = ctx.library_mut()?;
                    match op.as_str() {
                        "paste" => {
                            let img = arboard::Clipboard::new()?.get_image()?;
                            ensure!(img.width.saturating_mul(img.height) <= 33554432, "图像过大");
                            let data = image::RgbaImage::from_raw(
                                img.width as _,
                                img.height as _,
                                img.bytes.into_owned(),
                            )
                            .context("剪贴板图像无效")?;
                            lib.import_data(
                                &render::png(&data)?,
                                CaptureKind::Image,
                                "png",
                                img.width as _,
                                img.height as _,
                                None,
                                None,
                                None,
                            )?;
                        }
                        "purge" | "empty" => {
                            ensure!(
                                ids.iter().all(|id| lib
                                    .asset_by_id(id)
                                    .is_some_and(|a| a.trashed_at.is_some())),
                                "回收站已变化"
                            );
                            lib.batch_permanently_delete(&ids)?;
                        }
                        _ => {
                            let id = Uuid::parse_str(&picked)?;
                            match op.as_str() {
                                "restore" => restore(lib, id, &file.unwrap())?,
                                "forget" => {
                                    ensure!(
                                        lib.asset_availability(&id)? == AssetAvailability::Missing,
                                        "文件仍存在"
                                    );
                                    lib.remove_missing_asset(&id)?;
                                }
                                _ => {
                                    let asset = lib.asset_by_id(&id).context("素材不存在")?;
                                    let path = lib.readable_asset_url(asset)?;
                                    match op.as_str() {
                                        "file" => return copy_file(&path),
                                        "reveal" | "open" => return open(&path, op == "reveal"),
                                        "qr" => {
                                            return recognition::asset(asset, &path, true);
                                        }
                                        _ => bail!("未知操作"),
                                    }
                                }
                            }
                        }
                    }
                }
            }
            let _ = slint::invoke_from_event_loop(move || {
                if let Some(u) = current() {
                    if matches!(
                        op.as_str(),
                        "locate" | "default" | "retry" | "forget" | "restore"
                    ) {
                        u.set_uid("".into());
                    }
                    reload(&u);
                }
            });
            Ok(())
        })
    };
    if let Some((title, msg, accept)) = question {
        feedback::confirm(title, &msg, accept, submit)?
    } else {
        submit()
    }
    Ok(())
}

#[test]
fn restore_checks_dimensions_and_missing_state() -> Result<()> {
    let temp = tempfile::tempdir()?;
    let mut lib = AssetLibrary::open(temp.path().join("lib"))?;
    let src = temp.path().join("original.png");
    image::RgbaImage::new(48, 32).save(&src)?;
    let asset = import_one(&mut lib, &src)?;
    let path = lib.readable_asset_url(&asset)?;
    std::fs::remove_file(&path)?;
    let bad = temp.path().join("other.png");
    image::RgbaImage::new(32, 48).save(&bad)?;
    assert!(restore(&mut lib, asset.id, &bad).is_err());
    assert!(!path.exists());
    restore(&mut lib, asset.id, &src)?;
    assert_eq!(std::fs::read(path)?, std::fs::read(src)?);
    Ok(())
}
#[cfg(all(test, windows))]
mod tests {
    use super::shell_path;
    use std::path::Path;
    #[test]
    fn shell_path_drops_verbatim_prefixes() {
        assert_eq!(shell_path(Path::new(r"\\?\C:\Lib\a.png")), Path::new(r"C:\Lib\a.png"));
        assert_eq!(
            shell_path(Path::new(r"\\?\UNC\nas\share\a.png")),
            Path::new(r"\\nas\share\a.png")
        );
        assert_eq!(shell_path(Path::new(r"C:\Lib\a.png")), Path::new(r"C:\Lib\a.png"));
    }
}
