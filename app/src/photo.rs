use super::*;
use anyhow::{Context, Result, ensure};
use kiri_core::core::{
    annotation::AnnotationDocument,
    asset::CaptureKind,
    library::{AssetLibrary, EditorAnnotationState},
};
use uuid::Uuid;

#[derive(Clone)]
struct Sheet {
    id: Uuid,
    revision: String,
    source: Arc<image::RgbaImage>,
    old: Option<Arc<AnnotationDocument>>,
    full: PxRect,
    edits: Vec<Edit>,
    scale: f32,
}
#[derive(Clone)]
enum Edit {
    Crop(PxRect),
    Draw(Mark),
}
impl Sheet {
    fn load(lib: &AssetLibrary, id: Uuid) -> Result<Self> {
        let asset = lib.asset_by_id(&id).context("素材不存在")?;
        ensure!(
            asset.trashed_at.is_none()
                && asset.ocr_text.is_none()
                && asset.kind == CaptureKind::Image
                && asset.filename.to_lowercase().ends_with(".png"),
            "仅支持未删除的 PNG 截图，识别记录只读"
        );
        ensure!(
            asset.pixel_width.saturating_mul(asset.pixel_height) <= 33554432,
            "当前图像超过编辑上限"
        );
        let snap = lib.load_editor_snapshot(&id)?;
        ensure!(
            snap.state != EditorAnnotationState::Invalid,
            "旧工程校验失败，已保留原件"
        );
        let old = snap
            .document
            .map(serde_json::from_value::<AnnotationDocument>)
            .transpose()?;
        let frame = if let Some(doc) = &old {
            ensure!(
                doc.canvas.width == asset.pixel_width as f64
                    && doc.canvas.height == asset.pixel_height as f64,
                "旧版画布比例不一致，已保留原件"
            );
            image::open(lib.readable_asset_url(asset)?)?
        } else {
            image::load_from_memory(&snap.source)?
        }
        .to_rgba8();
        ensure!(
            (frame.width() as i64, frame.height() as i64)
                == (asset.pixel_width, asset.pixel_height),
            "图像尺寸已改变"
        );
        let full = PxRect::new(0, 0, frame.width() as _, frame.height() as _);
        Ok(Self {
            id,
            revision: snap.revision_sha256,
            source: Arc::new(frame),
            old: old.map(Arc::new),
            full,
            edits: vec![],
            scale: 1.,
        })
    }
    fn rect(&self) -> PxRect {
        match self.edits.first() {
            Some(Edit::Crop(r)) => *r,
            _ => self.full,
        }
    }
    fn render(&self) -> Result<render::Export> {
        let r = self.rect();
        let marks = self
            .edits
            .iter()
            .filter_map(|e| match e {
                Edit::Draw(m) => Some(m.clone()),
                _ => None,
            })
            .collect::<Vec<_>>();
        let mut out = render::Export::crop(&self.source, r, &marks, self.scale)?;
        if let Some(old) = &self.old {
            ensure!(r == self.full, "已有标注，无法直接裁剪");
            let mut merged = (**old).clone();
            let mut used = std::collections::HashSet::new();
            for m in &old.marks {
                used.insert(
                    serde_json::to_value(m)?["id"]
                        .as_f64()
                        .context("标注缺少序号")? as u64,
                );
            }
            let mut id = 1;
            for m in &marks {
                while used.contains(&id) {
                    id += 1;
                }
                merged
                    .marks
                    .push(m.project(id as f64, r, (2. * self.scale).into()));
                id += 1;
            }
            merged.validate().map_err(anyhow::Error::msg)?;
            out.document = merged;
        }
        Ok(out)
    }
    fn save(&self, lib: &mut AssetLibrary) -> Result<()> {
        let out = self.render()?;
        let data = render::png(&out.rendered)?;
        let doc = out
            .document
            .has_marks()
            .then(|| serde_json::to_value(out.document))
            .transpose()?;
        let r = self.rect();
        if r != self.full {
            lib.save_editor_cropped_snapshot(
                &self.id,
                &self.revision,
                &data,
                &render::png(&out.source)?,
                (r.w.into(), r.h.into()),
                doc.as_ref(),
            )?;
        } else {
            lib.save_editor_snapshot(&self.id, &self.revision, &data, doc.as_ref())?;
        }
        Ok(())
    }
}
struct Model {
    sheet: Sheet,
    redo: Vec<Edit>,
    points: Vec<(i32, i32)>,
}
thread_local! {static CURRENT:RefCell<Option<(Photo,Model)>>=const{RefCell::new(None)};}
pub fn can_leave() -> bool {
    let state = CURRENT.with_borrow(|s| {
        s.as_ref()
            .map(|(u, m)| (u.get_busy(), !m.sheet.edits.is_empty()))
    });
    match state {
        Some((true, _)) => false,
        Some((_, true)) => {
            rfd::MessageDialog::new()
                .set_title("未保存的图片")
                .set_description("放弃当前修改？")
                .set_buttons(rfd::MessageButtons::YesNo)
                .show()
                == rfd::MessageDialogResult::Yes
        }
        _ => true,
    }
}
pub fn open(id: Uuid) {
    if CURRENT.with_borrow(|s| s.is_some()) {
        library::error("请先关闭已打开的图片编辑器".into());
        return;
    }
    library::send(move |ctx| {
        let sheet = Sheet::load(ctx.library()?, id)?;
        let _ = slint::invoke_from_event_loop(move || {
            if let Err(e) = show(sheet) {
                library::error(e.to_string());
            }
        });
        Ok(())
    });
}
fn show(mut sheet: Sheet) -> Result<()> {
    if CURRENT.with_borrow(|s| s.is_some()) {
        return Ok(());
    }
    let ui = Photo::new()?;
    let weak = ui.as_weak();
    ui.on_action(move |key| {
        let ui = weak.unwrap();
        if ui.get_busy() {
            return;
        }
        let sheet = CURRENT.with_borrow_mut(|slot| {
            let (_, m) = slot.as_mut()?;
            match key.as_str() {
                "undo" => m.redo.push(m.sheet.edits.pop()?),
                "redo" => m.sheet.edits.push(m.redo.pop()?),
                "save" if !m.sheet.edits.is_empty() => return Some(m.sheet.clone()),
                _ => return None,
            }
            if !m.sheet.edits.is_empty() {
                ui.set_tool(0);
            }
            Some(m.sheet.clone())
        });
        if let Some(sheet) = sheet {
            dispatch(&ui, sheet, key == "save");
        }
    });
    let weak = ui.as_weak();
    ui.on_draw(move |kind, x, y| {
        let ui = weak.unwrap();
        if ui.get_busy() {
            return;
        }
        let sheet = CURRENT.with_borrow_mut(|slot| {
            let (_, m) = slot.as_mut()?;
            let rect = m.sheet.rect();
            let point = (
                rect.x + (x.clamp(0., 1.) * rect.w as f32).round() as i32,
                rect.y + (y.clamp(0., 1.) * rect.h as f32).round() as i32,
            );
            if kind == 1 {
                m.points = vec![point];
                return None;
            }
            let start = *m.points.first()?;
            if m.points.last() != Some(&point) && m.points.len() < 100000 {
                m.points.push(point);
            }
            if kind != 2 {
                return None;
            }
            let points = std::mem::take(&mut m.points);
            let r = PxRect::from_corners(start, point);
            if ui.get_tool() == 7 {
                if !ui.get_can_crop() || r.is_empty() {
                    return None;
                }
                m.sheet.edits.push(Edit::Crop(r));
                ui.set_tool(0);
            } else {
                let mark = match ui.get_tool() {
                    0 => Mark::Box(r),
                    1 => Mark::Arrow(start, point),
                    2 => Mark::Line(start, point),
                    3 => Mark::Ink(points),
                    4 | 5 => Mark::Mask(r, ui.get_tool() == 5),
                    6 => Mark::Text(r, ui.get_content().to_string(), 18. * m.sheet.scale),
                    _ => return None,
                };
                if !mark.valid() {
                    return None;
                }
                m.sheet.edits.push(Edit::Draw(mark));
            }
            m.redo.clear();
            Some(m.sheet.clone())
        });
        if let Some(sheet) = sheet {
            dispatch(&ui, sheet, false);
        }
    });
    ui.window().on_close_requested(|| {
        if !can_leave() {
            return slint::CloseRequestResponse::KeepWindowShown;
        }
        CURRENT.take();
        slint::CloseRequestResponse::HideWindow
    });
    ui.show()?;
    sheet.scale = ui.window().scale_factor();
    CURRENT.replace(Some((
        ui.clone_strong(),
        Model {
            sheet: sheet.clone(),
            points: vec![],
            redo: vec![],
        },
    )));
    dispatch(&ui, sheet, false);
    Ok(())
}
fn dispatch(ui: &Photo, sheet: Sheet, save: bool) {
    let weak = ui.as_weak();
    ui.set_busy(true);
    ui.set_can_crop(sheet.old.is_none() && sheet.edits.is_empty());
    ui.set_info(
        if save {
            "正在保存…"
        } else {
            "正在生成预览…"
        }
        .into(),
    );
    if save {
        let job = Output::Library(Box::new(move |ctx| {
            let result = ctx
                .library_mut()
                .map_err(anyhow::Error::from)
                .and_then(|lib| sheet.save(lib));
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_busy(false);
                if let Err(e) = result {
                    ui.set_info(e.to_string().into());
                    return;
                }
                let _ = ui.hide();
                CURRENT.take();
                if let Some(u) =
                    library::current().filter(|u| u.get_uid() == sheet.id.to_string().as_str())
                {
                    library::select(&u, sheet.id.to_string());
                    u.set_info("图片已保存".into());
                }
                library::refresh();
            });
            Ok(())
        }));
        if desktop(|d| d.jobs.output.try_send(job).is_err()) {
            ui.set_busy(false);
            ui.set_info("保存队列忙，请重试".into());
        }
    } else {
        std::thread::spawn(move || {
            let result = sheet.render().map(|out| {
                let data = out.rendered;
                slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                    data.as_raw(),
                    data.width(),
                    data.height(),
                )
            });
            let _ = weak.upgrade_in_event_loop(move |ui| {
                ui.set_busy(false);
                match result {
                    Ok(data) => {
                        ui.set_info(
                            format!(
                                "{} × {}    ·    滚动平移    ·    裁剪仅限无标注原图",
                                data.width(),
                                data.height()
                            )
                            .into(),
                        );
                        ui.set_picture(slint::Image::from_rgba8(data));
                    }
                    Err(e) => ui.set_info(e.to_string().into()),
                }
            });
        });
    }
}
#[test]
fn reopen_crop_append_preserve_original_and_reject_stale_save() -> Result<()> {
    let tmp = tempfile::tempdir()?;
    let mut lib = AssetLibrary::open(tmp.path().join("test"))?;
    let frame = image::RgbaImage::from_pixel(128, 128, image::Rgba([255; 4]));
    render::Export::crop(&frame, PxRect::new(0, 0, 128, 128), &[], 1.)?.save(&mut lib)?;
    let id = lib.all_assets(false)[0].id;
    let mut sheet = Sheet::load(&lib, id)?;
    sheet.edits = vec![
        Edit::Crop(PxRect::new(20, 20, 96, 96)),
        Edit::Draw(Mark::Box(PxRect::new(30, 30, 22, 22))),
    ];
    sheet.save(&mut lib)?;
    assert!(sheet.save(&mut lib).is_err());
    let old = lib.load_editor_snapshot(&id)?;
    let mut sheet = Sheet::load(&lib, id)?;
    assert_eq!(sheet.full.w, 96);
    sheet.edits.push(Edit::Draw(Mark::Line((40, 40), (84, 84))));
    sheet.save(&mut lib)?;
    let new = lib.load_editor_snapshot(&id)?;
    assert_eq!(new.source, old.source);
    assert_eq!(new.document.unwrap()["marks"].as_array().unwrap().len(), 2);
    Ok(())
}

#[cfg(feature = "probe")]
pub fn ready() -> Option<Photo> {
    CURRENT.with_borrow(|slot| {
        slot.as_ref()
            .filter(|(u, _)| !u.get_busy())
            .map(|(u, _)| u.clone_strong())
    })
}
