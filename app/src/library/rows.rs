use super::*;
use kiri_core::core::library::AssetTagAction;
use std::sync::atomic::{AtomicU64, Ordering};
static GENERATION: AtomicU64 = AtomicU64::new(0);
static DECODER: std::sync::Mutex<()> = std::sync::Mutex::new(());
thread_local! {
static DEBOUNCE:slint::Timer=Default::default();
static VISIBLE:RefCell<std::ops::Range<usize>>=const{RefCell::new(0..0)};
}
pub fn reset(ui: &Library) {
    ui.set_picked_count(0);
    GENERATION.fetch_add(1, Ordering::Relaxed);
    DEBOUNCE.with(|t| t.stop());
    VISIBLE.replace(0..0);
}
pub fn toggle(ui: &Library, i: usize) {
    let rows = ui.get_rows();
    if let Some(mut row) = rows.row_data(i) {
        row.picked = !row.picked;
        ui.set_picked_count(ui.get_picked_count() + if row.picked { 1 } else { -1 });
        rows.set_row_data(i, row);
    }
}
pub fn schedule(ui: &Library) {
    let generation = GENERATION.fetch_add(1, Ordering::Relaxed) + 1;
    let weak = ui.as_weak();
    DEBOUNCE.with(|timer| {
        timer.start(
            slint::TimerMode::SingleShot,
            std::time::Duration::from_millis(110),
            move || {
                let Some(ui) = weak.upgrade().filter(|ui| ui.window().is_visible()) else {
                    return;
                };
                let rows = ui.get_rows();
                let first = ui.get_first_visible().max(0) as usize;
                let cols = ui.get_columns().max(1) as usize;
                let count = (ui.window().size().height as f32
                    / ui.window().scale_factor()
                    / ui.get_pitch().max(1.))
                .ceil() as usize;
                let range =
                    first.saturating_sub(cols)..(first + (count + 2) * cols).min(rows.row_count());
                for i in VISIBLE.replace(range.clone()) {
                    if !range.contains(&i)
                        && let Some(mut r) = rows.row_data(i)
                    {
                        r.thumb = Default::default();
                        rows.set_row_data(i, r);
                    }
                }
                let ids = range
                    .filter_map(|i| {
                        let r = rows.row_data(i)?;
                        if r.thumb.size().width > 0 {
                            return None;
                        }
                        Some((i, Uuid::parse_str(&r.uid).ok()?))
                    })
                    .collect::<Vec<_>>();
                if ids.is_empty() {
                    return;
                }
                let weak = ui.as_weak();
                send(move |ctx| {
                    let lib = ctx.library()?;
                    let paths = ids
                        .into_iter()
                        .filter_map(|(i, id)| {
                            let a = lib.asset_by_id(&id)?;
                            Some((
                                i,
                                id,
                                lib.readable_asset_url(a).ok()?,
                                a.kind == CaptureKind::Video,
                            ))
                        })
                        .collect::<Vec<_>>();
                    std::thread::spawn(move || {
                        for (i, id, path, video) in paths {
                            let Ok(guard) = DECODER.lock() else { return };
                            if GENERATION.load(Ordering::Relaxed) != generation {
                                return;
                            }
                            let result = thumbnail(&path, video);
                            drop(guard);
                            let Ok(img) = result else { continue };
                            let data =
                                slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                                    img.as_raw(),
                                    img.width(),
                                    img.height(),
                                );
                            if weak
                                .upgrade_in_event_loop(move |ui| {
                                    if GENERATION.load(Ordering::Relaxed) != generation {
                                        return;
                                    }
                                    let rows = ui.get_rows();
                                    if let Some(mut row) = rows.row_data(i)
                                        && row.uid == id.to_string().as_str()
                                    {
                                        row.thumb = slint::Image::from_rgba8(data);
                                        rows.set_row_data(i, row);
                                    }
                                })
                                .is_err()
                            {
                                return;
                            }
                        }
                    });
                    Ok(())
                });
            },
        )
    });
}
fn thumbnail(path: &Path, video: bool) -> Result<image::RgbaImage> {
    if video {
        #[cfg(target_os = "macos")]
        return Ok(
            image::load_from_memory(&kiri_desktop::macos_media::video_first_frame_png(
                path, 512,
            )?)?
            .into_rgba8(),
        );
        #[cfg(windows)]
        return Ok(
            image::load_from_memory(&kiri_desktop::gif::video_first_frame(path, 512)?)?
                .into_rgba8(),
        );
        #[cfg(target_os = "linux")]
        return Ok(
            image::load_from_memory(&kiri_desktop::linux_media::video_first_frame_png(
                path, 512,
            )?)?
            .into_rgba8(),
        );
    }
    let (w, h) = image::image_dimensions(path)?;
    ensure!(w as u64 * h as u64 <= 33554432, "缩略图尺寸超限");
    Ok(image::open(path)?.thumbnail(512, 308).into_rgba8())
}
pub fn batch(ui: &Library, key: &str) -> Result<()> {
    let rows = ui.get_rows();
    if matches!(key, "batch-all" | "batch-none") {
        let selected = key == "batch-all";
        for i in 0..rows.row_count() {
            if let Some(mut r) = rows.row_data(i) {
                r.picked = selected;
                rows.set_row_data(i, r);
            }
        }
        ui.set_picked_count(if selected { rows.row_count() as i32 } else { 0 });
        return Ok(());
    }
    let ids = rows
        .iter()
        .filter(|r| r.picked)
        .map(|r| Uuid::parse_str(&r.uid))
        .collect::<Result<Vec<_>, _>>()?;
    ensure!(!ids.is_empty(), "尚未选择素材");
    let trash = ui.get_section() == 6;
    let tag = ui.get_field().trim().to_owned();
    let key = key.to_owned();
    let location = ui.get_location().to_string();
    let destination = if key == "batch-export" {
        let Some(path) = rfd::FileDialog::new().pick_folder() else {
            return Ok(());
        };
        Some(path)
    } else {
        None
    };
    if key == "batch-trash"
        && viewer().is_some_and(|v| ids.iter().any(|id| id.to_string() == v.get_uid().as_str()))
        && !close_view()
    {
        return Ok(());
    }
    let weak = ui.as_weak();
    send(move |ctx| {
        ensure!(ctx.root().display().to_string() == location, "素材库已切换");
        let lib = ctx.library_mut()?;
        ensure!(
            ids.iter().all(|id| lib
                .asset_by_id(id)
                .is_some_and(|a| a.trashed_at.is_some() == trash)),
            "素材状态已变化，请刷新"
        );
        match key.as_str() {
            "batch-trash" if trash => lib.batch_restore(&ids)?,
            "batch-trash" => lib.batch_move_to_trash(&ids)?,
            "batch-star" | "batch-unstar" => lib.batch_set_favorite(key == "batch-star", &ids)?,
            "batch-add" | "batch-remove" => {
                lib.edit_asset_tags(
                    &ids,
                    &tag,
                    if key == "batch-add" {
                        AssetTagAction::Add
                    } else {
                        AssetTagAction::Remove
                    },
                    trash,
                )?;
            }
            "batch-export" => {
                let dir = destination.context("未选择导出位置")?;
                let (ok, skipped) = export(lib, &ids, &dir)?;
                let _ = weak.upgrade_in_event_loop(move |u| {
                    u.set_info(format!("已导出 {ok} 项，跳过 {skipped} 个同名文件").into())
                });
                return Ok(());
            }
            _ => bail!("未知批量命令"),
        }
        let _ = slint::invoke_from_event_loop(refresh);
        Ok(())
    });
    Ok(())
}
fn export(lib: &AssetLibrary, ids: &[Uuid], dir: &Path) -> Result<(usize, usize)> {
    let mut ok = 0;
    for id in ids {
        let asset = lib.asset_by_id(id).context("素材不存在")?;
        let path = lib.readable_asset_url(asset)?;
        let dest = dir.join(path.file_name().context("无效文件名")?);
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        std::io::copy(&mut std::fs::File::open(path)?, tmp.as_file_mut())?;
        match tmp.persist_noclobber(dest) {
            Ok(_) => ok += 1,
            Err(e) if e.error.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok((ok, ids.len() - ok))
}
#[test]
fn batch_export_never_overwrites() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut lib = AssetLibrary::open(tmp.path().join("lib"))?;
    let mut ids = vec![];
    for i in 0..2 {
        let f = tmp.path().join(format!("img{i}.png"));
        image::RgbaImage::new(128, 64).save(&f)?;
        assert_eq!(thumbnail(&f, false)?.dimensions(), (512, 256));
        ids.push(import_one(&mut lib, &f)?.id);
    }
    let dir = tmp.path().join("out");
    std::fs::create_dir(&dir)?;
    assert_eq!(export(&lib, &ids, &dir)?, (2, 0));
    assert_eq!(export(&lib, &ids, &dir)?, (0, 2));
    Ok(())
}

// The band and the tile origins are both relative to Flickable content.
pub fn band(ui: &Library, x: f32, y: f32, end_x: f32, end_y: f32, stride: f32) {
    if (x - end_x).hypot(y - end_y) < 5. || stride <= 16. {
        return;
    }
    let pitch = ui.get_pitch();
    let rows = ui.get_rows();
    let start = ui.invoke_locate_row(y.min(end_y)) as usize;
    for i in start..rows.row_count() {
        let Some(row) = rows.row_data(i) else { break };
        let left = 24. + row.column as f32 * stride;
        let top = row.top;
        if top > y.max(end_y) {
            break;
        }
        if left <= x.max(end_x)
            && left + stride - 16. >= x.min(end_x)
            && top <= y.max(end_y)
            && top + pitch - 16. >= y.min(end_y)
            && rows.row_data(i).is_some_and(|r| !r.picked)
        {
            toggle(ui, i);
        }
    }
    if ui.get_picked_count() > 0 {
        ui.set_choosing(true);
    }
}
