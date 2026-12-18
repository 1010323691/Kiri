use super::*;
use kiri_core::core::asset::CaptureKind;
#[cfg(target_os = "linux")]
use kiri_desktop::linux_media as media;
#[cfg(target_os = "macos")]
use kiri_desktop::macos_media as media;
use kiri_desktop::{gif::GifControl, video_export::*};
#[cfg(target_os = "macos")]
#[path = "../../../platform/macos/movie.rs"]
mod playback;
#[cfg(windows)]
#[path = "../../../platform/windows/movie.rs"]
mod playback;
#[cfg(target_os = "linux")]
#[path = "../../../platform/linux/movie.rs"]
mod playback;
use playback::*;
struct Editor {
    id: uuid::Uuid,
    source: PathBuf,
    revision: String,
    timeline: Timeline,
    dirty: bool,
    hidden: bool,
    dragging: bool,
    active: usize,
    _clock: slint::Timer,
}
thread_local! {
    static EDITOR:RefCell<Option<Editor>>=const{RefCell::new(None)};
    static EXPORT:RefCell<Option<(ExportControl,GifControl)>>=const{RefCell::new(None)};
}
pub fn close() {
    EDITOR.with_borrow_mut(|s| {
        s.take();
    });
    unsafe {
        kiri_video_close();
    }
}
pub fn can_leave() -> bool {
    if !EDITOR.with_borrow(|s| s.as_ref().is_some_and(|e| e.dirty)) {
        return true;
    }
    rfd::MessageDialog::new()
        .set_title("未保存的剪辑")
        .set_description("放弃当前更改？")
        .set_buttons(rfd::MessageButtons::YesNo)
        .show()
        == rfd::MessageDialogResult::Yes
}
pub fn visibility(show: bool) {
    EDITOR.with_borrow_mut(|s| {
        if let Some(e) = s {
            e.hidden = !show;
        }
    });
}
fn update(ui: &Library, e: &Editor) {
    let i = e.timeline.index();
    let edit = &e.timeline.project.edit;
    let seg = &edit.segments[i];
    ui.set_clip_info(
        format!(
            "片段 {}/{}    {:.2} – {:.2} s    {}×{}",
            i + 1,
            edit.segments.len(),
            seg.start,
            seg.end,
            seg.speed.unwrap_or(1.),
            if e.dirty { "  •" } else { "" }
        )
        .into(),
    );
}
pub fn open(
    ui: &Library,
    source: PathBuf,
    a: CaptureAsset,
    snap: VideoProjectSnapshot,
) -> Result<()> {
    let duration = a.duration.context("视频时长不可用")?;
    ensure!(duration > 0., "视频时长无效");
    let mut project = snap.project.unwrap_or(VideoProject {
        schema_version: 1,
        source_size: AnnotationPixelSize {
            width: a.pixel_width as _,
            height: a.pixel_height as _,
        },
        source_duration: duration,
        edit: VideoEdit {
            segments: vec![],
            effects: vec![],
            annotations: vec![],
            stickers: vec![],
        },
        preset: VideoProjectPreset::Original,
        playhead: 0.,
    });
    let editable = snap.state != VideoProjectState::Invalid
        && (cfg!(target_os = "macos")
            || (project.edit.effects.is_empty()
                && project.edit.annotations.is_empty()
                && project.edit.stickers.is_empty()));
    if !editable {
        ui.set_info("只读工程 · 原始视频含未支持的编辑数据，已停止预览和覆盖".into());
        ui.set_editing(false);
        ui.set_movie(false);
        return Ok(());
    }
    if project.edit.segments.is_empty() {
        project.edit.segments.push(ProjectSegment {
            start: 0.,
            end: duration,
            speed: None,
        });
    }
    project.validate()?;
    attach(ui, &source, &project)?;
    ui.set_aspect(a.pixel_width as f32 / a.pixel_height.max(1) as f32);
    ui.set_native_effects(cfg!(target_os = "macos"));
    ui.set_fx_tool(0);
    ui.set_fx_text("".into());
    ui.set_layer_index(0);
    labels(ui, &project);
    ui.set_preset(match project.preset {
        VideoProjectPreset::Original => 0,
        VideoProjectPreset::Share => 1,
        VideoProjectPreset::Small => 2,
    });
    ui.set_watch(1.);
    ui.set_duration(duration as _);
    ui.set_position(project.playhead as _);
    ui.set_playing(false);
    ui.set_editing(true);
    let clock = slint::Timer::default();
    let weak = ui.as_weak();
    clock.start(
        slint::TimerMode::Repeated,
        std::time::Duration::from_millis(33),
        move || {
            let Some(ui) = weak.upgrade() else {
                return;
            };
            EDITOR.with_borrow_mut(|s| {
                let Some(e) = s else {
                    return;
                };
                unsafe {
                    kiri_video_layout(
                        ui.get_vx().into(),
                        ui.get_vy().into(),
                        ui.get_vw().into(),
                        ui.get_vh().into(),
                        e.hidden || ui.get_settings(),
                    )
                };
                if e.dragging {
                    return;
                }
                let position = unsafe { kiri_video_time() };
                if position == -2. {
                    ui.set_info("视频解码失败".into());
                    ui.set_playing(false);
                    return;
                }
                if position < 0. || !position.is_finite() || !ui.get_playing() {
                    return;
                }
                let segs = &e.timeline.project.edit.segments;
                if position >= segs[e.active].end - 0.005 {
                    if e.active + 1 >= segs.len() {
                        unsafe { kiri_video_rate(0.) };
                        ui.set_playing(false);
                        e.timeline.project.playhead = segs[e.active].end;
                    } else {
                        e.active += 1;
                        let seg = &segs[e.active];
                        e.timeline.project.playhead = seg.start;
                        unsafe {
                            kiri_video_seek(seg.start, true);
                            kiri_video_rate(seg.speed.unwrap_or(1.) as f32 * ui.get_watch());
                        }
                    }
                } else {
                    e.timeline.project.playhead = position.min(duration);
                }
                ui.set_position(e.timeline.project.playhead as _);
                update(&ui, e);
            });
        },
    );
    unsafe {
        kiri_video_seek(project.playhead, true);
    }
    let e = Editor {
        id: a.id,
        source,
        revision: snap.revision,
        timeline: Timeline {
            project,
            undo: vec![],
        },
        dirty: false,
        hidden: false,
        dragging: false,
        active: 0,
        _clock: clock,
    };
    update(ui, &e);
    EDITOR.with_borrow_mut(|s| *s = Some(e));
    Ok(())
}
pub fn seek(ui: &Library, t: f32, exact: bool) {
    EDITOR.with_borrow_mut(|s| {
        let Some(e) = s else {
            return;
        };
        let t = (t as f64).clamp(0., e.timeline.project.source_duration);
        e.timeline.project.playhead = t;
        e.dragging = !exact;
        e.active = e.timeline.index();
        unsafe {
            kiri_video_seek(t, exact);
            if exact && ui.get_playing() {
                kiri_video_rate(
                    e.timeline.project.edit.segments[e.active]
                        .speed
                        .unwrap_or(1.) as f32
                        * ui.get_watch(),
                );
            }
        }
        ui.set_position(t as _);
        update(ui, e);
    });
}
pub fn action(ui: &Library, key: &str) -> Result<()> {
    if key == "apply-effect" && ui.get_fx_tool() == 10 {
        let Some(path) = rfd::FileDialog::new()
            .add_filter("PNG", &["png"])
            .pick_file()
        else {
            return Ok(());
        };
        let weak = ui.as_weak();
        let id = ui.get_uid();
        let position = ui.get_position();
        let bounds = [ui.get_fx_x(), ui.get_fx_y(), ui.get_fx_w(), ui.get_fx_h()];
        std::thread::spawn(move || {
            let result = load_sticker(path);
            let _ = weak.upgrade_in_event_loop(move |ui| {
                if ui.get_uid() != id
                    || ui.get_fx_tool() != 10
                    || ui.get_position() != position
                    || bounds != [ui.get_fx_x(), ui.get_fx_y(), ui.get_fx_w(), ui.get_fx_h()]
                {
                    return;
                }
                if let Err(e) = result.and_then(|data| execute(&ui, "apply-effect", Some(data))) {
                    ui.set_info(e.to_string().into());
                }
            });
        });
        return Ok(());
    }
    execute(ui, key, None)
}
fn execute(ui: &Library, key: &str, sticker: Option<String>) -> Result<()> {
    if key == "export" && ui.get_busy() {
        EXPORT.with_borrow(|ctrl| {
            if let Some((video, gif)) = ctrl {
                video.request_cancel();
                gif.request_cancel();
            }
        });
        return Ok(());
    }
    EDITOR.with_borrow_mut(|s| {
        let e = s.as_mut().context("视频未就绪")?;
        if key == "watch" {
            let next = [0.1, 0.25, 0.5, 0.75, 1., 1.25, 1.5, 2., 3., 4., 6., 8.]
                .into_iter()
                .find(|v| *v > ui.get_watch())
                .unwrap_or(0.1);
            ui.set_watch(next);
            if ui.get_playing() {
                unsafe {
                    kiri_video_rate(
                        e.timeline.project.edit.segments[e.active]
                            .speed
                            .unwrap_or(1.) as f32
                            * next,
                    );
                }
            }
            return Ok(());
        }
        if key == "play" {
            let play = !ui.get_playing();
            let p = &e.timeline.project;
            e.active = e.timeline.index();
            let seg = &p.edit.segments[e.active];
            if play && !(seg.start..seg.end).contains(&p.playhead) {
                e.active = 0;
                unsafe {
                    kiri_video_seek(p.edit.segments[0].start, true);
                }
            }
            unsafe {
                kiri_video_rate(if play {
                    p.edit.segments[e.active].speed.unwrap_or(1.) as f32 * ui.get_watch()
                } else {
                    0.
                });
            }
            ui.set_playing(play);
            return Ok(());
        }
        unsafe {
            kiri_video_rate(0.);
        }
        ui.set_playing(false);
        if key == "draft" {
            let (id, revision, p) = (e.id, e.revision.clone(), e.timeline.project.clone());
            let weak = ui.as_weak();
            library::send(move |ctx| {
                let (lid, generation) =
                    (ctx.expected_library_id(), ctx.expected_library_generation());
                let saved = ctx.library()?.save_video_project(
                    &id,
                    lid,
                    generation,
                    &revision,
                    p.clone(),
                )?;
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    EDITOR.with_borrow_mut(|s| {
                        if let Some(e) = s
                            && e.id == id
                            && e.revision == revision
                        {
                            e.revision = saved.revision;
                            e.dirty = e.timeline.project.edit != p.edit
                                || e.timeline.project.preset != p.preset;
                            update(&ui, e);
                            ui.set_info("工程已保存".into());
                        }
                    })
                });
                Ok(())
            });
            return Ok(());
        }
        if matches!(key, "export" | "gif") {
            return export(ui, e, key == "gif");
        }
        if key == "preset" {
            e.timeline.project.preset = match ui.get_preset() {
                1 => VideoProjectPreset::Share,
                2 => VideoProjectPreset::Small,
                _ => VideoProjectPreset::Original,
            };
            e.dirty = true;
            update(ui, e);
            return Ok(());
        }
        let old = e.timeline.clone();
        if key.starts_with("layer-") || (key == "apply-effect" && ui.get_fx_tool() >= 7) {
            e.timeline.layer_edit(ui, key, sticker)?;
        } else if key == "apply-effect" {
            ensure!(cfg!(target_os = "macos"), "预览后端不支持此效果");
            let p = &e.timeline.project;
            let seg = &p.edit.segments[e.timeline.index()];
            e.timeline.effect(
                ui.get_fx_tool(),
                [ui.get_fx_x(), ui.get_fx_y(), ui.get_fx_w(), ui.get_fx_h()].map(f64::from),
                seg.start,
                seg.end,
            )?;
        } else {
            e.timeline.change(key)?;
        }
        if old.project.edit.effects != e.timeline.project.edit.effects
            || old.project.edit.annotations != e.timeline.project.edit.annotations
            || old.project.edit.stickers != e.timeline.project.edit.stickers
        {
            if let Err(err) = attach(ui, &e.source, &e.timeline.project) {
                e.timeline = old;
                attach(ui, &e.source, &e.timeline.project)?;
                return Err(err);
            }
            labels(ui, &e.timeline.project);
            ui.set_info(
                format!(
                    "当前工程共 {} 个效果，{} 个标注，{} 张贴图",
                    e.timeline.project.edit.effects.len(),
                    e.timeline.project.edit.annotations.len(),
                    e.timeline.project.edit.stickers.len()
                )
                .into(),
            );
        }
        e.dirty = true;
        let t = e.timeline.project.playhead;
        unsafe {
            kiri_video_seek(t, true);
        }
        ui.set_position(t as _);
        update(ui, e);
        Ok(())
    })
}
fn export(ui: &Library, e: &Editor, gif: bool) -> Result<()> {
    ensure!(!ui.get_busy(), "正在导出");
    let path = e.source.clone();
    let project = e.timeline.project.clone();
    let ctrl = ExportControl::default();
    let gif_ctrl = GifControl::default();
    EXPORT.with_borrow_mut(|s| *s = Some((ctrl.clone(), gif_ctrl.clone())));
    ui.set_busy(true);
    ui.set_info("正在渲染剪辑…".into());
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = (|| -> Result<_> {
            let segments = project
                .edit
                .segments
                .iter()
                .map(|s| VideoSegment {
                    start: s.start,
                    end: s.end,
                    speed: s.speed.unwrap_or(1.),
                })
                .collect::<Vec<_>>();
            let preset = match project.preset {
                VideoProjectPreset::Original => VideoExportPreset::Original,
                VideoProjectPreset::Small => VideoExportPreset::Small,
                VideoProjectPreset::Share => VideoExportPreset::Share,
            };
            let (out, w, h, d) = export_video_with_annotations_controlled(
                &path,
                &segments,
                &effect_list(&project),
                &overlay_list(&project)?,
                preset,
                &ctrl,
            )?;
            let out = tempfile::TempPath::try_from_path(out)?;
            if gif {
                #[cfg(windows)]
                let (g, w, h, d) = {
                    let (file, seconds) = kiri_desktop::gif::export_gif_controlled(
                        &out,
                        960,
                        15,
                        &gif_ctrl,
                        &mut |_, _| {},
                    )?;
                    let (w, h) = image::image_dimensions(&file)?;
                    (file, i64::from(w), i64::from(h), Some(seconds))
                };
                #[cfg(not(windows))]
                let (g, w, h, d) =
                    media::export_gif_controlled(&out, 960, 15, &gif_ctrl, &mut |_, _| {})?;
                return Ok((
                    tempfile::TempPath::try_from_path(g)?,
                    w,
                    h,
                    d,
                    CaptureKind::Gif,
                    "gif",
                ));
            }
            Ok((out, w, h, Some(d), CaptureKind::Video, "mp4"))
        })();
        let _ = weak.upgrade_in_event_loop(move |ui| {
            EXPORT.with_borrow_mut(|s| {
                s.take();
            });
            ui.set_busy(false);
            match result {
                Err(e) => ui.set_info(e.to_string().into()),
                Ok((file, w, h, d, kind, ext)) => {
                    if ctrl.is_cancelled() {
                        ui.set_info("已取消".into());
                        return;
                    }
                    library::send(move |ctx| {
                        ctrl.begin_commit()?;
                        ctx.library_mut()?
                            .import_file(&file, kind, ext, w, h, d, None)?;
                        let _ = slint::invoke_from_event_loop(library::refresh);
                        Ok(())
                    });
                }
            }
        });
    });
    Ok(())
}

fn effect_list(project: &VideoProject) -> Vec<VideoEffect> {
    project
        .edit
        .effects
        .iter()
        .map(|e| VideoEffect {
            kind: match e.kind {
                ProjectEffectKind::Zoom => VideoEffectKind::Zoom,
                ProjectEffectKind::Mask => VideoEffectKind::Mask,
                ProjectEffectKind::Spotlight => VideoEffectKind::Spotlight,
                ProjectEffectKind::Frame => VideoEffectKind::Frame,
                ProjectEffectKind::Fade => VideoEffectKind::Fade,
            },
            start: e.start,
            end: e.end,
            x: e.x,
            y: e.y,
            width: e.width,
            height: e.height,
            mask_style: match e.mask_style.unwrap_or(ProjectMaskStyle::Solid) {
                ProjectMaskStyle::Solid => VideoMaskStyle::Solid,
                ProjectMaskStyle::Blur => VideoMaskStyle::Blur,
                ProjectMaskStyle::Pixelate => VideoMaskStyle::Pixelate,
            },
            strength: e.strength.unwrap_or(0.5),
            transition: e.transition.unwrap_or(0.),
            color: e.color.unwrap_or(0),
            layer: e.layer.unwrap_or(-1),
        })
        .collect()
}
