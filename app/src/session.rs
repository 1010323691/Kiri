use super::*;
use anyhow::{Context, Result, ensure};
use kiri_core::core::{
    asset::CaptureKind,
    library::AssetLibrary,
    recording_recovery::{PendingRecording, RecordingRecoveryStore},
    scroll_document::{ScrollDocument, ScrollUpdate},
};
#[cfg(target_os = "macos")]
use kiri_desktop::macos_media;
use std::{
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

#[cfg(target_os = "macos")]
#[path = "../../platform/macos/session.rs"]
mod native;
#[cfg(not(target_os = "macos"))]
#[path = "../../platform/session.rs"]
mod native;
#[cfg(all(feature = "probe", target_os = "macos"))]
pub use native::check_region;
use native::{Region, Target, record};
thread_local! {
    static PANEL:RefCell<Option<SessionPanel>>=const{RefCell::new(None)};
    static DIR:RefCell<PathBuf>=Default::default();
}
pub fn configure(dir: PathBuf) {
    DIR.replace(dir.join("Recording Recovery"));
}
pub fn active() -> bool {
    PANEL.with_borrow(Option::is_some)
}
#[derive(Clone, Copy)]
struct Options {
    system: bool,
    mic: bool,
    cursor: bool,
    #[cfg(target_os = "macos")]
    clicks: bool,
    gif: bool,
}
enum Command {
    Start(Options),
    Pause,
    Finish,
    Cancel,
}
type Handle = slint::Weak<SessionPanel>;
fn update(ui: &Handle, text: String, paused: bool, busy: bool) {
    let _ = ui.upgrade_in_event_loop(move |u| {
        u.set_status(text.into());
        u.set_paused(paused);
        u.set_busy(busy);
    });
}
pub fn control(key: &str) {
    let u = PANEL.with_borrow(|slot| slot.as_ref().map(ComponentHandle::clone_strong));
    if let Some(u) = u {
        let key = match key {
            "toggle-record" if !u.get_scrolling() => "pause",
            "stop-record" if !u.get_scrolling() => "finish",
            "finish-scroll" if u.get_scrolling() => "finish",
            other => other,
        };
        if key == "pause" && u.get_started() && !u.get_busy() {
            u.invoke_command("pause".into());
        }
        if key == "finish" {
            if u.get_countdown() || !u.get_started() {
                u.invoke_command("cancel".into());
            } else if !u.get_busy() {
                u.invoke_command("finish".into());
            }
        }
        if key == "cancel" && u.get_scrolling() {
            u.invoke_command("cancel".into());
        }
    }
}
pub fn open(mut rect: PxRect, bounds: Target, scroll: bool) -> Result<()> {
    ensure!(!active(), "已有会话");
    if !scroll {
        rect.w &= !1;
        rect.h &= !1;
    }
    let panel = SessionPanel::new()?;
    locale::init(panel.global::<Locale>());
    panel.set_click_supported(cfg!(target_os = "macos"));
    panel.set_scrolling(scroll);
    panel.set_started(scroll);
    panel.set_busy(scroll);
    panel.set_status(
        format!(
            "{} × {}   ·   {}",
            rect.w,
            rect.h,
            if scroll {
                "正在定位页面…"
            } else {
                "倒计时 3 秒后开始"
            }
        )
        .into(),
    );
    let (tx, rx) = mpsc::channel();
    let weak = panel.as_weak();
    panel.on_command(move |key| {
        let u = weak.unwrap();
        let cmd = match key.as_str() {
            "cancel" if scroll || u.get_countdown() || !u.get_started() => Command::Cancel,
            _ if u.get_busy() => return,
            "start" if !u.get_started() => {
                u.set_started(true);
                u.set_countdown(true);
                Command::Start(Options {
                    gif: u.get_gif(),
                    system: u.get_system() && !u.get_gif(),
                    mic: u.get_mic() && !u.get_gif(),
                    cursor: u.get_cursor(),
                    #[cfg(target_os = "macos")]
                    clicks: u.get_clicks(),
                })
            }
            "finish" if !scroll || u.get_valid() => Command::Finish,
            "pause" => Command::Pause,
            _ => return,
        };
        u.set_busy(true);
        let _ = tx.send(cmd);
    });
    let weak = panel.as_weak();
    panel.window().on_close_requested(move || {
        let u = weak.unwrap();
        u.invoke_command(
            if u.get_scrolling() || u.get_countdown() || !u.get_started() {
                "cancel"
            } else {
                "finish"
            }
            .into(),
        );
        slint::CloseRequestResponse::KeepWindowShown
    });
    let out = desktop(|d| d.jobs.output.clone());
    let dir = DIR.with_borrow(Clone::clone);
    panel.show()?;
    if let Err(e) = native::place(&panel, &bounds, rect) {
        let _ = panel.hide();
        return Err(e);
    }
    let weak = panel.as_weak();
    PANEL.replace(Some(panel));
    if !scroll {
        settings::recording(true);
    }

    std::thread::spawn(move || {
        let result = (|| -> Result<()> {
            let opts = if scroll {
                None
            } else {
                let Ok(Command::Start(opts)) = rx.recv() else {
                    return Ok(());
                };
                for i in (1..=3).rev() {
                    update(&weak, format!("{i} 秒后开始录制"), false, true);
                    if !matches!(
                        rx.recv_timeout(Duration::from_secs(1)),
                        Err(RecvTimeoutError::Timeout)
                    ) {
                        return Ok(());
                    }
                }
                let _ = weak.upgrade_in_event_loop(|u| u.set_countdown(false));
                Some(opts)
            };
            let region = Region::new(bounds, rect, scroll)?;
            if let Some(opts) = opts {
                if matches!(rx.try_recv(), Ok(Command::Cancel)) {
                    return Ok(());
                }
                let job = record(&weak, region, opts, &rx, dir)?;
                out.send(Output::Library(job))
                    .map_err(|_| anyhow::anyhow!("录制已保留，请恢复入库"))?;
            } else if let Some(img) = stitch(&weak, region, rect, &rx)? {
                let crop = PxRect::new(0, 0, img.width() as i32, img.height() as i32);
                out.send(Output::Copy(false, Arc::new(img), crop, vec![], 1.))
                    .map_err(|_| anyhow::anyhow!("剪贴板不可用"))?;
            }
            Ok(())
        })();
        let _ = weak.upgrade_in_event_loop(move |u| {
            let _ = u.hide();
            #[cfg(target_os = "macos")]
            native::clear_outline();
            PANEL.take();
            if !scroll {
                settings::recording(false);
            }
            if let Err(e) = result {
                library::error(format!("{e:#}"));
            }
        });
    });
    Ok(())
}

fn stitch(
    ui: &Handle,
    r: Region,
    rect: PxRect,
    rx: &Receiver<Command>,
) -> Result<Option<image::RgbaImage>> {
    let (w, h) = (rect.w as u32, rect.h as u32);
    let mut doc = ScrollDocument::new(w, h)?;
    let mut paused = false;
    let mut valid = false;
    let mut last = Instant::now() - Duration::from_secs(1);
    loop {
        match rx.recv_timeout(Duration::from_millis(if paused { 500 } else { 75 })) {
            Ok(Command::Cancel) | Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Ok(Command::Finish) if valid => return Ok(doc.image()),
            Ok(Command::Pause) => {
                paused = !paused;
                update(
                    ui,
                    if paused {
                        "已暂停"
                    } else {
                        "请缓慢滚动页面"
                    }
                    .into(),
                    paused,
                    false,
                );
                continue;
            }
            Err(RecvTimeoutError::Timeout) if paused => continue,
            _ => {}
        }
        let Some(frame) = r.frame(w, h)? else {
            continue;
        };
        let change = doc.push(frame)?;
        valid = !matches!(change, ScrollUpdate::Unmatched | ScrollUpdate::LimitReached)
            && !doc.has_unresolved_patches();
        let (_, height) = doc.dimensions();
        let hint = if valid {
            "缓慢滚动页面"
        } else if change == ScrollUpdate::LimitReached {
            "已达上限，请回滚"
        } else {
            "拼接有缺口，请回滚"
        };
        let preview = if last.elapsed() >= Duration::from_millis(300)
            && !matches!(change, ScrollUpdate::Unchanged)
        {
            last = Instant::now();
            doc.preview_region(0, height.saturating_sub(256), w, height.min(256))
                .map(|p| image::imageops::thumbnail(&p, 360, 34))
        } else {
            None
        };
        let _ = ui.upgrade_in_event_loop(move |u| {
            u.set_busy(false);
            u.set_valid(valid);
            u.set_status(format!("{w} × {height}   ·   {hint}").into());
            if let Some(p) = preview {
                u.set_preview(slint::Image::from_rgba8(
                    slint::SharedPixelBuffer::clone_from_slice(p.as_raw(), p.width(), p.height()),
                ));
            }
        });
    }
}

fn import(
    lib: &mut AssetLibrary,
    store: &RecordingRecoveryStore,
    mut p: PendingRecording,
    gif: bool,
) -> Result<()> {
    if lib.asset_by_id(&p.id).is_none() {
        let video = store.validate_video(&p)?;
        let converted = if gif {
            #[cfg(windows)]
            let (path, _) = kiri_desktop::gif::export_gif_controlled(
                &video,
                1080,
                15,
                &Default::default(),
                &mut |_, _| {},
            )?;
            #[cfg(target_os = "linux")]
            use kiri_desktop::linux_media as macos_media;
            #[cfg(not(windows))]
            let (path, _, _, _) = macos_media::export_gif_controlled(
                &video,
                1080,
                15,
                &Default::default(),
                &mut |_, _| {},
            )?;
            Some(tempfile::TempPath::try_from_path(path)?)
        } else {
            None
        };
        let (kind, ext, file, w, h) = if let Some(path) = &converted {
            let file: &Path = path.as_ref();
            let (w, h) = image::image_dimensions(file)?;
            (CaptureKind::Gif, "gif", file, w as i64, h as i64)
        } else {
            (
                CaptureKind::Video,
                "mp4",
                video.as_path(),
                p.pixel_width,
                p.pixel_height,
            )
        };
        store.prepare_import(&mut p, kind, file)?;
        lib.import_file_with_stable_id(
            file,
            p.id,
            p.created_at,
            kind,
            ext,
            w,
            h,
            p.duration,
            None,
        )?;
    }
    store.finish_verified_import(lib, &mut p)?;
    Ok(())
}
pub fn recover() -> Result<()> {
    ensure!(!active(), "请先结束录制");
    let store = RecordingRecoveryStore::new(DIR.with_borrow(Clone::clone));
    library::send(move |ctx| {
        let pending = store.list();
        let count = pending.len();
        for p in pending {
            import(ctx.library_mut()?, &store, p, false)?;
        }
        let _ = slint::invoke_from_event_loop(move || {
            library::refresh();
            if let Some(u) = library::current() {
                u.set_info(format!("已处理 {count} 条待恢复录制").into());
            }
        });
        Ok(())
    });
    Ok(())
}

#[cfg(all(test, target_os = "macos"))]
mod tests {
    use super::*;
    #[test]
    fn replay_completed_recording_without_duplicate_and_convert_gif() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let mut lib = AssetLibrary::open(dir.path().join("lib"))?;
        let store = RecordingRecoveryStore::new(dir.path().join("pending"));
        let file = dir.path().join("test.mp4");
        let mut enc = macos_media::MacosSegmentEncoder::new(&file, 96, 64, 30, 500000, false)?;
        for t in 0..30 {
            assert!(enc.append_video(&vec![t as u8 * 8; 96 * 64 * 4], t)?);
        }
        enc.finish()?;
        for gif in [false, true] {
            let mut p = store.persist(&file, 96, 64, Some(1.))?;
            let id = p.id;
            if !gif {
                let video = store.validate_video(&p)?;
                store.prepare_import(&mut p, CaptureKind::Video, &video)?;
                lib.import_file_with_stable_id(
                    &video,
                    id,
                    p.created_at,
                    CaptureKind::Video,
                    "mp4",
                    96,
                    64,
                    Some(1.),
                    None,
                )?;
            }
            import(&mut lib, &store, store.list().pop().unwrap(), gif)?;
            assert!(store.list().is_empty());
            assert_eq!(
                lib.asset_by_id(&id).unwrap().kind,
                if gif {
                    CaptureKind::Gif
                } else {
                    CaptureKind::Video
                }
            );
        }
        Ok(())
    }
}
