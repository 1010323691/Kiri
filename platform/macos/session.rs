use super::*;
use std::ffi::{CString, c_char, c_void};
pub(super) type Target = (i32, i32, u32);
unsafe extern "C" {
    fn kiri_region(
        display: u32,
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
    ) -> *mut c_void;
    fn kiri_region_drop(r: *mut c_void);
    fn kiri_scroll_frame(r: *mut c_void, buffer: *mut u8, len: usize) -> bool;
    fn kiri_record_begin(
        r: *mut c_void,
        file: *const c_char,
        system: bool,
        mic: bool,
        cursor: bool,
        clicks: bool,
        uid: *const c_char,
    ) -> *mut c_void;
    fn kiri_record_active(rec: *mut c_void) -> bool;
    fn kiri_record_end(rec: *mut c_void) -> bool;
}
pub(super) struct Region(*mut c_void);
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

impl Region {
    pub(super) fn new(bounds: Target, rect: PxRect, _scroll: bool) -> Result<Self> {
        ensure!(bounds.2 != 0, "显示器已改变，请重新框选");
        let r = Self(unsafe {
            kiri_region(bounds.2, bounds.0, bounds.1, rect.x, rect.y, rect.w, rect.h)
        });
        ensure!(!r.0.is_null(), "屏幕已更改或无屏幕录制权限，请重新框选");
        Ok(r)
    }
    pub(super) fn frame(&self, w: u32, h: u32) -> Result<Option<image::RgbaImage>> {
        let mut frame = image::RgbaImage::new(w, h);
        ensure!(
            unsafe { kiri_scroll_frame(self.0, frame.as_mut_ptr(), frame.len()) },
            "采集失败或显示器已改变，已取消拼接"
        );
        Ok(Some(frame))
    }
}
pub(super) fn record(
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
    let uid = CString::new(opt.uid.clone())?;
    let mut parts = vec![];
    let mut elapsed = Duration::ZERO;
    let result = (|| -> Result<work::Task> {
        loop {
            let file = tmp.path().join(format!("part-{}.mp4", parts.len()));
            let name = CString::new(file.as_os_str().as_encoded_bytes())?;
            update(ui, "正在启动录制…".into(), false, true);
            let ptr = unsafe {
                kiri_record_begin(
                    r.0,
                    name.as_ptr(),
                    opt.system,
                    opt.mic,
                    opt.cursor,
                    opt.clicks,
                    uid.as_ptr(),
                )
            };
            ensure!(
                !ptr.is_null(),
                "录屏启动失败，请检查系统版本（macOS 15+）、屏幕与麦克风权限"
            );
            let rec = Recorder(ptr);
            if opt.clicks {
                let _ = ui.upgrade_in_event_loop(|_| unsafe { kiri_show_clicks(true) });
            }
            let start = Instant::now();
            let pause = loop {
                ensure!(unsafe { kiri_record_active(rec.0) }, "录屏被系统中断");
                let t = (elapsed + start.elapsed()).as_secs();
                update(ui, format!("{:02}:{:02}", t / 60, t % 60), false, false);
                match rx.recv_timeout(Duration::from_millis(500)) {
                    Ok(Command::Pause) => break true,
                    Ok(Command::Finish) | Err(RecvTimeoutError::Disconnected) => break false,
                    _ => {}
                }
            };
            if opt.clicks {
                let _ = ui.upgrade_in_event_loop(|_| unsafe { kiri_show_clicks(false) });
            }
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
        let detail = Detail::begin(&pending, opt.gif);
        Ok(Box::new(move |ctx| {
            let _detail = detail;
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
// A signed diagnostic reads only a small, pre-covered test card. No clipboard,
// library, microphone, system audio or persistent media output.
#[cfg(feature = "probe")]
pub fn check_region() -> Result<()> {
    if std::env::args().any(|a| a == "--scroll-check") {
        let mut failures = 0;
        for (x, y, w, h) in [
            (1792, 984, 256, 192),
            (1793, 985, 255, 191),
            (1793, 984, 255, 192),
            (1792, 985, 256, 191),
            (1793, 985, 256, 192),
        ] {
            let r = Region(unsafe { kiri_region(0, 3840, 2160, x, y, w, h) });
            ensure!(!r.0.is_null(), "4K region filter unavailable");
            let mut doc = ScrollDocument::new(w as _, h as _)?;
            for _ in 0..2 {
                match r.frame(w as _, h as _) {
                    Ok(Some(frame)) => {
                        ensure!(
                            frame
                                .pixels()
                                .all(|p| p[1] > 200 && p[0] < 100 && p[2] < 100),
                            "green test card required"
                        );
                        doc.push(frame)?;
                        ensure!(doc.dimensions() == (w as _, h as _), "wrong crop size");
                    }
                    _ => {
                        failures += 1;
                        break;
                    }
                }
            }
            eprintln!("scroll {w}x{h} failures={failures}");
        }
        ensure!(failures == 0, "scroll capture failed");
        return Ok(());
    }
    let r = Region(unsafe { kiri_region(0, 3840, 2160, 1792, 984, 256, 192) });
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
        let ptr = unsafe {
            kiri_record_begin(
                r.0,
                name.as_ptr(),
                false,
                false,
                false,
                false,
                std::ptr::null(),
            )
        };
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

unsafe extern "C" {
    fn kiri_outline(
        view: *mut c_void,
        display: u32,
        w: i32,
        h: i32,
        x: i32,
        y: i32,
        width: i32,
        height: i32,
        scroll: bool,
    ) -> bool;
    fn kiri_outline_clear();
    fn kiri_show_clicks(enable: bool);
    fn kiri_countdown_position(view: *mut c_void, countdown: bool);
}
pub(super) fn clear_outline() {
    unsafe { kiri_outline_clear() }
}
pub(super) fn place(panel: &SessionPanel, bounds: &Target, r: PxRect) -> Result<()> {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    let placed = panel.window().with_winit_window(|w| {
        let Ok(handle) = w.window_handle() else {
            return false;
        };
        let RawWindowHandle::AppKit(view) = handle.as_raw() else {
            return false;
        };
        unsafe {
            kiri_outline(
                view.ns_view.as_ptr(),
                bounds.2,
                bounds.0,
                bounds.1,
                r.x,
                r.y,
                r.w,
                r.h,
                panel.get_scrolling(),
            )
        }
    });
    ensure!(placed == Some(true), "显示器已更改，请重新选择录制区域");
    Ok(())
}
unsafe extern "C" {
    fn kiri_inputs() -> *mut c_char;
    fn kiri_free_inputs(data: *mut c_char);
    fn kiri_meter_begin(uid: *const c_char) -> *mut c_void;
    fn kiri_meter_read(meter: *mut c_void) -> f32;
    fn kiri_meter_stop(meter: *mut c_void);
}
pub(super) fn inputs() -> Vec<(String, String)> {
    let mut devices = vec![(String::new(), "系统默认输入".into())];
    unsafe {
        let data = kiri_inputs();
        if !data.is_null() {
            let list = serde_json::from_slice::<Vec<(String, String)>>(
                std::ffi::CStr::from_ptr(data).to_bytes(),
            );
            kiri_free_inputs(data);
            if let Ok(more) = list {
                devices.extend(more)
            }
        }
    }
    devices
}
pub(super) fn meter(ui: Handle, uid: String, stop: Arc<AtomicBool>) {
    std::thread::spawn(move || {
        let Ok(uid) = CString::new(uid) else { return };
        let meter = unsafe { kiri_meter_begin(uid.as_ptr()) };
        let mut failed = meter.is_null();
        if !failed {
            let start = Instant::now();
            while !stop.load(Ordering::Acquire) && start.elapsed() < Duration::from_secs(15) {
                let level = unsafe { kiri_meter_read(meter) };
                if level < 0. {
                    failed = true;
                    break;
                }
                if ui
                    .upgrade_in_event_loop(move |u| u.set_level(level))
                    .is_err()
                {
                    break;
                }
                std::thread::sleep(Duration::from_millis(80));
            }
            unsafe { kiri_meter_stop(meter) }
        }
        let _ = ui.upgrade_in_event_loop(move |u| {
            u.set_level(0.);
            u.set_meter(false);
            if failed {
                u.set_status("请检查麦克风权限和输入设备".into());
            }
        });
    });
}

pub(super) fn position(panel: &SessionPanel, countdown: bool) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    panel.window().with_winit_window(|w| {
        if let Ok(handle) = w.window_handle()
            && let RawWindowHandle::AppKit(view) = handle.as_raw()
        {
            unsafe { kiri_countdown_position(view.ns_view.as_ptr(), countdown) }
        }
    });
}
