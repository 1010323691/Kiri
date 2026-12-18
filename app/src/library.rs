use super::*;
use anyhow::{Context, Result, bail, ensure};
use kiri_core::core::{
    asset::{CaptureAsset, CaptureKind},
    library::{AssetLibrary, AssetTagEdit},
    library_location::{LibraryContext, migrate_library, target_root_for_container},
};
use slint::Model;
use std::{
    cell::Cell,
    path::{Path, PathBuf},
};
use uuid::Uuid;
#[cfg(target_os = "macos")]
pub(crate) mod mac;
mod rows;

thread_local! {
    static WINDOW:RefCell<Option<Library>>=const{RefCell::new(None)};
    static SEARCH:slint::Timer=Default::default();
    static RECOVERY:RefCell<Option<String>>=const{RefCell::new(None)};
    static EPOCH:Cell<u64>=const{Cell::new(0)};
}
pub fn send(task: impl FnOnce(&mut LibraryContext) -> Result<()> + Send + 'static) {
    if desktop(|d| {
        d.jobs
            .output
            .try_send(Output::Library(Box::new(task)))
            .is_err()
    }) {
        error("正在处理上一项操作，请重试".into());
    }
}
pub fn error(text: String) {
    // Do not write filenames, API responses, recognized text or credentials to disk.
    let dir = settings::directory();
    if !dir.as_os_str().is_empty() {
        std::thread::spawn(move || {
            use std::io::Write;
            let dir = dir.join("Diagnostics");
            if std::fs::create_dir_all(&dir).is_err() {
                return;
            }
            let path = dir.join("errors.log");
            if path.metadata().is_ok_and(|m| m.len() > 256 * 1024) {
                let _ = std::fs::rename(&path, dir.join("previous.log"));
            }
            if let Ok(mut f) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(path)
            {
                let _ = writeln!(
                    f,
                    "{} native operation failed",
                    std::time::SystemTime::now()
                        .duration_since(std::time::UNIX_EPOCH)
                        .unwrap_or_default()
                        .as_secs()
                );
            }
        });
    }
    if let Some(ui) = current().filter(|u| u.window().is_visible()) {
        ui.set_info(text.into());
    } else {
        RECOVERY.replace(Some(text.clone()));
        slint::Timer::single_shot(std::time::Duration::ZERO, move || {
            rfd::MessageDialog::new()
                .set_title("Kiri Slint")
                .set_description(text)
                .set_level(rfd::MessageLevel::Error)
                .show();
        });
    }
}
pub(super) fn current() -> Option<Library> {
    WINDOW.with_borrow(|w| w.as_ref().map(ComponentHandle::clone_strong))
}
pub fn refresh() {
    if let Some(ui) = current().filter(|u| u.window().is_visible()) {
        reload(&ui);
    }
}
pub fn open(overlay: &Overlay) {
    if let Some(ui) = current() {
        let _ = ui.show();
        ui.window().with_winit_window(|w| w.focus_window());
        reload(&ui);
        return;
    }
    let ui = match Library::new() {
        Ok(u) => u,
        Err(e) => {
            error(e.to_string());
            return;
        }
    };
    settings::populate(&ui);
    locale::init(ui.global::<Locale>());
    ui.set_can_video(true);
    ui.set_mac(cfg!(target_os = "macos"));
    let weak = ui.as_weak();
    let shot = overlay.as_weak();
    ui.on_action(move |key| {
        let ui = weak.unwrap();
        if key == "capture" {
            if !movie::can_leave() {
                return;
            }
            let _ = ui.hide();
            movie::close();
            ui.set_uid("".into());
            let shot = shot.clone();
            slint::Timer::single_shot(std::time::Duration::from_millis(45), move || {
                shot.unwrap().invoke_start()
            });
            return;
        }
        if let Err(e) = action(&ui, &key) {
            ui.set_info(e.to_string().into());
        }
    });
    let weak = ui.as_weak();
    ui.on_toggle_row({
        let weak = weak.clone();
        move |idx| rows::toggle(&weak.unwrap(), idx as usize)
    });
    ui.on_select_asset(move |id| {
        let ui = weak.unwrap();
        if ui.get_uid() != id {
            select(&ui, id.to_string());
        }
    });
    let weak = ui.as_weak();
    let drag = ui.as_weak();
    ui.on_reorder(move |i, x| movie::reorder(&drag.unwrap(), i, x));
    ui.on_seek(move |t, exact| movie::seek(&weak.unwrap(), t, exact));
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        let ui = weak.unwrap();
        if !movie::can_leave() {
            return slint::CloseRequestResponse::KeepWindowShown;
        }
        movie::close();
        ui.set_picture(Default::default());
        ui.set_uid("".into());
        ui.set_movie(false);
        rows::reset(&ui);
        ui.set_rows(Default::default());
        ui.set_note("".into());
        slint::CloseRequestResponse::HideWindow
    });
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        if let slint::winit_030::winit::event::WindowEvent::DroppedFile(path) = event {
            let p = path.clone();
            let _ = weak.upgrade_in_event_loop(move |_| import(vec![p]));
        }
        slint::winit_030::EventResult::Propagate
    });
    if let Err(e) = ui.show() {
        error(e.to_string());
        return;
    }
    WINDOW.with_borrow_mut(|slot| *slot = Some(ui.clone_strong()));
    reload(&ui);
}
fn filtered(lib: &AssetLibrary, query: &str, section: i32) -> Vec<CaptureAsset> {
    lib.search(query, section == 6)
        .into_iter()
        .filter(|a| match section {
            1 => a.is_favorite,
            2 => a.kind == CaptureKind::Image,
            3 => a.kind == CaptureKind::Video,
            4 => a.kind == CaptureKind::Gif,
            5 => a.ocr_text.is_some() || a.qr_text.is_some(),
            7 => a.is_favorite && a.qr_text.is_some(),
            _ => true,
        })
        .collect()
}
fn title(a: &CaptureAsset) -> String {
    a.title.clone().unwrap_or_else(|| a.filename.clone())
}
fn reload(ui: &Library) {
    movie::visibility(!ui.get_settings());
    let query = ui.get_query().to_string();
    let section = ui.get_section();
    let epoch = EPOCH.with(|e| {
        e.set(e.get() + 1);
        e.get()
    });
    let weak = ui.as_weak();
    ui.set_confirm_delete(false);
    send(move |ctx| {
        let root = ctx.root().display().to_string();
        let items = filtered(ctx.library()?, &query, section);
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if EPOCH.with(Cell::get) != epoch || !ui.window().is_visible() {
                return;
            }
            ui.set_location(root.clone().into());
            ui.set_info(RECOVERY.take().unwrap_or(root).into());
            let rows = items
                .iter()
                .map(|a| AssetRow {
                    picked: false,
                    thumb: Default::default(),
                    uid: a.id.to_string().into(),
                    name: title(a).into(),
                    detail: format!(
                        "{}   ·   {} × {}{}",
                        match a.kind {
                            CaptureKind::Image => "图片",
                            CaptureKind::Video => "视频",
                            CaptureKind::Gif => "GIF",
                        },
                        a.pixel_width,
                        a.pixel_height,
                        a.duration
                            .map(|v| format!("   ·   {v:.1} s"))
                            .unwrap_or_default()
                    )
                    .into(),
                    favorite: a.is_favorite,
                    movie: a.kind == CaptureKind::Video,
                })
                .collect::<Vec<_>>();
            rows::reset(&ui);
            ui.set_rows(slint::ModelRc::new(slint::VecModel::from(rows)));
            rows::schedule(&ui);
            if let Some(a) = items
                .iter()
                .find(|a| a.id.to_string() == ui.get_uid().as_str())
            {
                describe(&ui, a);
            } else {
                select(
                    &ui,
                    items.first().map(|a| a.id.to_string()).unwrap_or_default(),
                );
            }
        });
        Ok(())
    });
}
fn describe(ui: &Library, a: &CaptureAsset) {
    ui.set_recognized(a.ocr_text.is_some() || a.qr_text.is_some());
    ui.set_title_text(title(a).into());
    ui.set_note(
        a.ocr_text
            .clone()
            .or(a.qr_text.clone())
            .unwrap_or_else(|| a.tags.join("   ·   "))
            .into(),
    );
}
pub(super) fn select(ui: &Library, id: String) {
    if !movie::can_leave() {
        return;
    }
    movie::close();
    ui.set_uid(id.clone().into());
    ui.set_picture(Default::default());
    ui.set_missing(false);
    ui.set_movie(false);
    ui.set_note("".into());
    ui.set_field("".into());
    ui.set_confirm_delete(false);
    ui.set_title_text("".into());
    if id.is_empty() {
        return;
    }
    let weak = ui.as_weak();
    send(move |ctx| {
        let key = Uuid::parse_str(&id)?;
        let (lid, generation) = (ctx.expected_library_id(), ctx.expected_library_generation());
        let lib = ctx.library()?;
        let a = lib.asset_by_id(&key).context("素材不存在")?.clone();
        if lib.asset_availability(&key)? == kiri_core::core::library::AssetAvailability::Missing {
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if ui.get_uid() == id.as_str() {
                    describe(&ui, &a);
                    ui.set_missing(true);
                    ui.set_info("文件丢失，可重新定位".into());
                }
            });
            return Ok(());
        }
        let path = lib.readable_asset_url(&a)?;
        if a.kind == CaptureKind::Video && a.trashed_at.is_none() {
            let snapshot = lib.load_video_project(&key, lid, generation)?;
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if ui.get_uid() != id.as_str() {
                    return;
                }
                describe(&ui, &a);
                ui.set_movie(true);
                if let Err(e) = movie::open(&ui, path, a, snapshot) {
                    ui.set_info(e.to_string().into());
                }
            });
            return Ok(());
        }
        let img = if a.kind == CaptureKind::Video {
            None
        } else {
            let image = decode(&path)?;
            Some(
                if image.width() > 1700 || image.height() > 1200 {
                    image.thumbnail(1700, 1200)
                } else {
                    image
                }
                .into_rgba8(),
            )
        };
        let _ = weak.upgrade_in_event_loop(move |ui| {
            if ui.get_uid() != id.as_str() {
                return;
            }
            describe(&ui, &a);
            if let Some(img) = img {
                ui.set_picture(slint::Image::from_rgba8(
                    slint::SharedPixelBuffer::clone_from_slice(
                        img.as_raw(),
                        img.width(),
                        img.height(),
                    ),
                ));
            }
        });
        Ok(())
    });
}
fn decode(path: &Path) -> Result<image::DynamicImage> {
    let (w, h) = image::image_dimensions(path)?;
    ensure!(
        u64::from(w) * u64::from(h) <= 100_000_000,
        "图像尺寸超出限制"
    );
    Ok(image::open(path)?)
}
pub fn import_one(lib: &mut AssetLibrary, path: &Path) -> Result<CaptureAsset> {
    use kiri_desktop::media_import::{display_title, prepare};
    if path
        .extension()
        .is_some_and(|v| v.eq_ignore_ascii_case("gif"))
    {
        ensure!(
            path.metadata()?.len() <= 32 * 1024 * 1024,
            "GIF 超出导入上限"
        );
        let img = decode(path)?;
        ensure!(
            image::ImageReader::open(path)?
                .with_guessed_format()?
                .format()
                == Some(image::ImageFormat::Gif),
            "GIF 格式错误"
        );
        return Ok(lib.import_file_with_title(
            path,
            CaptureKind::Gif,
            "gif",
            img.width().into(),
            img.height().into(),
            None,
            None,
            display_title(path),
        )?);
    }
    let media = prepare(path)?;
    Ok(lib.import_file_with_title(
        &media.file,
        media.kind,
        media.extension,
        media.width,
        media.height,
        media.duration,
        None,
        display_title(path),
    )?)
}
fn import(files: Vec<PathBuf>) {
    send(move |ctx| {
        let lib = ctx.library_mut()?;
        let mut errors = vec![];
        for file in files {
            if let Err(e) = import_one(lib, &file) {
                errors.push(e.to_string());
            }
        }
        let _ = slint::invoke_from_event_loop(move || {
            refresh();
            if !errors.is_empty() {
                error(format!("{} 个文件导入失败 · {}", errors.len(), errors[0]));
            }
        });
        Ok(())
    });
}
fn startup(ui: &Library, change: Option<bool>) -> Result<()> {
    use kiri_desktop::startup::native;
    if std::env::var_os("KIRI_DEV_LIBRARY").is_some() {
        return Ok(());
    }
    let state = match change {
        Some(value) => native::set(value),
        None => native::get(),
    }
    .map_err(anyhow::Error::msg)?;
    ui.set_login_ready(state.supported);
    ui.set_login_enabled(state.enabled);
    ui.set_login_pending(state.requires_approval);
    Ok(())
}
fn action(ui: &Library, key: &str) -> Result<()> {
    #[cfg(target_os = "macos")]
    if key.starts_with("mac-") {
        return mac::action(ui, key);
    }
    if key == "thumbnails" {
        rows::schedule(ui);
        return Ok(());
    }
    if key.starts_with("batch-") {
        return rows::batch(ui, key);
    }
    match key {
        "history" => {
            let id = Uuid::parse_str(&ui.get_uid())?;
            send(move |ctx| {
                let a = ctx
                    .library()?
                    .asset_by_id(&id)
                    .context("素材不存在")?
                    .clone();
                let path = ctx.library()?.readable_asset_url(&a)?;
                recognition::asset(&a, &path, a.qr_text.is_some())?;
                Ok(())
            });
            return Ok(());
        }
        "photo" => {
            photo::open(Uuid::parse_str(&ui.get_uid())?);
            return Ok(());
        }
        "recover" => {
            session::recover()?;
            return Ok(());
        }
        "reload" => {
            reload(ui);
            return Ok(());
        }
        "search" => {
            SEARCH.with(|t| {
                t.start(
                    slint::TimerMode::SingleShot,
                    std::time::Duration::from_millis(160),
                    refresh,
                )
            });
            return Ok(());
        }
        "login" => return startup(ui, Some(!ui.get_login_enabled())),
        "login-approval" => {
            return kiri_desktop::startup::native::open_settings().map_err(anyhow::Error::msg);
        }
        "settings" => {
            if ui.get_settings() {
                settings::populate(ui);
                startup(ui, None)?;
            }
            movie::visibility(!ui.get_settings());
            return Ok(());
        }
        "apply" => {
            settings::apply(ui)?;
            ui.set_info("设置已保存".into());
            ui.set_settings(false);
            movie::visibility(true);
            return Ok(());
        }
        "import" => {
            if let Some(files) = rfd::FileDialog::new()
                .add_filter(
                    "图片和视频",
                    &["png", "jpg", "jpeg", "webp", "gif", "mov", "mp4"],
                )
                .pick_files()
            {
                import(files);
            }
            return Ok(());
        }
        "migrate" => {
            ensure!(
                !session::active() && !ui.get_busy() && !photo::is_open(),
                "请先关闭编辑器或结束录制及导出"
            );
            if !movie::can_leave() {
                return Ok(());
            }
            if let Some(dir) = rfd::FileDialog::new().pick_folder() {
                movie::close();
                ui.set_uid("".into());
                ui.set_info("正在迁移素材库…".into());
                send(move |ctx| {
                    let root = target_root_for_container(&dir)?;
                    let source = ctx.begin_migration()?;
                    if let Err(e) = migrate_library(&source, &root, false)
                        .and_then(|p| ctx.activate_prepared(p))
                    {
                        ctx.cancel_migration();
                        return Err(e.into());
                    }
                    let _ = slint::invoke_from_event_loop(refresh);
                    Ok(())
                });
            }
            return Ok(());
        }
        "copy" | "pin" | "tag" | "untag" | "rename" | "trash" | "favorite" | "delete"
        | "save-as" => {}
        _ => return movie::action(ui, key),
    }
    let id = Uuid::parse_str(&ui.get_uid())?;
    if matches!(key, "trash" | "delete") {
        if !movie::can_leave() {
            return Ok(());
        }
        movie::close();
        ui.set_uid("".into());
    }
    let destination = if key == "save-as" {
        rfd::FileDialog::new()
            .set_file_name(ui.get_title_text().as_str())
            .save_file()
    } else {
        None
    };
    let input = ui.get_field().trim().to_string();
    let op = key.to_owned();
    send(move |ctx| {
        let lib = ctx.library_mut()?;
        let a = lib.asset_by_id(&id).context("素材不存在")?.clone();
        match op.as_str() {
            "favorite" => lib.set_favorite(!a.is_favorite, &id)?,
            "rename" => {
                ensure!(!input.is_empty(), "请输入新名称");
                lib.rename_file(Some(input), &id)?;
            }
            "tag" | "untag" => {
                lib.edit_asset_tag(
                    &id,
                    if op == "tag" {
                        AssetTagEdit::Add { tag: input }
                    } else {
                        AssetTagEdit::Remove { tag: input }
                    },
                )?;
            }
            "trash" if a.trashed_at.is_some() => lib.restore(&id)?,
            "trash" => lib.move_to_trash(&id)?,
            "delete" if a.trashed_at.is_some() => lib.permanently_delete(&id)?,
            "save-as" => {
                if let Some(dest) = destination {
                    let mut temp =
                        tempfile::NamedTempFile::new_in(dest.parent().context("无效目标路径")?)?;
                    std::io::copy(
                        &mut std::fs::File::open(lib.readable_asset_url(&a)?)?,
                        temp.as_file_mut(),
                    )?;
                    temp.persist_noclobber(dest)?;
                }
                return Ok(());
            }
            "pin" | "copy" => {
                let data = decode(&lib.readable_asset_url(&a)?)?.to_rgba8();
                let _ = slint::invoke_from_event_loop(move || {
                    if op == "pin" {
                        if let Err(e) = pin::show(data) {
                            error(e.to_string());
                        }
                    } else if desktop(|d| {
                        d.jobs
                            .output
                            .try_send(Output::Clipboard(Arc::new(data)))
                            .is_err()
                    }) {
                        error("剪贴板忙".into());
                    }
                });
                return Ok(());
            }
            _ => bail!("操作不可用"),
        }
        let _ = slint::invoke_from_event_loop(refresh);
        Ok(())
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn import_search_favorite_trash_restore() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path().join("assets");
        let mut lib = AssetLibrary::open(root.clone()).unwrap();
        let source = temp.path().join("截图示例.png");
        image::RgbaImage::new(48, 32).save(&source).unwrap();
        let asset = import_one(&mut lib, &source).unwrap();
        assert_eq!(filtered(&lib, "截图", 2).len(), 1);
        lib.set_favorite(true, &asset.id).unwrap();
        lib.edit_asset_tag(
            &asset.id,
            AssetTagEdit::Add {
                tag: "标签测试".into(),
            },
        )
        .unwrap();
        assert_eq!(filtered(&lib, "标签测试", 1).len(), 1);
        lib.move_to_trash(&asset.id).unwrap();
        assert_eq!(filtered(&lib, "", 6).len(), 1);
        assert!(filtered(&lib, "", 0).is_empty());
        lib.restore(&asset.id).unwrap();
        drop(lib);
        assert_eq!(
            AssetLibrary::open_existing(root).unwrap().all_assets(false)[0].id,
            asset.id
        );
    }
}
