use super::*;
use anyhow::{Context, bail};
use tiny_skia::{LineCap, LineJoin, Pixmap, Rect};

pub fn rgb(c: AnnotationColor) -> [u8; 3] {
    use AnnotationColor::*;
    match c {
        Violet => [125, 105, 245],
        Cherry => [250, 71, 110],
        Orange => [255, 125, 46],
        Yellow => [255, 209, 41],
        Mint => [41, 199, 143],
        Blue => [41, 148, 255],
        White => [255; 3],
        Black => [20; 3],
    }
}

// Keep the transparent border to a minimum. Compositors expect straight alpha.
pub fn raster(mark: &AnnotationMark, w: u32, h: u32) -> Result<(PxRect, RgbaImage)> {
    use AnnotationMark::*;
    let pt = |p: &AnnotationPoint| (p.x.round() as i32, p.y.round() as i32);
    let canvas = PxRect::new(0, 0, w as _, h as _);
    let mut fill = false;
    let (path, width, c) = match mark {
        Text {
            rect,
            text,
            color,
            font_size,
            background,
            ..
        } => {
            let r = PxRect::new(
                rect.x.round() as _,
                rect.y.round() as _,
                rect.width.ceil() as _,
                rect.height.ceil() as _,
            )
            .clamp_to(w as _, h as _);
            ensure!(
                !r.is_empty() && r.w as i64 * r.h as i64 <= 33554432,
                "文字区域超限"
            );
            let mut img = RgbaImage::from_pixel(
                r.w as _,
                r.h as _,
                image::Rgba(if *background == TextBackground::Dark {
                    [20, 20, 20, 225]
                } else {
                    [0; 4]
                }),
            );
            text::draw_color(
                &mut img,
                PxRect::new(0, 0, r.w, r.h),
                text,
                *font_size as _,
                rgb(*color),
            )?;
            return Ok((r, img));
        }
        Rectangle {
            rect, color, width, ..
        } => (
            Rect::from_xywh(rect.x as _, rect.y as _, rect.width as _, rect.height as _)
                .map(PathBuilder::from_rect),
            *width,
            *color,
        ),
        Pen {
            points,
            color,
            width,
            ..
        } => (
            Mark::Ink(points.iter().map(pt).collect()).raster(canvas, 1.),
            *width,
            *color,
        ),
        Line {
            start,
            end,
            color,
            width,
            ..
        }
        | Arrow {
            start,
            end,
            color,
            width,
            ..
        } => {
            let m = if matches!(mark, Arrow { .. }) {
                Mark::Arrow(pt(start), pt(end))
            } else {
                Mark::Line(pt(start), pt(end))
            };
            (m.raster(canvas, *width as f32 / 2.), *width, *color)
        }
        Mosaic {
            points,
            brush_diameter,
            shape,
            ..
        } => {
            let path = if matches!(shape, Some(MosaicShape::Rectangle | MosaicShape::Ellipse)) {
                let r = PxRect::from_corners(
                    pt(points.first().context("缺少遮挡起点")?),
                    pt(points.last().context("缺少遮挡终点")?),
                );
                fill = true;
                Rect::from_xywh(r.x as _, r.y as _, r.w as _, r.h as _).and_then(|r| {
                    if *shape == Some(MosaicShape::Ellipse) {
                        PathBuilder::from_oval(r)
                    } else {
                        Some(PathBuilder::from_rect(r))
                    }
                })
            } else if points.len() == 1 {
                fill = true;
                PathBuilder::from_circle(
                    points[0].x as _,
                    points[0].y as _,
                    *brush_diameter as f32 / 2.,
                )
            } else {
                Mark::Ink(points.iter().map(pt).collect()).raster(canvas, 1.)
            };
            (path, *brush_diameter, AnnotationColor::White)
        }
        _ => bail!("此标注类型暂不支持重绘，已保留原件"),
    };
    let path = path.context("标注路径为空")?;
    let b = path.bounds();
    let margin = if fill { 1 } else { width.ceil() as i32 + 2 };
    let r = PxRect::new(
        b.left().floor() as i32 - margin,
        b.top().floor() as i32 - margin,
        b.width().ceil() as i32 + margin * 2 + 1,
        b.height().ceil() as i32 + margin * 2 + 1,
    )
    .clamp_to(w as _, h as _);
    ensure!(
        !r.is_empty() && r.w as i64 * r.h as i64 <= 33554432,
        "标注区域超限"
    );
    let mut surface = Pixmap::new(r.w as _, r.h as _).context("无法创建图层")?;
    let mut paint = Paint::default();
    let [red, g, blue] = rgb(c);
    paint.set_color_rgba8(red, g, blue, 255);
    let transform = Transform::from_translate(-r.x as f32, -r.y as f32);
    if fill {
        surface.fill_path(&path, &paint, tiny_skia::FillRule::Winding, transform, None)
    } else {
        surface.stroke_path(
            &path,
            &paint,
            &Stroke {
                width: width as _,
                line_cap: LineCap::Round,
                line_join: LineJoin::Round,
                ..Default::default()
            },
            transform,
            None,
        );
    }
    let img = RgbaImage::from_fn(r.w as _, r.h as _, |x, y| {
        image::Rgba([red, g, blue, surface.pixel(x, y).unwrap().alpha()])
    });
    Ok((r, img))
}

pub fn composite(frame: &mut RgbaImage, mark: &AnnotationMark) -> Result<()> {
    let (r, mut layer) = raster(mark, frame.width(), frame.height())?;
    if let AnnotationMark::Mosaic {
        style, intensity, ..
    } = mark
    {
        let area = image::imageops::crop_imm(frame, r.x as _, r.y as _, r.w as _, r.h as _);
        let size = match intensity {
            MosaicIntensity::Soft => 8,
            MosaicIntensity::Standard => 12,
            MosaicIntensity::Strong => 24,
        };
        let patch = if *style == MosaicStyle::Blur {
            image::imageops::fast_blur(&area.to_image(), size as f32 * 0.65)
        } else {
            let tiles = image::imageops::thumbnail(
                &*area,
                layer.width().div_ceil(size),
                layer.height().div_ceil(size),
            );
            image::imageops::resize(
                &tiles,
                layer.width(),
                layer.height(),
                image::imageops::FilterType::Nearest,
            )
        };
        for (dst, src) in layer.pixels_mut().zip(patch.pixels()) {
            dst.0[..3].copy_from_slice(&src.0[..3]);
        }
    }
    image::imageops::overlay(frame, &layer, r.x.into(), r.y.into());
    Ok(())
}
