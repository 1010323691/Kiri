pub mod layer;
mod text;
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
pub fn png(image: &RgbaImage) -> Result<Vec<u8>> {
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

        let mut paint = Paint::default();
        paint.set_color_rgba8(237, 54, 75, 255);
        let stroke = Stroke {
            width: 2. * scale,
            ..Default::default()
        };
        for (i, m) in marks.iter().enumerate() {
            if let Mark::Bubble(..) | Mark::Label(..) | Mark::Styled(..) = m {
                ensure!(m.valid(), "标注内容或范围无效");
                layer::composite(
                    &mut rendered,
                    &m.project((i + 1) as f64, rect, stroke.width.into()),
                )?;
            } else if let Mark::Text(r, s, size) = m {
                text::draw(
                    &mut rendered,
                    PxRect::new(r.x - rect.x, r.y - rect.y, r.w, r.h),
                    s,
                    *size,
                )?;
            } else if let Mark::Mask(region, blur) = m {
                let local = PxRect::new(region.x - rect.x, region.y - rect.y, region.w, region.h);
                ensure!(
                    local.clamp_to(w as _, h as _) == local && !local.is_empty(),
                    "Invalid mask"
                );
                let (x, y, mw, mh) = (
                    local.x as u32,
                    local.y as u32,
                    local.w as u32,
                    local.h as u32,
                );
                let area = image::imageops::crop_imm(&rendered, x, y, mw, mh);
                let size = (12. * scale).round().max(1.) as u32;
                let patch = if *blur {
                    image::imageops::fast_blur(&area.to_image(), size as f32 * 0.65)
                } else {
                    let tiles =
                        image::imageops::thumbnail(&*area, mw.div_ceil(size), mh.div_ceil(size));
                    image::imageops::resize(&tiles, mw, mh, image::imageops::FilterType::Nearest)
                };
                image::imageops::replace(&mut rendered, &patch, x.into(), y.into());
            } else {
                let Some(path) = m.raster(rect, scale) else {
                    continue;
                };
                let mut surface = PixmapMut::from_bytes(rendered.as_mut(), w, h).unwrap();
                surface.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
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
        self.persist(library).map(|_| ())
    }
    pub fn persist(
        &self,
        library: &mut AssetLibrary,
    ) -> Result<kiri_core::core::asset::CaptureAsset> {
        let (w, h) = (self.source.width() as i64, self.source.height() as i64);
        let data = png(&self.rendered)?;
        let saved = if self.document.has_marks() {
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
            )?
        } else {
            library.import_data(&data, CaptureKind::Image, "png", w, h, None, None, None)?
        };
        Ok(saved)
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

#[test]
fn masks_stay_in_crop_and_roundtrip_as_editable_shapes() {
    let src = RgbaImage::from_fn(160, 96, |x, y| {
        image::Rgba([((x + y) % 2 * 255) as u8, 0, 0, 255])
    });
    for blur in [false, true] {
        let out = Export::crop(
            &src,
            PxRect::new(12, 16, 110, 68),
            &[Mark::Mask(PxRect::new(20, 24, 72, 56), blur)],
            2.,
        )
        .unwrap();
        assert_ne!(out.rendered.get_pixel(35, 35), out.source.get_pixel(35, 35));
        assert_eq!(out.rendered.get_pixel(7, 20), out.source.get_pixel(7, 20));
        let doc =
            AnnotationDocument::from_json(&serde_json::to_string(&out.document).unwrap()).unwrap();
        assert!(
            matches!(&doc.marks[0],AnnotationMark::Mosaic{points,shape:Some(MosaicShape::Rectangle),..} if points[0].x==8. && points[1].y==64.)
        );
    }
}
