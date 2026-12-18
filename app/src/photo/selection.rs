use super::*;

fn bounds(mark: &Mark) -> PxRect {
    match mark.base() {
        Mark::Box(r)
        | Mark::Text(r, ..)
        | Mark::Bubble(r, ..)
        | Mark::Label(r, ..)
        | Mark::Mask(r, _) => *r,
        Mark::Arrow(a, b) | Mark::Line(a, b) => PxRect::from_corners(*a, *b),
        Mark::Ink(v) | Mark::BrushMask(v, _) => {
            let mut lo = v[0];
            let mut hi = lo;
            for &(x, y) in v {
                lo = (lo.0.min(x), lo.1.min(y));
                hi = (hi.0.max(x), hi.1.max(y));
            }
            PxRect::from_corners(lo, hi)
        }
        Mark::Styled(inner, _) => bounds(inner),
    }
}

fn shift(m: &mut Mark, dx: i32, dy: i32) {
    let offset = |p: &mut (i32, i32)| {
        p.0 += dx;
        p.1 += dy;
    };
    match m {
        Mark::Styled(inner, _) => shift(inner, dx, dy),
        Mark::Box(r)
        | Mark::Text(r, ..)
        | Mark::Bubble(r, ..)
        | Mark::Label(r, ..)
        | Mark::Mask(r, _) => {
            r.x += dx;
            r.y += dy;
        }
        Mark::Line(a, b) | Mark::Arrow(a, b) => {
            offset(a);
            offset(b);
        }
        Mark::Ink(v) | Mark::BrushMask(v, _) => v.iter_mut().for_each(offset),
    }
}
fn near(a: (i32, i32), b: (i32, i32), p: (i32, i32), pad: i32) -> bool {
    let (x, y) = ((p.0 - a.0) as f64, (p.1 - a.1) as f64);
    let (u, v) = ((b.0 - a.0) as f64, (b.1 - a.1) as f64);
    let t = ((x * u + y * v) / (u * u + v * v).max(1.)).clamp(0., 1.);
    (x - u * t).hypot(y - v * t) <= pad as f64
}
fn hit(m: &Mark, p: (i32, i32), pad: i32) -> bool {
    match m.base() {
        Mark::Line(a, b) | Mark::Arrow(a, b) => near(*a, *b, p, pad),
        Mark::Ink(v) | Mark::BrushMask(v, _) => v.windows(2).any(|w| near(w[0], w[1], p, pad)),
        _ => {
            let r = bounds(m);
            p.0 >= r.x - pad && p.0 <= r.x + r.w + pad && p.1 >= r.y - pad && p.1 <= r.y + r.h + pad
        }
    }
}

impl Sheet {
    pub(super) fn visible_marks(&self) -> Vec<(usize, &Mark)> {
        let mut slots = vec![None; self.edits.len()];
        for (i, e) in self.edits.iter().enumerate() {
            match e {
                Edit::Draw(m) => slots[i] = Some(m),
                Edit::Update(j, m) => slots[*j] = m.as_ref(),
                _ => (),
            }
        }
        slots
            .into_iter()
            .enumerate()
            .filter_map(|(i, m)| Some((i, m?)))
            .collect()
    }
}
fn outline(ui: &Photo, r: PxRect, frame: PxRect) {
    ui.set_sx((r.x - frame.x) as f32 / frame.w as f32);
    ui.set_sy((r.y - frame.y) as f32 / frame.h as f32);
    ui.set_sw(r.w as f32 / frame.w as f32);
    ui.set_sh(r.h as f32 / frame.h as f32);
}
pub(super) fn pick(ui: &Photo, s: &Sheet, p: (i32, i32)) {
    ui.set_selected_id(-1);
    for (i, m) in s.visible_marks().into_iter().rev() {
        if hit(m, p, (6. * s.scale) as i32) {
            ui.set_selected_id(i as i32);
            outline(ui, bounds(m), s.rect());
            return;
        }
    }
    for (index, i) in s.remaining().into_iter().enumerate().rev() {
        if let Some(m) = geometry(s, i)
            && hit(&m, p, (6. * s.scale) as i32)
        {
            ui.set_selected_id((SAVED + i) as i32);
            ui.set_old_index(index as i32);
            outline(ui, bounds(&m), s.rect());
            return;
        }
    }
}
pub(super) fn translate(ui: &Photo, s: &mut Sheet, from: (i32, i32), to: (i32, i32)) -> Option<()> {
    let i = ui.get_selected_id() as usize;
    let mut m = if i >= SAVED {
        geometry(s, i - SAVED)?
    } else {
        s.visible_marks()
            .into_iter()
            .find(|(id, _)| *id == i)?
            .1
            .clone()
    };
    let f = s.rect();
    let r = bounds(&m);
    let dx = (to.0 - from.0).clamp(f.x - r.x, (f.x + f.w - r.x - r.w).max(f.x - r.x));
    let dy = (to.1 - from.1).clamp(f.y - r.y, (f.y + f.h - r.y - r.h).max(f.y - r.y));
    if dx == 0 && dy == 0 {
        return None;
    }
    shift(&mut m, dx, dy);
    outline(ui, bounds(&m), f);
    if i >= SAVED {
        s.edits.push(Edit::Shift(i - SAVED, dx, dy));
    } else {
        s.edits.push(Edit::Update(i, Some(m)));
    }
    Some(())
}

#[test]
fn line_hit_and_translation() {
    let mut m = Mark::Line((10, 20), (50, 60));
    assert!(hit(&m, (30, 41), 3));
    assert!(!hit(&m, (30, 31), 3));
    assert!(!hit(&m, (10, 60), 3));
    shift(&mut m, -5, 10);
    assert!(matches!(m, Mark::Line((5, 30), (45, 70))));
}

use kiri_core::core::annotation::{AnnotationMark as A, AnnotationPoint, AnnotationRect};
pub(super) const SAVED: usize = 1 << 30;

pub(super) fn offset(mark: &mut A, x: i32, y: i32) {
    let point = |p: &mut AnnotationPoint| {
        p.x += x as f64;
        p.y += y as f64;
    };
    let rect = |r: &mut AnnotationRect| {
        r.x += x as f64;
        r.y += y as f64;
    };
    match mark {
        A::Text { rect: r, .. } | A::Rectangle { rect: r, .. } | A::Watermark { rect: r, .. } => {
            rect(r)
        }
        A::Callout {
            center, label_rect, ..
        } => {
            point(center);
            rect(label_rect);
        }
        A::Line { start, end, .. } | A::Arrow { start, end, .. } => {
            point(start);
            point(end);
        }
        A::Pen { points, .. } | A::Mosaic { points, .. } => points.iter_mut().for_each(point),
    }
}
fn geometry(s: &Sheet, i: usize) -> Option<Mark> {
    let pos = |p: &AnnotationPoint| (p.x.round() as i32, p.y.round() as i32);
    let rect = |r: &AnnotationRect| {
        PxRect::new(
            r.x.round() as i32,
            r.y.round() as i32,
            r.width.round() as i32,
            r.height.round() as i32,
        )
    };
    let mut m = match s.old.as_ref()?.marks.get(i)? {
        A::Text { rect: r, .. } | A::Rectangle { rect: r, .. } | A::Watermark { rect: r, .. } => {
            Mark::Box(rect(r))
        }
        A::Callout {
            center, label_rect, ..
        } => {
            let r = rect(label_rect);
            let (x, y) = pos(center);
            Mark::Box(PxRect::from_corners(
                (r.x.min(x), r.y.min(y)),
                (r.right().max(x), r.bottom().max(y)),
            ))
        }
        A::Line { start, end, .. } | A::Arrow { start, end, .. } => {
            Mark::Line(pos(start), pos(end))
        }
        A::Pen { points, .. } | A::Mosaic { points, .. } if !points.is_empty() => {
            Mark::Ink(points.iter().map(pos).collect())
        }
        _ => return None,
    };
    for e in &s.edits {
        if let Edit::Shift(index, x, y) = e
            && *index == i
        {
            shift(&mut m, *x, *y);
        }
    }
    Some(m)
}
