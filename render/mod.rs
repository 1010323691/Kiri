mod vector;
use anyhow::{Result, ensure};
use image::{ImageFormat, RgbaImage};
use kiri_core::{
    core::{annotation::*, asset::CaptureKind, library::AssetLibrary},
    geom::PxRect,
};
use std::io::Cursor;
use tiny_skia::{Paint, PathBuilder, PixmapMut, Stroke, Transform};
pub use vector::Mark;

pub struct Export {
    pub source: RgbaImage,
    pub rendered: RgbaImage,
    pub document: AnnotationDocument,
}
fn png(image: &RgbaImage) -> Result<Vec<u8>> {
    let mut bytes = Cursor::new(Vec::new());
    image.write_to(&mut bytes, ImageFormat::Png)?;
    Ok(bytes.into_inner())
}
impl Export {
    pub fn crop(frame: &RgbaImage, rect: PxRect, marks: &[Mark], scale: f32) -> Result<Self> {
        ensure!(
            !rect.is_empty() && rect.clamp_to(frame.width() as _, frame.height() as _) == rect,
            "Invalid crop"
        );
        let (w, h) = (rect.w as u32, rect.h as u32);
        let source = image::imageops::crop_imm(frame, rect.x as _, rect.y as _, w, h).to_image();
        let mut rendered = source.clone();
        let mut document = AnnotationDocument {
            schema_version: ANNOTATION_SCHEMA_VERSION,
            canvas: AnnotationSize {
                width: w.into(),
                height: h.into(),
            },
            source_pixels: AnnotationPixelSize {
                width: w,
                height: h,
            },
            marks: Vec::new(),
        };
        let mut surface = PixmapMut::from_bytes(rendered.as_mut(), w, h).unwrap();
        let mut paint = Paint::default();
        paint.set_color_rgba8(237, 54, 75, 255);
        let stroke = Stroke {
            width: 2. * scale,
            ..Default::default()
        };
        for (i, m) in marks.iter().enumerate() {
            let Some(path) = m.raster(rect, scale) else {
                continue;
            };
            surface.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            document
                .marks
                .push(m.project((i + 1) as f64, rect, stroke.width.into()));
        }
        document.validate().map_err(anyhow::Error::msg)?;
        Ok(Self {
            source,
            rendered,
            document,
        })
    }
    pub fn save(&self, library: &mut AssetLibrary) -> Result<()> {
        let (w, h) = (self.source.width() as i64, self.source.height() as i64);
        let data = png(&self.rendered)?;
        if self.document.has_marks() {
            library.import_data_with_annotation_project(
                &data,
                CaptureKind::Image,
                "png",
                w,
                h,
                None,
                None,
                None,
                &png(&self.source)?,
                &serde_json::to_value(&self.document)?,
            )?;
        } else {
            library.import_data(&data, CaptureKind::Image, "png", w, h, None, None, None)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn saves_editable_crop_in_disposable_library() {
        let dir = tempfile::tempdir().unwrap();
        let mut lib = AssetLibrary::open(dir.path().to_owned()).unwrap();
        let frame = RgbaImage::from_pixel(128, 128, image::Rgba([255; 4]));
        let out = Export::crop(
            &frame,
            PxRect::new(12, 12, 64, 64),
            &[
                Mark::Box(PxRect::new(24, 24, 16, 16)),
                Mark::Line((20, 40), (60, 40)),
                Mark::Arrow((62, 65), (20, 55)),
                Mark::Ink(vec![(17, 17), (20, 21), (45, 43)]),
            ],
            2.,
        )
        .unwrap();
        assert_eq!(out.rendered.get_pixel(12, 12).0, [237, 54, 75, 255]);
        assert_eq!(out.source.get_pixel(12, 12).0, [255; 4]);
        out.save(&mut lib).unwrap();
        drop(lib);
        let reopened = AssetLibrary::open_existing(dir.path().to_owned()).unwrap();
        let assets = reopened.all_assets(false);
        assert_eq!(assets.len(), 1);
        let asset = &assets[0];
        let snapshot = reopened.load_editor_snapshot(&asset.id).unwrap();
        let document: AnnotationDocument =
            serde_json::from_value(snapshot.document.unwrap()).unwrap();
        assert_eq!(document, out.document);
        assert_eq!(
            image::load_from_memory(&snapshot.source)
                .unwrap()
                .to_rgba8(),
            out.source
        );
        assert_eq!(
            image::open(reopened.asset_url(asset)).unwrap().to_rgba8(),
            out.rendered
        );
    }
}
