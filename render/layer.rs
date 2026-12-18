use super::*;
use anyhow::Context;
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
            label_direction,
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
            if let Some(direction) = label_direction {
                let size = *font_size as f32;
                let tail = (size * 1.6).min(r.w as f32 * 0.35);
                let pad = (size * 0.38).min(r.h as f32 * 0.18).min(r.w as f32 * 0.10);
                let left = *direction == LabelDirection::Left;
                let mut layer = RgbaImage::new(r.w as _, r.h as _);
                let height = r.h as f32;
                let width = r.w as f32;
                let radius = (size * 0.45).min(height * 0.5).min((width - tail) * 0.5);
                let [red, green, blue] = rgb(*color);
                for (x, y, p) in layer.enumerate_pixels_mut() {
                    let x = if left {
                        x as f32 + 0.5
                    } else {
                        width - x as f32 - 0.5
                    };
                    let y = y as f32 + 0.5;
                    let dx = (tail + radius - x).max(x - width + radius).max(0.);
                    let dy = (radius - y).max(y - height + radius).max(0.);
                    if dx * dx + dy * dy <= radius * radius
                        || (x <= tail && tail - x + (y - height * 0.5).abs() < tail * 0.4)
                    {
                        *p = image::Rgba([48, 49, 54, 255]);
                    }
                    if (x - tail * 0.24).hypot(y - height * 0.5) < tail * 0.19 {
                        *p = image::Rgba([red, green, blue, 255]);
                    }
                }
                let tx = pad + if left { tail } else { 0. };
                text::draw_color(
                    &mut layer,
                    PxRect::new(
                        tx as _,
                        pad as _,
                        (width - tail - 2. * pad).max(1.) as _,
                        (height - 2. * pad).max(1.) as _,
                    ),
                    text,
                    size,
                    [250, 250, 250],
                )?;
                return Ok((r, layer));
            }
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
        Watermark {
            rect,
            text,
            font_size,
            color,
            opacity,
            rotation,
            mode,
            spacing,
            ..
        } => {
            ensure!(
                w as u64 * h as u64 <= 33554432
                    && rect.width.ceil() * rect.height.ceil() <= 16777216.,
                "水印尺寸超限"
            );
            let tw = rect.width.ceil().max(1.) as u32;
            let th = rect.height.ceil().max(1.) as u32;
            let mut tile = RgbaImage::new(tw, th);
            text::draw_color(
                &mut tile,
                PxRect::new(0, 0, tw as _, th as _),
                text,
                *font_size as _,
                rgb(*color),
            )?;
            let mut layer = RgbaImage::new(w, h);
            let (sin, cos) = rotation.to_radians().sin_cos();
            let dx = rect.width * cos.abs() + rect.height * sin.abs() + spacing;
            let dy = rect.width * sin.abs() + rect.height * cos.abs() + spacing;
            for (x, y, pixel) in layer.enumerate_pixels_mut() {
                let mut u = x as f64 + 0.5 - rect.x - rect.width / 2.;
                let mut v = y as f64 + 0.5 - rect.y - rect.height / 2.;
                if *mode == WatermarkMode::Tiled {
                    u -= (u / dx).round() * dx;
                    v -= (v / dy).round() * dy;
                }
                let a = u * cos + v * sin + rect.width / 2.;
                let b = v * cos - u * sin + rect.height / 2.;
                if a >= 0. && b >= 0. && a < rect.width && b < rect.height {
                    *pixel = *tile.get_pixel(a as _, b as _);
                    pixel[3] = (pixel[3] as f64 * opacity).round() as u8;
                }
            }
            return Ok((canvas, layer));
        }
        Callout {
            center,
            size,
            number,
            text,
            label_rect,
            color,
            font_size,
            style,
            ..
        } => {
            let rad = size * 0.5;
            let x = (center.x - rad - 1.).min(label_rect.x).floor();
            let y = (center.y - rad - 1.).min(label_rect.y).floor();
            let right = (center.x + rad + 1.)
                .max(label_rect.x + label_rect.width)
                .ceil();
            let bottom = (center.y + rad + 1.)
                .max(label_rect.y + label_rect.height)
                .ceil();
            let r = PxRect::new(x as _, y as _, (right - x) as _, (bottom - y) as _)
                .clamp_to(w as _, h as _);
            ensure!(
                !r.is_empty() && r.w as i64 * r.h as i64 <= 33554432,
                "序号尺寸超限"
            );
            let mut layer = RgbaImage::new(r.w as _, r.h as _);
            let [red, g, b] = rgb(*color);
            let (cx, cy) = (center.x - r.x as f64, center.y - r.y as f64);
            for (x, y, p) in layer.enumerate_pixels_mut() {
                let d = (x as f64 + 0.5 - cx).hypot(y as f64 + 0.5 - cy);
                if d <= rad && (*style == CalloutStyle::Filled || d >= rad - 2.) {
                    *p = image::Rgba([red, g, b, 255]);
                }
            }
            let n = number.to_string();
            let fs = (size * 0.61).min(size / (n.len() as f64 * 0.72));
            let nr = PxRect::new(
                (cx - fs * 0.31 * n.len() as f64).round() as _,
                (cy - fs * 0.62).round() as _,
                size.ceil() as _,
                size.ceil() as _,
            )
            .clamp_to(r.w, r.h);
            if !nr.is_empty() {
                text::draw_color(
                    &mut layer,
                    nr,
                    &n,
                    fs as _,
                    if *style == CalloutStyle::Filled {
                        [255; 3]
                    } else {
                        rgb(*color)
                    },
                )?;
            }
            let label = PxRect::new(
                label_rect.x.round() as i32 - r.x,
                label_rect.y.round() as i32 - r.y,
                label_rect.width.ceil() as _,
                label_rect.height.ceil() as _,
            )
            .clamp_to(r.w, r.h);
            if !label.is_empty() {
                text::draw_color(&mut layer, label, text, *font_size as _, rgb(*color))?;
            }
            return Ok((r, layer));
        }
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

#[test]
fn watermark_and_number_remain_editable() -> Result<()> {
    let frame = RgbaImage::new(600, 400);
    let marks = [
        Mark::Label(PxRect::new(32, 40, 160, 42), "Kiri".into(), 20., None),
        Mark::Label(PxRect::new(44, 150, 180, 48), "位置".into(), 20., Some(1)),
    ];
    let out = Export::crop(&frame, PxRect::new(0, 0, 600, 400), &marks, 1.)?;
    assert!(out.rendered.pixels().any(|p| p[3] > 0 && p[3] < 180));
    assert!(out.rendered.get_pixel(49, 166)[3] > 200);
    let mut replay = frame;
    for mark in &out.document.marks {
        composite(&mut replay, mark)?;
    }
    assert_eq!(replay, out.rendered);
    Ok(())
}
