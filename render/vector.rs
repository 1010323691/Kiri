use super::*;
use std::fmt::Write;
pub type Point = (i32, i32);
#[derive(Clone, Debug)]
pub enum Mark {
    Box(PxRect),
    Text(PxRect, String, f32),
    Label(PxRect, String, f32, Option<u16>),
    Mask(PxRect, bool),
    Line(Point, Point),
    Arrow(Point, Point),
    Ink(Vec<Point>),
}
impl Mark {
    pub fn valid(&self) -> bool {
        match self {
            Self::Label(r, s, _, n) => {
                !r.is_empty()
                    && !s.trim().is_empty()
                    && (n.is_some() || s.encode_utf16().count() <= 512)
            }
            Self::Text(r, s, _) => !r.is_empty() && !s.trim().is_empty(),
            Self::Box(r) | Self::Mask(r, _) => !r.is_empty(),
            Self::Line(a, b) | Self::Arrow(a, b) => a != b,
            Self::Ink(p) => p.len() > 1,
        }
    }
    pub fn samples(&self) -> usize {
        match self {
            Self::Ink(points) => points.len(),
            _ => 0,
        }
    }
    fn path(&self, origin: PxRect, scale: f32, mut cmd: impl FnMut(char, f32, f32)) {
        let xy = |(x, y): Point| ((x - origin.x) as f32, (y - origin.y) as f32);
        match self {
            Self::Label(r, ..) | Self::Text(r, _, _) | Self::Box(r) | Self::Mask(r, _) => {
                let (x, y) = xy((r.x, r.y));
                let (right, bottom) = xy((r.right(), r.bottom()));
                cmd('M', x, y);
                cmd('L', right, y);
                cmd('L', right, bottom);
                cmd('L', x, bottom);
                cmd('Z', 0., 0.);
            }
            Self::Ink(points) => {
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
            Self::Text(m, s, size) => AnnotationMark::Text {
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
                label_direction: None,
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
