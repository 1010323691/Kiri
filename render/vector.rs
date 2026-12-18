use super::*;
use std::fmt::Write;
pub type Point = (i32, i32);
#[derive(Clone, Debug)]
pub enum Mark {
    Styled(Box<Mark>, AnnotationAppearance),
    Box(PxRect),
    Text(PxRect, String, f32),
    Bubble(PxRect, String, f32),
    Label(PxRect, String, f32, Option<u16>),
    Mask(PxRect, bool),
    BrushMask(Vec<Point>, bool),
    Line(Point, Point),
    Arrow(Point, Point),
    Ink(Vec<Point>),
}
impl Mark {
    pub fn base(&self) -> &Mark {
        if let Self::Styled(m, _) = self {
            m
        } else {
            self
        }
    }
    pub fn valid(&self) -> bool {
        match self {
            Self::Styled(m, _) => m.valid(),
            Self::Label(r, s, _, n) => {
                !r.is_empty()
                    && !s.trim().is_empty()
                    && (n.is_some() || s.encode_utf16().count() <= 512)
            }
            Self::Bubble(r, s, _) | Self::Text(r, s, _) => !r.is_empty() && !s.trim().is_empty(),
            Self::Box(r) | Self::Mask(r, _) => !r.is_empty(),
            Self::Line(a, b) | Self::Arrow(a, b) => a != b,
            Self::BrushMask(p, _) => !p.is_empty(),
            Self::Ink(p) => p.len() > 1,
        }
    }
    pub fn samples(&self) -> usize {
        match self {
            Self::Styled(m, _) => m.samples(),
            Self::BrushMask(points, _) | Self::Ink(points) => points.len(),
            _ => 0,
        }
    }
    fn path(&self, origin: PxRect, scale: f32, mut cmd: impl FnMut(char, f32, f32)) {
        let xy = |(x, y): Point| ((x - origin.x) as f32, (y - origin.y) as f32);
        match self {
            Self::Styled(m, _) => m.path(origin, scale, cmd),
            Self::Label(r, ..)
            | Self::Bubble(r, _, _)
            | Self::Text(r, _, _)
            | Self::Box(r)
            | Self::Mask(r, _) => {
                let (x, y) = xy((r.x, r.y));
                let (right, bottom) = xy((r.right(), r.bottom()));
                cmd('M', x, y);
                cmd('L', right, y);
                cmd('L', right, bottom);
                cmd('L', x, bottom);
                cmd('Z', 0., 0.);
            }
            Self::BrushMask(points, _) | Self::Ink(points) => {
                for (i, &pt) in points.iter().enumerate() {
                    let (x, y) = xy(pt);
                    cmd(if i == 0 { 'M' } else { 'L' }, x, y);
                }
            }
            Self::Arrow(a, b) | Self::Line(a, b) => {
                let (x, y) = xy(*a);
                let (u, v) = xy(*b);
                cmd('M', x, y);
                cmd('L', u, v);
                if matches!(self, Self::Arrow(..)) {
                    let (dx, dy) = (u - x, v - y);
                    let length = dx.hypot(dy);
                    if length == 0. {
                        return;
                    }
                    let k = (12. * scale / length).min(0.5);
                    cmd('M', u - k * (dx + dy * 0.48), v - k * (dy - dx * 0.48));
                    cmd('L', u, v);
                    cmd('L', u - k * (dx - dy * 0.48), v - k * (dy + dx * 0.48));
                }
            }
        }
    }
    pub fn preview(&self, rect: PxRect, scale: f32) -> slint::SharedString {
        let mut out = String::new();
        self.path(rect, scale, |op, x, y| {
            if op == 'Z' {
                out.push('Z')
            } else {
                write!(&mut out, "{op}{} {}", x / scale, y / scale).unwrap();
            }
        });
        out.into()
    }
    pub fn raster(&self, rect: PxRect, scale: f32) -> Option<tiny_skia::Path> {
        let mut pb = PathBuilder::new();
        self.path(rect, scale, |op, x, y| match op {
            'M' => pb.move_to(x, y),
            'L' => pb.line_to(x, y),
            _ => pb.close(),
        });
        pb.finish()
    }
    pub fn project(&self, id: f64, rect: PxRect, width: f64) -> AnnotationMark {
        let point = |(x, y): Point| AnnotationPoint {
            x: (x - rect.x).into(),
            y: (y - rect.y).into(),
        };
        let color = AnnotationColor::Cherry;
        match self {
            Self::Styled(m, a) => {
                let scale = width / 2.;
                let mut mark = m.project(id, rect, width);
                use AnnotationMark::*;
                match &mut mark {
                    Pen { width, color, .. } => {
                        *width = scale * a.pen_width as f64;
                        *color = a.color_preset;
                    }
                    Arrow { width, color, .. }
                    | Line { width, color, .. }
                    | Rectangle { width, color, .. } => {
                        *width = scale * a.shape_width as f64;
                        *color = a.color_preset;
                    }
                    Text {
                        color,
                        font_size,
                        background,
                        label_direction,
                        ..
                    } => {
                        *color = a.color_preset;
                        *font_size = scale * a.text_font_size as f64;
                        *background = a.text_background_style;
                        if label_direction.is_some() {
                            *label_direction = Some(a.label_direction);
                        }
                    }
                    Callout {
                        color,
                        font_size,
                        style,
                        center,
                        size,
                        label_rect,
                        ..
                    } => {
                        *color = a.color_preset;
                        *font_size = scale * a.text_font_size as f64;
                        *style = a.callout_style;
                        let x = label_rect.x - *size;
                        let w = label_rect.width + *size;
                        *size = (scale * a.callout_size as f64)
                            .min(w)
                            .min(label_rect.height)
                            .max(1.);
                        center.y = label_rect.y + *size / 2.;
                        label_rect.width = (w - *size).max(0.);
                        if a.label_direction == LabelDirection::Left {
                            center.x = x + w - *size / 2.;
                            label_rect.x = x;
                        } else {
                            center.x = x + *size / 2.;
                            label_rect.x = x + *size;
                        }
                    }
                    Mosaic {
                        intensity,
                        brush_diameter,
                        shape,
                        ..
                    } => {
                        *intensity = a.mosaic_intensity;
                        *brush_diameter = scale * a.mosaic_brush_diameter as f64;
                        if a.mosaic_shape == MosaicShape::Ellipse
                            && *shape == Some(MosaicShape::Rectangle)
                        {
                            *shape = Some(MosaicShape::Ellipse);
                        }
                    }
                    Watermark {
                        color,
                        font_size,
                        rotation,
                        spacing,
                        mode,
                        opacity,
                        ..
                    } => {
                        *color = a.watermark_color;
                        *font_size = scale * a.watermark_font_size as f64;
                        *rotation = a.watermark_rotation as f64;
                        *spacing = scale * a.watermark_spacing as f64;
                        *mode = a.watermark_mode;
                        *opacity = a.watermark_opacity as f64 / 100.;
                    }
                }
                mark
            }
            Self::Box(m) => AnnotationMark::Rectangle {
                id,
                rect: AnnotationRect {
                    x: (m.x - rect.x).into(),
                    y: (m.y - rect.y).into(),
                    width: m.w.into(),
                    height: m.h.into(),
                },
                color,
                width,
            },
            Self::Label(m, s, size, n) => {
                let mut bounds = AnnotationRect {
                    x: (m.x - rect.x) as _,
                    y: (m.y - rect.y) as _,
                    width: m.w as _,
                    height: m.h as _,
                };
                if let Some(number) = n {
                    let font_size = *size as f64;
                    let size = (*size as f64 * 1.6)
                        .min(bounds.width)
                        .min(bounds.height)
                        .max(1.);
                    let center = AnnotationPoint {
                        x: bounds.x + size / 2.,
                        y: bounds.y + size / 2.,
                    };
                    bounds.x += size;
                    bounds.width = (bounds.width - size).max(0.);
                    AnnotationMark::Callout {
                        id,
                        center,
                        number: *number,
                        text: s.clone(),
                        label_rect: bounds,
                        color,
                        size,
                        font_size,
                        style: CalloutStyle::Filled,
                    }
                } else {
                    AnnotationMark::Watermark {
                        id,
                        text: s.clone(),
                        rect: bounds,
                        color: AnnotationColor::White,
                        font_size: *size as _,
                        opacity: 0.55,
                        rotation: -25.,
                        mode: WatermarkMode::Tiled,
                        spacing: (*size as f64 * 3.).max(16.),
                    }
                }
            }
            Self::Bubble(m, s, size) | Self::Text(m, s, size) => AnnotationMark::Text {
                id,
                text: s.clone(),
                rect: AnnotationRect {
                    x: (m.x - rect.x).into(),
                    y: (m.y - rect.y).into(),
                    width: m.w.into(),
                    height: m.h.into(),
                },
                color,
                background: TextBackground::Transparent,
                font_size: (*size).into(),
                label_direction: matches!(self, Self::Bubble(..)).then_some(LabelDirection::Left),
            },
            Self::BrushMask(p, blur) => AnnotationMark::Mosaic {
                id,
                points: p.iter().copied().map(point).collect(),
                brush_diameter: width * 6.,
                intensity: MosaicIntensity::Standard,
                shape: Some(MosaicShape::Brush),
                style: if *blur {
                    MosaicStyle::Blur
                } else {
                    MosaicStyle::Pixel
                },
            },
            Self::Mask(m, blur) => AnnotationMark::Mosaic {
                id,
                points: vec![point((m.x, m.y)), point((m.right(), m.bottom()))],
                brush_diameter: width * 6.,
                intensity: MosaicIntensity::Standard,
                style: if *blur {
                    MosaicStyle::Blur
                } else {
                    MosaicStyle::Pixel
                },
                shape: Some(MosaicShape::Rectangle),
            },
            Self::Line(a, b) => AnnotationMark::Line {
                id,
                start: point(*a),
                end: point(*b),
                color,
                width,
            },
            Self::Arrow(a, b) => AnnotationMark::Arrow {
                id,
                start: point(*a),
                end: point(*b),
                color,
                width,
            },
            Self::Ink(p) => AnnotationMark::Pen {
                id,
                points: p.iter().copied().map(point).collect(),
                color,
                width,
            },
        }
    }
}

#[test]
fn reversed_paths_at_retina_scale() {
    let r = PxRect::new(10, 15, 120, 90);
    let m = Mark::Arrow((110, 65), (10, 15));
    assert!(m.preview(r, 2.).starts_with("M50 25L0 0"));
    assert!(matches!(m.project(1.,r,4.),AnnotationMark::Arrow{end,..} if end.x==0. && end.y==0.));
    assert!(m.raster(r, 2.).is_some());
}

#[test]
fn retina_appearance_survives_projection_and_compositing() {
    let a = AnnotationAppearance {
        mosaic_shape: MosaicShape::Ellipse,
        mosaic_intensity: MosaicIntensity::Strong,
        mosaic_brush_diameter: 24,
        pen_width: 7,
        color_preset: AnnotationColor::Blue,
        callout_size: 32,
        label_direction: LabelDirection::Left,
        callout_style: CalloutStyle::Outline,
        watermark_rotation: 45,
        watermark_mode: WatermarkMode::Single,
        ..Default::default()
    };
    let r = PxRect::new(0, 0, 400, 240);
    let rect = PxRect::new(32, 40, 264, 120);
    let points = vec![(32, 40), (65, 72), (133, 70)];
    let marks = [
        Mark::Ink(points.clone()),
        Mark::Mask(rect, false),
        Mark::BrushMask(points, true),
        Mark::Label(rect, "Test".into(), 36., Some(1)),
        Mark::Label(rect, "QA".into(), 36., None),
        Mark::Bubble(rect, "Caption".into(), 24.),
    ]
    .map(|m| Mark::Styled(Box::new(m), a));
    let out = Export::crop(&image::RgbaImage::new(400, 240), r, &marks, 2.).unwrap();
    out.document.validate().unwrap();
    use AnnotationMark::*;
    let m = &out.document.marks;
    assert!(matches!(
        &m[5],
        Text {
            label_direction: Some(LabelDirection::Left),
            ..
        }
    ));
    assert!(matches!(
        &m[0],
        Pen {
            width: 14.,
            color: AnnotationColor::Blue,
            ..
        }
    ));
    assert!(matches!(
        &m[1],
        Mosaic {
            shape: Some(MosaicShape::Ellipse),
            intensity: MosaicIntensity::Strong,
            ..
        }
    ));
    assert!(
        matches!(&m[2],Mosaic{points,brush_diameter:48.,style:MosaicStyle::Blur,shape:Some(MosaicShape::Brush),..} if points.len()==3)
    );
    assert!(
        matches!(&m[3],Callout{center,label_rect,style:CalloutStyle::Outline,size:64.,..} if center.x>label_rect.x+label_rect.width)
    );
    assert!(matches!(
        &m[4],
        Watermark {
            rotation: 45.,
            mode: WatermarkMode::Single,
            ..
        }
    ));
}
