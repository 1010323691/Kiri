use super::*;
use cosmic_text::{Attrs, Buffer, Color, FontSystem, Metrics, Shaping, SwashCache};
use image::Pixel;
use std::sync::{Mutex, OnceLock};

pub fn draw(frame: &mut RgbaImage, rect: PxRect, text: &str, size: f32) -> Result<()> {
    draw_color(frame, rect, text, size, [237, 54, 75])
}
pub fn draw_color(
    frame: &mut RgbaImage,
    rect: PxRect,
    text: &str,
    size: f32,
    [r, g, b]: [u8; 3],
) -> Result<()> {
    static FONTS: OnceLock<Mutex<FontSystem>> = OnceLock::new();
    ensure!(
        rect.clamp_to(frame.width() as _, frame.height() as _) == rect && !rect.is_empty(),
        "Invalid text bounds"
    );
    let mut fonts = FONTS
        .get_or_init(|| Mutex::new(FontSystem::new()))
        .lock()
        .map_err(|_| anyhow::anyhow!("Font system unavailable"))?;
    let mut buffer = Buffer::new(&mut fonts, Metrics::new(size, size * 1.25));
    let mut layout = buffer.borrow_with(&mut fonts);
    layout.set_size(Some(rect.w as f32), Some(rect.h as f32));
    layout.set_text(text, &Attrs::new(), Shaping::Advanced);
    layout.shape_until_scroll(true);
    // Keep glyph pixels local to the current render, even after many size changes.
    layout.draw(
        &mut SwashCache::new(),
        Color::rgb(r, g, b),
        |x, y, w, h, c| {
            for dy in y.max(0)..(y + h as i32).min(rect.h) {
                for dx in x.max(0)..(x + w as i32).min(rect.w) {
                    frame
                        .get_pixel_mut((rect.x + dx) as _, (rect.y + dy) as _)
                        .blend(&image::Rgba([c.r(), c.g(), c.b(), c.a()]));
                }
            }
        },
    );
    Ok(())
}

#[test]
fn multiline_text_is_clipped_and_editable() {
    let src = RgbaImage::from_pixel(240, 120, image::Rgba([255; 4]));
    let mark = Mark::Text(PxRect::new(24, 16, 140, 84), "文字\nKiri".into(), 24.);
    let out = Export::crop(&src, PxRect::new(8, 8, 210, 110), &[mark], 1.).unwrap();
    assert!(matches!(&out.document.marks[0],AnnotationMark::Text{text,..} if text=="文字\nKiri"));
    let changed = out
        .rendered
        .enumerate_pixels()
        .filter(|(_, _, p)| p[1] < 255)
        .map(|(x, y, _)| (x, y))
        .collect::<Vec<_>>();
    assert!(changed.iter().any(|&(_, y)| y < 38));
    assert!(changed.iter().any(|&(_, y)| y >= 38));
    assert!(
        changed
            .iter()
            .all(|&(x, y)| (16..156).contains(&x) && (8..92).contains(&y))
    );
}
