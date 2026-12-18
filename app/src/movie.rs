mod layers;
use super::*;
use anyhow::Result;
use anyhow::{Context, ensure};
use kiri_core::core::annotation::AnnotationPixelSize;
use kiri_core::core::{asset::CaptureAsset, video_project::*};
use layers::*;
use std::path::PathBuf;

#[derive(Clone)]
struct Timeline {
    project: VideoProject,
    undo: Vec<VideoEdit>,
}
impl Timeline {
    fn index(&self) -> usize {
        let t = self.project.playhead;
        let segments = &self.project.edit.segments;
        segments
            .iter()
            .position(|s| t >= s.start && t < s.end)
            .or_else(|| segments.iter().position(|s| t == s.end))
            .unwrap_or(0)
    }
    fn effect(&mut self, tool: i32, [x, y, w, h]: [f64; 4], start: f64, end: f64) -> Result<()> {
        use ProjectEffectKind::*;
        let (kind, mask_style) = match tool {
            0 => (Mask, Some(ProjectMaskStyle::Solid)),
            1 => (Mask, Some(ProjectMaskStyle::Blur)),
            2 => (Mask, Some(ProjectMaskStyle::Pixelate)),
            3 => (Zoom, None),
            4 => (Spotlight, None),
            5 => (Frame, None),
            6 => (Fade, None),
            _ => anyhow::bail!("无效效果"),
        };
        let (x, y, width, height) = match kind {
            Frame | Fade => (0., 0., 1., 1.),
            Zoom => {
                let v = w.max(h);
                (
                    (x + (w - v) / 2.).clamp(0., 1. - v),
                    (y + (h - v) / 2.).clamp(0., 1. - v),
                    v,
                    v,
                )
            }
            _ => (x, y, w, h),
        };
        let mut next = self.project.clone();
        next.edit.effects.push(ProjectEffect {
            id: uuid::Uuid::new_v4().to_string(),
            kind,
            start,
            end,
            x,
            y,
            width,
            height,
            mask_style,
            strength: Some(0.55),
            transition: Some(if matches!(kind, Zoom | Fade) { 0.3 } else { 0. }),
            color: Some(if kind == Frame { 0x172334 } else { 0 }),
            layer: None,
        });
        next.validate().context("选区太小或同类镜头效果时间重叠")?;
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push(self.project.edit.clone());
        self.project = next;
        Ok(())
    }
    fn change(&mut self, key: &str) -> Result<()> {
        if key == "undo" {
            self.project.edit = self.undo.pop().context("没有可撤销的操作")?;
            return Ok(());
        }
        let mut next = self.project.clone();
        let idx = self.index();
        let t = next.playhead;
        let segments = &mut next.edit.segments;
        let mut current = segments[idx].clone();
        match key {
            "remove-effect" => {
                next.edit.effects.pop().context("没有效果")?;
            }
            "split" => {
                ensure!(
                    t - current.start >= 0.05 && current.end - t >= 0.05,
                    "切分点需要在片段内部"
                );
                segments[idx].end = t;
                current.start = t;
                segments.insert(idx + 1, current);
            }
            "in" => segments[idx].start = t,
            "out" => segments[idx].end = t,
            "earlier" if idx > 0 => segments.swap(idx, idx - 1),
            "later" if idx + 1 < segments.len() => segments.swap(idx, idx + 1),
            "remove" if segments.len() > 1 => {
                segments.remove(idx);
                next.playhead = segments[idx.min(segments.len() - 1)].start;
            }
            "speed" => {
                let speeds = [0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4.];
                segments[idx].speed = Some(
                    speeds
                        .into_iter()
                        .find(|v| *v > current.speed.unwrap_or(1.))
                        .unwrap_or(0.25),
                );
            }
            _ => anyhow::bail!("当前片段无法执行此操作"),
        }
        next.validate()?;
        if self.undo.len() >= 64 {
            self.undo.remove(0);
        }
        self.undo.push(self.project.edit.clone());
        self.project = next;
        Ok(())
    }
}
mod native;
pub use native::{action, can_leave, close, open, reorder, seek, visibility};

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn split_reorder_undo_and_reject_invalid_trim() {
        let mut timeline = Timeline {
            project: VideoProject {
                schema_version: 1,
                source_size: AnnotationPixelSize {
                    width: 640,
                    height: 360,
                },
                source_duration: 10.,
                edit: VideoEdit {
                    segments: vec![ProjectSegment {
                        start: 0.,
                        end: 10.,
                        speed: None,
                    }],
                    effects: vec![],
                    annotations: vec![],
                    stickers: vec![],
                },
                preset: VideoProjectPreset::Original,
                playhead: 4.,
            },
            undo: vec![],
        };
        timeline.change("split").unwrap();
        timeline.change("earlier").unwrap();
        assert_eq!(timeline.project.edit.segments[0].start, 4.);
        timeline.change("speed").unwrap();
        assert_eq!(timeline.project.edit.segments[0].speed, Some(1.25));
        timeline.change("undo").unwrap();
        let before = timeline.project.clone();
        assert!(timeline.change("out").is_err());
        assert_eq!(timeline.project, before);
        timeline.change("undo").unwrap();
        timeline.change("undo").unwrap();
        assert_eq!(timeline.project.edit.segments.len(), 1);
        timeline.effect(0, [0.2, 0.1, 0.4, 0.5], 0., 1.).unwrap();
        timeline.effect(3, [0.6, 0.1, 0.1, 0.6], 0., 1.).unwrap();
        assert!(timeline.effect(3, [0., 0., 0.1, 0.3], 0., 1.).is_err());
        assert_eq!(timeline.project.edit.effects.len(), 2);
        timeline.change("undo").unwrap();
        assert_eq!(timeline.project.edit.effects.len(), 1);
    }
}
