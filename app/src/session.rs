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
static SAVING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
#[cfg(target_os = "macos")]
static SAVE_DETAILS: std::sync::Mutex<std::collections::BTreeMap<uuid::Uuid, String>> =
    std::sync::Mutex::new(std::collections::BTreeMap::new());
#[cfg(target_os = "macos")]
struct Detail(uuid::Uuid);
#[cfg(target_os = "macos")]
impl Detail {
    fn begin(p: &PendingRecording, gif: bool) -> Self {
        let description = format!(
            "{} · {} · {} × {} · {:.1}s · {}",
            p.id,
            if gif { "GIF" } else { "MP4" },
            p.pixel_width,
            p.pixel_height,
            p.duration.unwrap_or_default(),
            p.created_at
        );
        SAVE_DETAILS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(p.id, description);
        Self(p.id)
    }
}
#[cfg(target_os = "macos")]
impl Drop for Detail {
    fn drop(&mut self) {
        SAVE_DETAILS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(&self.0);
    }
}
struct Saving;
impl Drop for Saving {
    fn drop(&mut self) {
        SAVING.fetch_sub(1, Ordering::Relaxed);
    }
}
pub fn configure(dir: PathBuf) {
    DIR.replace(dir.join("Recording Recovery"));
}
pub fn active() -> bool {
    PANEL.with_borrow(Option::is_some)
}
#[derive(Clone, serde::Serialize, serde::Deserialize)]
struct Options {
    #[cfg(target_os = "macos")]
    uid: String,
    system: bool,
    mic: bool,
    cursor: bool,
    #[cfg(target_os = "macos")]
    clicks: bool,
    gif: bool,
}
impl Options {
    fn normalized(mut self) -> Self {
        #[cfg(target_os = "macos")]
        {
            self.clicks &= self.cursor;
        }
        if self.gif {
            self.mic = false;
            self.system = false;
        }
        self
    }
}
enum Command {
    Pin,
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
    #[cfg(target_os = "macos")]
    let devices = if scroll { vec![] } else { native::inputs() };
    #[cfg(target_os = "macos")]
    let stop = Arc::new(AtomicBool::new(false));
    let prefs = settings::directory().join("recording-native.json");
    if !scroll {
        if let Ok(bytes) = std::fs::read(&prefs)
            && let Ok(o) = serde_json::from_slice::<Options>(&bytes)
        {
            panel.set_cursor(o.cursor);
            panel.set_system(o.system);
            panel.set_gif(o.gif);
            #[cfg(target_os = "macos")]
            {
                panel.set_clicks(o.clicks && o.cursor);
                if let Some(i) = devices.iter().position(|d| d.0 == o.uid) {
                    panel.set_device(i as _);
                    panel.set_mic(o.mic);
                }
            }
        }
        #[cfg(target_os = "macos")]
        panel.set_devices(slint::ModelRc::new(slint::VecModel::from(
            devices
                .iter()
                .map(|d| slint::SharedString::from(d.1.as_str()))
                .collect::<Vec<_>>(),
        )));
    }
    let (tx, rx) = mpsc::channel();
    let weak = panel.as_weak();
    panel.on_drag(move || {
        if let Some(p) = weak.upgrade() {
            p.window().with_winit_window(|win| {
                let _ = win.drag_window();
            });
        }
    });
    let weak = panel.as_weak();
    panel.on_command(move |key| {
        let u = weak.unwrap();
        #[cfg(target_os = "macos")]
        let uid = devices
            .get(u.get_device() as usize)
            .map(|d| d.0.clone())
            .unwrap_or_default();
        #[cfg(target_os = "macos")]
        if key == "test-input" && !u.get_started() {
            if u.get_meter() {
                stop.store(true, Ordering::Release);
            } else {
                stop.store(false, Ordering::Release);
                u.set_meter(true);
                native::meter(u.as_weak(), uid, stop.clone());
            }
            return;
        }
        #[cfg(target_os = "macos")]
        if u.get_meter() {
            stop.store(true, Ordering::Release);
            if key != "cancel" {
                return;
            }
        }
        let cmd = match key.as_str() {
            "cancel" if scroll || u.get_countdown() || !u.get_started() => Command::Cancel,
            _ if u.get_busy() => return,
            "start" if !u.get_started() => {
                u.set_started(true);
                u.set_countdown(true);
                #[cfg(target_os = "macos")]
                native::position(&u, true);
                Command::Start(Options {
                    #[cfg(target_os = "macos")]
                    uid,
                    gif: u.get_gif(),
                    system: u.get_system(),
                    mic: u.get_mic(),
                    cursor: u.get_cursor(),
                    #[cfg(target_os = "macos")]
                    clicks: u.get_clicks() && u.get_cursor(),
                })
            }
            "pin" if scroll && u.get_valid() => Command::Pin,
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
                if let Some(parent) = prefs.parent()
                    && let Ok(mut temp) = tempfile::NamedTempFile::new_in(parent)
                    && serde_json::to_writer(&mut temp, &opts).is_ok()
                {
                    let _ = temp.persist(&prefs);
                }
                for i in (1..=3).rev() {
                    let _ = weak.upgrade_in_event_loop(move |u| u.set_tick(i));
                    if !matches!(
                        rx.recv_timeout(Duration::from_secs(1)),
                        Err(RecvTimeoutError::Timeout)
                    ) {
                        return Ok(());
                    }
                }
                let _ = weak.upgrade_in_event_loop(|u| {
                    u.set_countdown(false);
                    #[cfg(target_os = "macos")]
                    native::position(&u, false);
                });
                Some(opts)
            };
            let region = Region::new(bounds, rect, scroll)?;
            if let Some(opts) = opts {
                if matches!(rx.try_recv(), Ok(Command::Cancel)) {
                    return Ok(());
                }
                let job = record(&weak, region, opts.normalized(), &rx, dir)?;
                SAVING.fetch_add(1, Ordering::Relaxed);
                let guard = Saving;
                out.send(Output::Library(Box::new(move |ctx| {
                    let _guard = guard;
                    job(ctx)
                })))
                .map_err(|_| anyhow::anyhow!("录制已保留，请恢复入库"))?;
            } else if let Some((img, pin)) = stitch(&weak, region, rect, &rx)? {
                let crop = PxRect::new(0, 0, img.width() as i32, img.height() as i32);
                out.send(Output::Copy(pin, Arc::new(img), crop, vec![], 1.))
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
) -> Result<Option<(image::RgbaImage, bool)>> {
    let (w, h) = (rect.w as u32, rect.h as u32);
    let mut doc = ScrollDocument::new(w, h)?;
    let mut paused = false;
    let mut valid = false;
    let mut last = Instant::now() - Duration::from_secs(1);
    loop {
        match rx.recv_timeout(Duration::from_millis(if paused { 500 } else { 75 })) {
            Ok(Command::Cancel) | Err(RecvTimeoutError::Disconnected) => return Ok(None),
            Ok(Command::Finish) if valid => return Ok(doc.image().map(|img| (img, false))),
            Ok(Command::Pin) if valid => return Ok(doc.image().map(|img| (img, true))),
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
            doc.preview_region(0, height.saturating_sub(1024), w, height.min(1024))
                .map(|p| {
                    image::DynamicImage::ImageRgba8(p)
                        .thumbnail(552, 260)
                        .into_rgba8()
                })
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
#[cfg(target_os = "macos")]
pub fn status() -> String {
    let active = SAVE_DETAILS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone();
    let mut pending = RecordingRecoveryStore::new(DIR.with_borrow(Clone::clone)).list();
    pending.retain(|p| !active.contains_key(&p.id));
    let jobs = active.values().cloned().collect::<Vec<_>>().join(
        "
",
    );
    let count = pending.len();
    let saving = SAVING.load(Ordering::Relaxed);
    let items = pending
        .iter()
        .map(|p| {
            format!(
                "{} × {} · {:.1}s · {:.1} MiB",
                p.pixel_width,
                p.pixel_height,
                p.duration.unwrap_or_default(),
                p.byte_len as f64 / 1048576.
            )
        })
        .collect::<Vec<_>>()
        .join("\n");
    let state = PANEL.with_borrow(|p| {
        p.as_ref()
            .map(|u| u.get_status().to_string())
            .unwrap_or_else(|| "空闲".into())
    });
    format!("{state} · 保存中 {saving} 项\n{jobs}\n待恢复 {count} 项\n{items}")
}
pub fn recover() -> Result<()> {
    ensure!(
        !active() && SAVING.load(Ordering::Acquire) == 0,
        "请先结束录制并等待保存完成"
    );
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
    fn gif_is_silent_and_hidden_cursor_never_flashes() {
        let opts = Options {
            uid: String::new(),
            cursor: false,
            clicks: true,
            mic: true,
            system: true,
            gif: true,
        };
        let recording = opts.clone().normalized();
        assert!(!recording.mic && !recording.system && !recording.clicks);
        let video = Options { gif: false, ..opts }.normalized();
        assert!(video.mic && video.system && !video.clicks);
    }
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
