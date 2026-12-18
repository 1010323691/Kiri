use super::*;
#[cfg(any(target_os = "macos", test))]
use anyhow::{Context, ensure};
use anyhow::{Result, bail};
#[cfg(any(target_os = "macos", test))]
use kiri_core::core::annotation::AnnotationPixelSize;
use kiri_core::core::{asset::CaptureAsset, video_project::*};
use std::path::PathBuf;

#[cfg(any(target_os = "macos", test))]
#[derive(Clone)]
struct Timeline {
    project: VideoProject,
    undo: Vec<VideoEdit>,
}
#[cfg(any(target_os = "macos", test))]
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
                let speeds = [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4., 6., 8.];
                segments[idx].speed = Some(
                    speeds
                        .into_iter()
                        .find(|v| *v > current.speed.unwrap_or(1.))
                        .unwrap_or(0.1),
                );
            }
            _ => bail!("当前片段无法执行此操作"),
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
#[cfg(target_os = "macos")]
#[path = "../../platform/macos/movie.rs"]
mod native;
#[cfg(target_os = "macos")]
pub use native::{action, can_leave, close, open, seek, visibility};
#[cfg(not(target_os = "macos"))]
mod native {
    use super::*;
    pub fn open(_: &Library, _: PathBuf, _: CaptureAsset, _: VideoProjectSnapshot) -> Result<()> {
        bail!("本平台暂未接入原生媒体后端")
    }
    pub fn close() {}
    pub fn visibility(_: bool) {}
    pub fn can_leave() -> bool {
        true
    }
    pub fn seek(_: &Library, _: f32, _: bool) {}
    pub fn action(_: &Library, _: &str) -> Result<()> {
        bail!("本平台暂未接入原生媒体后端")
    }
}
#[cfg(not(target_os = "macos"))]
pub use native::{action, can_leave, close, open, seek, visibility};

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
    }
}
