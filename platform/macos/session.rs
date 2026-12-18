use super::*;
use anyhow::{Context, Result, ensure};
use kiri_core::core::{
    asset::CaptureKind,
    library::AssetLibrary,
    recording_recovery::{PendingRecording, RecordingRecoveryStore},
    scroll_document::{ScrollDocument, ScrollUpdate},
};
use kiri_desktop::macos_media;
use std::{
    ffi::{CString, c_char, c_void},
    path::{Path, PathBuf},
    sync::mpsc::{self, Receiver, RecvTimeoutError},
    time::{Duration, Instant},
};

unsafe extern "C" {
    fn kiri_region(w: i32, h: i32, x: i32, y: i32, width: i32, height: i32) -> *mut c_void;
    fn kiri_region_drop(r: *mut c_void);
    fn kiri_scroll_frame(r: *mut c_void, buffer: *mut u8, len: usize) -> bool;
    fn kiri_record_begin(
        r: *mut c_void,
        file: *const c_char,
        system: bool,
        mic: bool,
        cursor: bool,
    ) -> *mut c_void;
    fn kiri_record_active(rec: *mut c_void) -> bool;
    fn kiri_record_end(rec: *mut c_void) -> bool;
}
struct Region(*mut c_void);
impl Drop for Region {
    fn drop(&mut self) {
        unsafe { kiri_region_drop(self.0) }
    }
}
struct Recorder(*mut c_void);
impl Recorder {
    fn finish(self) -> Result<()> {
        let ptr = self.0;
        std::mem::forget(self);
        ensure!(
            unsafe { kiri_record_end(ptr) },
            "录制中断，未能确认文件完整性"
        );
        Ok(())
    }
}
impl Drop for Recorder {
    fn drop(&mut self) {
        unsafe {
            kiri_record_end(self.0);
        }
    }
}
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
pub fn open(mut rect: PxRect, bounds: (i32, i32), scroll: bool) -> Result<()> {
    ensure!(!active(), "已有会话");
    if !scroll {
        rect.w &= !1;
        rect.h &= !1;
    }
    let panel = SessionPanel::new()?;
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
    let weak = panel.as_weak();
    PANEL.replace(Some(panel));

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
            let region =
                Region(unsafe { kiri_region(bounds.0, bounds.1, rect.x, rect.y, rect.w, rect.h) });
            ensure!(
                !region.0.is_null(),
                "屏幕已更改或无屏幕录制权限，请重新框选"
            );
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
            PANEL.take();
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
        let mut frame = image::RgbaImage::new(w, h);
        ensure!(
            unsafe { kiri_scroll_frame(r.0, frame.as_mut_ptr(), frame.len()) },
            "采集失败或显示器已改变，已取消拼接"
        );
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

fn record(
    ui: &Handle,
    r: Region,
    opt: Options,
    rx: &Receiver<Command>,
    dir: PathBuf,
) -> Result<work::Task> {
    std::fs::create_dir_all(&dir)?;
    let tmp = tempfile::Builder::new()
        .prefix("session-")
        .tempdir_in(&dir)?;
    let mut parts = vec![];
    let mut elapsed = Duration::ZERO;
    let result = (|| -> Result<work::Task> {
        loop {
            let file = tmp.path().join(format!("part-{}.mp4", parts.len()));
            let name = CString::new(file.as_os_str().as_encoded_bytes())?;
            update(ui, "正在启动录制…".into(), false, true);
            let ptr =
                unsafe { kiri_record_begin(r.0, name.as_ptr(), opt.system, opt.mic, opt.cursor) };
            ensure!(
                !ptr.is_null(),
                "录屏启动失败，请检查系统版本（macOS 15+）、屏幕与麦克风权限"
            );
            let rec = Recorder(ptr);
            let start = Instant::now();
            let pause = loop {
                ensure!(unsafe { kiri_record_active(rec.0) }, "录屏被系统中断");
                let t = (elapsed + start.elapsed()).as_secs();
                update(
                    ui,
                    format!("●  录制中    {:02}:{:02}", t / 60, t % 60),
                    false,
                    false,
                );
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Command::Pause) => break true,
                    Ok(Command::Finish) | Err(RecvTimeoutError::Disconnected) => break false,
                    _ => {}
                }
            };
            elapsed += start.elapsed();
            update(ui, "正在写入片段…".into(), false, true);
            rec.finish()?;
            parts.push(file);
            if !pause {
                break;
            }
            update(ui, "已暂停录制".into(), true, false);
            if !matches!(rx.recv(), Ok(Command::Pause)) {
                break;
            }
        }
        update(ui, "正在合并并校验录制…".into(), false, true);
        let movie = if parts.len() == 1 {
            parts[0].clone()
        } else {
            let file = tmp.path().join("full.mp4");
            macos_media::merge_segments(&parts, &file)?;
            file
        };
        let (w, h, d) = macos_media::probe_media(&movie)?;
        let store = RecordingRecoveryStore::new(dir);
        let pending = store.persist(&movie, w, h, d)?;
        Ok(Box::new(move |ctx| {
            import(ctx.library_mut()?, &store, pending, opt.gif)?;
            let _ = slint::invoke_from_event_loop(library::refresh);
            Ok(())
        }))
    })();
    if result.is_err() && tmp.path().read_dir()?.next().is_some() {
        return result.with_context(|| format!("请检查保留的录制片段 {}", tmp.keep().display()));
    }
    result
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

#[cfg(test)]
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

// A signed diagnostic reads only a small, pre-covered test card. No clipboard,
// library, microphone, system audio or persistent media output.
#[cfg(feature = "probe")]
pub fn check_region() -> Result<()> {
    let r = Region(unsafe { kiri_region(3840, 2160, 1792, 984, 256, 192) });
    ensure!(!r.0.is_null(), "4K region filter unavailable");
    let mut frame = image::RgbaImage::new(256, 192);
    ensure!(
        unsafe { kiri_scroll_frame(r.0, frame.as_mut_ptr(), frame.len()) },
        "region read failed"
    );
    ensure!(
        frame
            .pixels()
            .all(|p| p[1] > 200 && p[0] < 100 && p[2] < 100),
        "green test card required"
    );
    let dir = tempfile::tempdir()?;
    let mut parts = vec![];
    for i in 0..2 {
        let file = dir.path().join(format!("test{i}.mp4"));
        let name = CString::new(file.as_os_str().as_encoded_bytes())?;
        let ptr = unsafe { kiri_record_begin(r.0, name.as_ptr(), false, false, false) };
        ensure!(!ptr.is_null(), "record start failed");
        let rec = Recorder(ptr);
        std::thread::sleep(Duration::from_millis(850));
        rec.finish()?;
        parts.push(file);
    }
    let merged = dir.path().join("joined.mp4");
    macos_media::merge_segments(&parts, &merged)?;
    let (w, h, d) = macos_media::probe_media(&merged)?;
    eprintln!("merged={w}x{h} duration={d:?}");
    ensure!(
        w == 256 && h == 192 && d.unwrap_or_default() > 1.,
        "unexpected media output"
    );
    Ok(())
}
