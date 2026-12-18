mod selection;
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
    id: Option<Uuid>,
    revision: String,
    source: Arc<image::RgbaImage>,
    old: Option<Arc<AnnotationDocument>>,
    original: Option<Arc<Vec<u8>>>,
    full: PxRect,
    edits: Vec<Edit>,
    scale: f32,
}
#[derive(Clone)]
enum Edit {
    Crop(PxRect),
    Draw(Mark),
    Update(usize, Option<Mark>),
    Shift(usize, i32, i32),
    Remove(usize),
    Rewrite(usize, String),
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
            id: Some(id),
            revision: snap.revision_sha256,
            source: Arc::new(frame),
            original: old.as_ref().map(|_| Arc::new(snap.source)),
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
    fn remaining(&self) -> Vec<usize> {
        (0..self.old.as_ref().map_or(0, |d| d.marks.len()))
            .filter(|i| {
                !self
                    .edits
                    .iter()
                    .any(|e| matches!(e,Edit::Remove(n) if n==i))
            })
            .collect()
    }
    fn render(&self) -> Result<render::Export> {
        let r = self.rect();
        let marks = self
            .visible_marks()
            .into_iter()
            .map(|(_, m)| m.clone())
            .collect::<Vec<_>>();
        let mut document = self.old.as_deref().cloned();
        let mut base = None;
        if let Some(old) = document.as_mut() {
            ensure!(r == self.full, "已有标注，无法直接裁剪");
            if self
                .edits
                .iter()
                .any(|e| matches!(e, Edit::Remove(_) | Edit::Rewrite(..) | Edit::Shift(..)))
            {
                let mut frame =
                    image::load_from_memory(self.original.as_ref().context("没有原图")?)?
                        .into_rgba8();
                ensure!(
                    frame.dimensions() == self.source.dimensions(),
                    "原始图像尺寸不符"
                );
                for op in &self.edits {
                    if let Edit::Shift(i, x, y) = op {
                        selection::offset(old.marks.get_mut(*i).context("标注已变更")?, *x, *y);
                    }
                    if let Edit::Rewrite(i, s) = op {
                        use kiri_core::core::annotation::AnnotationMark::*;
                        match old.marks.get_mut(*i) {
                            Some(
                                Text { text, .. } | Watermark { text, .. } | Callout { text, .. },
                            ) => *text = s.clone(),
                            _ => anyhow::bail!("所选图层没有文字"),
                        }
                    }
                }
                old.marks = self
                    .remaining()
                    .into_iter()
                    .map(|i| old.marks[i].clone())
                    .collect();
                old.validate().map_err(anyhow::Error::msg)?;
                for m in &old.marks {
                    render::layer::composite(&mut frame, m)?;
                }
                base = Some(frame);
            }
        }
        let mut out =
            render::Export::crop(base.as_ref().unwrap_or(&self.source), r, &marks, self.scale)?;
        if let Some(mut merged) = document {
            let mut used = std::collections::HashSet::new();
            for m in &merged.marks {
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
        let Some(id) = self.id else {
            return out.save(lib);
        };
        let data = render::png(&out.rendered)?;
        let doc = out
            .document
            .has_marks()
            .then(|| serde_json::to_value(out.document))
            .transpose()?;
        let r = self.rect();
        if r != self.full {
            lib.save_editor_cropped_snapshot(
                &id,
                &self.revision,
                &data,
                &render::png(&out.source)?,
                (r.w.into(), r.h.into()),
                doc.as_ref(),
            )?;
        } else {
            lib.save_editor_snapshot(&id, &self.revision, &data, doc.as_ref())?;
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
pub fn edit_pin(source: Arc<image::RgbaImage>) -> Result<()> {
    ensure!(!CURRENT.with_borrow(|s| s.is_some()), "请先关闭图片编辑器");
    let full = PxRect::new(0, 0, source.width() as _, source.height() as _);
    show(Sheet {
        id: None,
        revision: String::new(),
        source,
        old: None,
        original: None,
        full,
        edits: vec![],
        scale: 1.,
    })
}
fn show(mut sheet: Sheet) -> Result<()> {
    if CURRENT.with_borrow(|s| s.is_some()) {
        return Ok(());
    }
    let ui = Photo::new()?;
    appearance::bind(ui.global::<Brush>());
    locale::init(ui.global::<Locale>());
    ui.set_copy_mode(sheet.id.is_none());
    let weak = ui.as_weak();
    ui.on_action(move |key| {
        let ui = weak.unwrap();
        if ui.get_busy() {
            return;
        }
        if key == "cancel" {
            if can_leave() {
                CURRENT.take();
                let _ = ui.hide();
            }
            return;
        }
        if matches!(
            key.as_str(),
            "save-as" | "editor-qr" | "editor-ocr" | "copy"
        ) {
            let Some(sheet) = CURRENT.with_borrow(|s| s.as_ref().map(|(_, m)| m.sheet.clone()))
            else {
                return;
            };
            let dest = if key == "save-as" {
                let Some(path) = rfd::FileDialog::new()
                    .set_file_name("Kiri.png")
                    .add_filter("PNG", &["png"])
                    .save_file()
                else {
                    return;
                };
                Some(save_as::Target::selected(path))
            } else {
                None
            };
            let ocr = key == "editor-ocr";
            let copy = key == "copy";
            let queue = desktop(|d| d.jobs.output.clone());
            let weak = ui.as_weak();
            ui.set_busy(true);
            std::thread::spawn(move || {
                let result = (|| -> Result<_> {
                    let rendered = sheet.render()?.rendered;
                    if copy {
                        queue
                            .try_send(Output::Clipboard(Arc::new(rendered)))
                            .map_err(|_| anyhow::anyhow!("剪贴板忙"))?;
                        return Ok(None);
                    }
                    let png = render::png(&rendered)?;
                    if ocr {
                        let text = recognition::recognize(
                            &png,
                            &std::sync::atomic::AtomicBool::new(false),
                        )?;
                        return Ok(Some(recognition::Report {
                            width: rendered.width(),
                            height: rendered.height(),
                            codes: vec![],
                            png,
                            qr: false,
                            text,
                        }));
                    }
                    if let Some(path) = dest {
                        let target = path?;
                        // Serialize the final write with library migration. Only this
                        // background render worker waits, never the UI thread.
                        let (tx, rx) = std::sync::mpsc::channel();
                        queue
                            .try_send(Output::Library(Box::new(move |ctx| {
                                let _ = tx.send(target.write(ctx.root(), png.as_slice()));
                                Ok(())
                            })))
                            .map_err(|_| anyhow::anyhow!("正在处理上一项操作，请重试"))?;
                        rx.recv()??;
                        return Ok(None);
                    }
                    let (width, height, codes) =
                        kiri_core::qr::decode(&png).map_err(anyhow::Error::msg)?;
                    ensure!(!codes.is_empty(), "没有发现二维码");
                    Ok(Some(recognition::Report {
                        width,
                        height,
                        codes,
                        png,
                        qr: true,
                        text: String::new(),
                    }))
                })();
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    ui.set_busy(false);
                    match result {
                        Ok(Some(data)) => {
                            if let Err(e) = recognition::show(data, None) {
                                ui.set_info(e.to_string().into());
                            }
                        }
                        Ok(None) => ui.set_info(
                            if copy {
                                "已提交复制"
                            } else {
                                "已另存副本"
                            }
                            .into(),
                        ),
                        Err(e) => ui.set_info(e.to_string().into()),
                    }
                });
            });
            return;
        }
        let sheet = CURRENT.with_borrow_mut(|slot| {
            let (_, m) = slot.as_mut()?;
            match key.as_str() {
                "remove-old" | "rewrite-old" => {
                    let i = *m.sheet.remaining().get(ui.get_old_index() as usize)?;
                    let op = if key == "remove-old" {
                        Edit::Remove(i)
                    } else {
                        use kiri_core::core::annotation::AnnotationMark::*;
                        if !matches!(
                            m.sheet.old.as_ref()?.marks[i],
                            Text { .. } | Callout { .. } | Watermark { .. }
                        ) || ui.get_replacement().trim().is_empty()
                        {
                            ui.set_info("请选择文字图层并输入替换内容".into());
                            return None;
                        }
                        Edit::Rewrite(i, ui.get_replacement().to_string())
                    };
                    m.sheet.edits.push(op);
                    m.redo.clear();
                }
                "delete-selected" if ui.get_tool() == 11 && ui.get_selected_id() >= 0 => {
                    let i = ui.get_selected_id() as usize;
                    if i >= selection::SAVED {
                        let index = i - selection::SAVED;
                        if !m.sheet.remaining().contains(&index) {
                            return None;
                        }
                        m.sheet.edits.push(Edit::Remove(index));
                    } else if !m.sheet.visible_marks().iter().any(|(n, _)| *n == i) {
                        return None;
                    } else {
                        m.sheet.edits.push(Edit::Update(i, None));
                    }
                    m.redo.clear();
                }
                "undo" => m.redo.push(m.sheet.edits.pop()?),
                "redo" => m.sheet.edits.push(m.redo.pop()?),
                "save" if m.sheet.id.is_none() || !m.sheet.edits.is_empty() => {
                    return Some(m.sheet.clone());
                }
                _ => return None,
            }
            ui.set_selected_id(-1);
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
                if ui.get_tool()==11 {selection::pick(&ui,&m.sheet,point);}else{ui.set_selected_id(-1);}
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
            if ui.get_tool()==11{selection::translate(&ui,&mut m.sheet,start,point)?;}else if ui.get_tool() == 7 {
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
                    4 | 5 if ui.global::<Brush>().get_mask()==2=>Mark::BrushMask(points,ui.get_tool()==5),
                    4 | 5 => Mark::Mask(r, ui.get_tool() == 5),
                    8 | 9 => Mark::Label(
                        r,
                        ui.get_content().to_string(),
                        18. * m.sheet.scale,
                        (ui.get_tool() == 8).then(|| {
                            (1 + m
                                .sheet
                                .edits
                                .iter()
                                .filter(|op| {
                                    matches!(op, Edit::Draw(m) if matches!(m.base(), Mark::Label(_, _, _, Some(_))))
                                })
                                .count())
                            .min(999) as u16
                        }),
                    ),
                    10=>Mark::Bubble(r,ui.get_content().to_string(),18.*m.sheet.scale),
                    6 => Mark::Text(r, ui.get_content().to_string(), 18. * m.sheet.scale),
                    _ => return None,
                };
                if !mark.valid() {
                    return None;
                }
                m.sheet.edits.push(Edit::Draw(appearance::styled(mark)));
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
    if let Some(doc) = &sheet.old {
        use kiri_core::core::annotation::AnnotationMark::*;
        let labels = sheet
            .remaining()
            .into_iter()
            .map(|i| {
                let title = match &doc.marks[i] {
                    Rectangle { .. } => "矩形",
                    Line { .. } => "直线",
                    Arrow { .. } => "箭头",
                    Pen { .. } => "画笔",
                    Mosaic { .. } => "遮挡",
                    Text { text, .. } | Callout { text, .. } | Watermark { text, .. } => {
                        text.as_str()
                    }
                };
                slint::SharedString::from(format!(
                    "{} · {}",
                    i + 1,
                    title.chars().take(18).collect::<String>()
                ))
            })
            .collect::<Vec<_>>();
        let idx = ui
            .get_old_index()
            .clamp(0, (labels.len() as i32 - 1).max(0));
        ui.set_old_names(slint::ModelRc::new(slint::VecModel::from(labels)));
        ui.set_old_index(idx);
    }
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
                if let Some(id) = sheet.id
                    && let Some(u) =
                        library::viewer().filter(|u| u.get_uid() == id.to_string().as_str())
                {
                    library::select(&u, id.to_string());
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
    sheet.edits.push(Edit::Shift(0, 10, 0));
    let shifted = sheet.render()?;
    assert_eq!(shifted.rendered.get_pixel(10, 10).0, [255; 4]);
    assert_ne!(shifted.rendered.get_pixel(20, 10).0, [255; 4]);
    sheet.edits.push(Edit::Draw(Mark::Line((40, 40), (84, 84))));
    sheet.save(&mut lib)?;
    let new = lib.load_editor_snapshot(&id)?;
    assert_eq!(new.source, old.source);
    assert_eq!(new.document.unwrap()["marks"].as_array().unwrap().len(), 2);
    let mut sheet = Sheet::load(&lib, id)?;
    sheet.edits.push(Edit::Remove(0));
    let out = sheet.render()?;
    assert_eq!(out.rendered.get_pixel(10, 10).0, [255; 4]);
    assert_ne!(out.rendered.get_pixel(60, 60).0, [255; 4]);
    sheet.save(&mut lib)?;
    assert_eq!(lib.load_editor_snapshot(&id)?.source, old.source);
    let mut sheet = Sheet::load(&lib, id)?;
    sheet.edits.push(Edit::Remove(0));
    sheet.save(&mut lib)?;
    let cleared = lib.load_editor_snapshot(&id)?;
    assert!(cleared.document.is_none());
    assert!(
        image::load_from_memory(&cleared.source)?
            .into_rgba8()
            .pixels()
            .all(|p| p.0 == [255; 4])
    );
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

pub fn is_open() -> bool {
    CURRENT.with_borrow(Option::is_some)
}
