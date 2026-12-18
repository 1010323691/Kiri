use super::*;
use kiri_core::core::annotation::*;
use std::cell::Cell;
const COLORS: [AnnotationColor; 8] = [
    AnnotationColor::Cherry,
    AnnotationColor::Orange,
    AnnotationColor::Yellow,
    AnnotationColor::Mint,
    AnnotationColor::Blue,
    AnnotationColor::Violet,
    AnnotationColor::Black,
    AnnotationColor::White,
];
thread_local! {static STYLE:Cell<Option<AnnotationAppearance>>=const{Cell::new(None)};}
pub fn bind(brush: Brush<'_>) {
    let cfg = STYLE.get().or_else(|| {
        let path = settings::directory().join("annotation-native.json");
        std::fs::read(path)
            .ok()
            .and_then(|b| serde_json::from_slice::<AnnotationAppearance>(&b).ok())
            .map(AnnotationAppearance::normalized)
    });
    STYLE.set(Some(cfg.unwrap_or_default()));
    let a = cfg.unwrap_or_default();
    brush.set_tone(
        COLORS
            .iter()
            .position(|&c| c == a.color_preset)
            .unwrap_or_default() as _,
    );
    brush.set_weight(a.shape_width as _);
    brush.set_font_size(a.text_font_size as _);
    brush.set_intensity(match a.mosaic_intensity {
        MosaicIntensity::Soft => 0,
        MosaicIntensity::Standard => 1,
        MosaicIntensity::Strong => 2,
    });
    brush.set_opacity_percent(a.watermark_opacity as _);
    brush.set_dark(a.text_background_style == TextBackground::Dark);
    brush.set_pen(a.pen_width as _);
    brush.set_diameter(a.mosaic_brush_diameter as _);
    brush.set_badge(a.callout_size as _);
    brush.set_stamp_size(a.watermark_font_size as _);
    brush.set_rotation(a.watermark_rotation as _);
    brush.set_gap(a.watermark_spacing as _);
    brush.set_mask(match a.mosaic_shape {
        MosaicShape::Rectangle => 0,
        MosaicShape::Ellipse => 1,
        MosaicShape::Brush => 2,
    });
    brush.set_outline((a.callout_style == CalloutStyle::Outline) as _);
    brush.set_side((a.label_direction == LabelDirection::Right) as _);
    brush.set_stamp_tone(
        COLORS
            .iter()
            .position(|&c| c == a.watermark_color)
            .unwrap_or_default() as _,
    );
    brush.set_tile((a.watermark_mode == WatermarkMode::Tiled) as _);
    brush.on_adjust(|field, v| {
        let mut a = STYLE.get().unwrap_or_default();
        match field.as_str() {
            "tone" => a.color_preset = COLORS[v.clamp(0, 7) as usize],
            "stamp-tone" => a.watermark_color = COLORS[v.clamp(0, 7) as usize],
            "weight" => a.shape_width = v as _,
            "pen" => a.pen_width = v as _,
            "diameter" => a.mosaic_brush_diameter = v as _,
            "badge" => a.callout_size = v as _,
            "font-size" => a.text_font_size = v as _,
            "stamp-size" => a.watermark_font_size = v as _,
            "rotation" => a.watermark_rotation = v as _,
            "gap" => a.watermark_spacing = v as _,
            "opacity-percent" => a.watermark_opacity = v as _,
            "outline" => {
                a.callout_style = if v == 1 {
                    CalloutStyle::Outline
                } else {
                    CalloutStyle::Filled
                }
            }
            "side" => {
                a.label_direction = if v == 1 {
                    LabelDirection::Right
                } else {
                    LabelDirection::Left
                }
            }
            "tile" => {
                a.watermark_mode = if v == 1 {
                    WatermarkMode::Tiled
                } else {
                    WatermarkMode::Single
                }
            }
            "dark" => {
                a.text_background_style = if v == 1 {
                    TextBackground::Dark
                } else {
                    TextBackground::Transparent
                }
            }
            "intensity" => {
                a.mosaic_intensity = match v {
                    0 => MosaicIntensity::Soft,
                    2 => MosaicIntensity::Strong,
                    _ => MosaicIntensity::Standard,
                }
            }
            "mask" => {
                a.mosaic_shape = match v {
                    0 => MosaicShape::Rectangle,
                    1 => MosaicShape::Ellipse,
                    _ => MosaicShape::Brush,
                }
            }
            "blur" => {
                a.mosaic_style = if v == 1 {
                    MosaicStyle::Blur
                } else {
                    MosaicStyle::Pixel
                }
            }
            _ => return,
        }
        let a = a.normalized();
        STYLE.set(Some(a));
        let dir = settings::directory();
        if dir.as_os_str().is_empty() {
            return;
        }
        library::send(move |_| {
            let mut f = tempfile::NamedTempFile::new_in(&dir)?;
            serde_json::to_writer(&mut f, &a)?;
            f.persist(dir.join("annotation-native.json"))?;
            Ok(())
        });
    });
}
pub fn styled(mark: Mark) -> Mark {
    if let Some(a) = STYLE.get() {
        Mark::Styled(Box::new(mark), a)
    } else {
        mark
    }
}
