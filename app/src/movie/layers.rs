use super::*;
use base64::{Engine, engine::general_purpose::STANDARD};
use kiri_core::core::annotation::*;
use kiri_desktop::video_export::{VideoAnnotation, VideoAnnotationKind};

fn png_url(img: &image::RgbaImage) -> Result<String> {
    Ok(format!(
        "data:image/png;base64,{}",
        STANDARD.encode(render::png(img)?)
    ))
}
pub(super) fn overlay_list(p: &VideoProject) -> Result<Vec<VideoAnnotation>> {
    let (w, h) = (p.source_size.width, p.source_size.height);
    let mut output = Vec::new();
    let mut bytes = 0;
    for a in &p.edit.annotations {
        let (r, mut img) = render::layer::raster(&a.mark, w, h)?;
        if img.width().max(img.height()) > 4096 {
            img = image::DynamicImage::ImageRgba8(img)
                .thumbnail(4096, 4096)
                .into_rgba8();
        }
        let (kind, amount) = match &a.mark {
            AnnotationMark::Mosaic {
                style, intensity, ..
            } => (
                if *style == MosaicStyle::Blur {
                    VideoAnnotationKind::Blur
                } else {
                    VideoAnnotationKind::Pixelate
                },
                (match intensity {
                    MosaicIntensity::Soft => 8.,
                    MosaicIntensity::Standard => 16.,
                    MosaicIntensity::Strong => 32.,
                } / w as f64)
                    .min(1.),
            ),
            _ => (VideoAnnotationKind::Overlay, 0.),
        };
        let image_base64 = png_url(&img)?;
        bytes += image_base64.len();
        ensure!(bytes <= 64 * 1024 * 1024, "视频标注超限");
        output.push(VideoAnnotation {
            start: a.start,
            end: a.end,
            x: r.x as f64 / w as f64,
            y: r.y as f64 / h as f64,
            width: r.w as f64 / w as f64,
            height: r.h as f64 / h as f64,
            kind,
            amount,
            layer: a.layer.unwrap_or(-1),
            image_base64,
        });
    }
    for s in &p.edit.stickers {
        output.push(VideoAnnotation {
            start: s.start,
            end: s.end,
            x: s.x,
            y: s.y,
            width: s.width,
            height: s.height,
            kind: VideoAnnotationKind::Overlay,
            amount: 0.,
            layer: s.layer.unwrap_or(2),
            image_base64: s.data_url.clone(),
        });
    }
    Ok(output)
}
impl Timeline {
    pub(super) fn layer_edit(
        &mut self,
        ui: &Library,
        key: &str,
        sticker: Option<String>,
    ) -> Result<()> {
        let mut next = self.project.clone();
        let seg = &next.edit.segments[self.index()];
        let (start, end) = (seg.start, seg.end);
        let edit = &mut next.edit;
        let tool = ui.get_fx_tool();
        let [x, y, width, height] =
            [ui.get_fx_x(), ui.get_fx_y(), ui.get_fx_w(), ui.get_fx_h()].map(f64::from);
        let id = uuid::Uuid::new_v4().to_string();
        if key == "apply-effect" {
            if tool == 10 {
                edit.stickers.push(ProjectSticker {
                    id,
                    start,
                    end,
                    x,
                    y,
                    width,
                    height,
                    data_url: sticker.context("缺少贴图")?,
                    layer: Some(2),
                });
            } else {
                let w = next.source_size.width as f64;
                let h = next.source_size.height as f64;
                let r = PxRect::new(
                    (x * w).round() as _,
                    (y * h).round() as _,
                    (width * w).round() as _,
                    (height * h).round() as _,
                )
                .clamp_to(w as _, h as _);
                let mark = match tool {
                    7 => Mark::Box(r),
                    8 => Mark::Arrow((r.x, r.y), (r.right(), r.bottom())),
                    9 => Mark::Text(
                        r,
                        ui.get_fx_text().to_string(),
                        (h as f32 / 24.).clamp(12., 96.),
                    ),
                    _ => anyhow::bail!("未知工具"),
                };
                ensure!(mark.valid(), "请先输入标注文字或扩大区域");
                let mut n = 1.;
                let ids = edit
                    .annotations
                    .iter()
                    .map(|a| {
                        serde_json::to_value(&a.mark)
                            .ok()
                            .and_then(|v| v["id"].as_f64())
                    })
                    .collect::<Vec<_>>();
                while ids.contains(&Some(n)) {
                    n += 1.;
                }
                edit.annotations.push(ProjectAnnotation {
                    id,
                    start,
                    end,
                    mark: mark.project(
                        n,
                        PxRect::new(0, 0, w as _, h as _),
                        (w / 480.).clamp(2., 12.),
                    ),
                    layer: Some(1),
                });
            }
        } else {
            let i = ui.get_layer_index().max(0) as usize;
            let a = edit.annotations.len();
            let b = a + edit.stickers.len();
            macro_rules! modify {
                ($items:expr,$idx:expr,$base:expr) => {{
                    let item = $items.get_mut($idx).context("请选择图层")?;
                    match key {
                        "layer-start" => item.start = next.playhead,
                        "layer-end" => item.end = next.playhead,
                        "layer-up" => item.layer = Some(item.layer.unwrap_or($base) + 1),
                        "layer-down" => item.layer = Some((item.layer.unwrap_or($base) - 1).max(0)),
                        "layer-delete" => {
                            $items.remove($idx);
                        }
                        _ => anyhow::bail!("图层操作无效"),
                    }
                }};
            }
            if key == "layer-params" {
                ensure!(i >= b, "请选择效果图层");
                parameters(ui, edit.effects.get_mut(i - b).context("请选择效果图层")?);
            } else if i < a {
                modify!(edit.annotations, i, 1)
            } else if i < b {
                modify!(edit.stickers, i - a, 2)
            } else {
                modify!(edit.effects, i - b, 3)
            }
        }
        next.validate().context("图层范围或时间无效")?;
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push(self.project.edit.clone());
        self.project = next;
        Ok(())
    }
}
pub(super) fn labels(ui: &Library, p: &VideoProject) {
    let mut names = Vec::<slint::SharedString>::new();
    let mut add = |name: &str, start: f64, end: f64, l: i32| {
        names.push(format!("{name}  {start:.2}–{end:.2}s  L{l}").into())
    };
    for a in &p.edit.annotations {
        add("标注", a.start, a.end, a.layer.unwrap_or(1));
    }
    for a in &p.edit.stickers {
        add("贴图", a.start, a.end, a.layer.unwrap_or(2));
    }
    for a in &p.edit.effects {
        add("效果", a.start, a.end, a.layer.unwrap_or(3));
    }
    let idx = ui
        .get_layer_index()
        .clamp(0, (names.len() as i32 - 1).max(0));
    ui.set_layer_names(slint::ModelRc::new(slint::VecModel::from(names)));
    ui.set_layer_index(idx);
}

pub(super) fn load_sticker(path: PathBuf) -> Result<String> {
    ensure!(
        path.metadata()?.len() <= 32 * 1024 * 1024,
        "贴图超过 32 MiB"
    );
    let mut reader = image::ImageReader::open(path)?.with_guessed_format()?;
    ensure!(
        reader.format() == Some(image::ImageFormat::Png),
        "仅支持 PNG"
    );
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(96 * 1024 * 1024);
    reader.limits(limits);
    let img = reader.decode()?;
    let img = if img.width().max(img.height()) > 2048 {
        img.thumbnail(2048, 2048)
    } else {
        img
    };
    png_url(&img.into_rgba8())
}

pub(super) fn parameters(ui: &Library, fx: &mut ProjectEffect) {
    fx.strength = Some((ui.get_fx_power() as f64).clamp(0., 1.));
    if matches!(fx.kind, ProjectEffectKind::Zoom | ProjectEffectKind::Fade) {
        fx.transition = Some((ui.get_fx_ramp() as f64).clamp(0., 2.));
    }
}
