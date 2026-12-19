use super::*;
use kiri_core::core::{
    geometry::Rect,
    policy::{RecordingOptions, RecordingPolicy},
};
use kiri_desktop::{
    capture::{CapturedDisplay, PlatformRecorder, VIDEO_FRAME_QUEUE_CAPACITY, scroll},
    record::{EncoderConfig, SegmentEncoder, bitrate_for},
};
pub(super) type Target = Box<CapturedDisplay>;

pub(super) fn place(panel: &SessionPanel, screen: &Target, r: PxRect) -> Result<()> {
    let id = screen.display_identity.as_ref().context("屏幕信息不可用")?;
    let size = panel.window().size();
    let (w, h) = (size.width as i32 + 24, size.height as i32 + 80);
    let (sw, sh) = (screen.pixel_width as i32, screen.pixel_height as i32);
    let candidate = [(0, 0), (sw - w, 0), (0, sh - h), (sw - w, sh - h)]
        .into_iter()
        .find(|&(x, y)| x + w <= r.x || y + h <= r.y || x >= r.right() || y >= r.bottom());
    if let Some((x, y)) = candidate {
        panel.window().set_position(slint::PhysicalPosition::new(
            id.physical_x + x + 10,
            id.physical_y + y + 40,
        ));
    }
    #[cfg(windows)]
    {
        use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::{
            Foundation::HWND,
            UI::WindowsAndMessaging::{SetWindowDisplayAffinity, WDA_EXCLUDEFROMCAPTURE},
        };
        let excluded = panel
            .window()
            .with_winit_window(|w| {
                let Ok(handle) = w.window_handle() else {
                    return false;
                };
                let RawWindowHandle::Win32(win) = handle.as_raw() else {
                    return false;
                };
                unsafe {
                    SetWindowDisplayAffinity(HWND(win.hwnd.get() as _), WDA_EXCLUDEFROMCAPTURE)
                        .is_ok()
                }
            })
            .unwrap_or(false);
        ensure!(
            excluded || candidate.is_some(),
            "无法从画面排除控制窗，请缩小选区"
        );
    }
    #[cfg(target_os = "linux")]
    ensure!(candidate.is_some(), "请为控制窗预留空间");
    Ok(())
}
pub(super) struct Region {
    screen: Target,
    selection: Rect,
    scroll: Option<scroll::ScrollSource>,
}
impl Region {
    pub(super) fn new(screen: Target, r: PxRect, scrolling: bool) -> Result<Self> {
        let scale = screen.backing_scale;
        ensure!(scale.is_finite() && scale >= 1., "屏幕比例无效");
        let selection = Rect::new(
            r.x as f64 / scale,
            r.y as f64 / scale,
            r.w as f64 / scale,
            r.h as f64 / scale,
        );
        let scroll = if scrolling {
            let target = scroll::resolve_target(&screen, selection)?;
            Some(scroll::start(&screen, selection, &target)?)
        } else {
            None
        };
        Ok(Self {
            screen,
            selection,
            scroll,
        })
    }
    pub(super) fn frame(&self, w: u32, h: u32) -> Result<Option<image::RgbaImage>> {
        let source = self.scroll.as_ref().context("采集源已关闭")?;
        if let Some(e) = source.unexpected_failure() {
            anyhow::bail!("{e}");
        }
        let mut frame = match source.receiver.recv_timeout(Duration::from_millis(35)) {
            Err(RecvTimeoutError::Timeout) => return Ok(None),
            f => f?,
        };
        ensure!(
            frame.width == w && frame.height == h && frame.stride == w as usize * 4,
            "显示器布局发生变化"
        );
        for p in frame.pixels.chunks_exact_mut(4) {
            p.swap(0, 2);
            p[3] = 255;
        }
        Ok(Some(
            image::RgbaImage::from_raw(w, h, frame.pixels).context("无效的滚动帧")?,
        ))
    }
}
fn begin(
    r: &Region,
    opt: Options,
    path: PathBuf,
) -> Result<(Box<dyn PlatformRecorder>, SegmentEncoder)> {
    let scale = r.screen.backing_scale;
    let id = r
        .screen
        .display_identity
        .as_ref()
        .context("无法验证显示器身份")?;
    let options = RecordingOptions {
        captures_system_audio: opt.system,
        captures_microphone: opt.mic,
        shows_cursor: opt.cursor,
        ..Default::default()
    };
    let (tx, rx) = mpsc::sync_channel(VIDEO_FRAME_QUEUE_CAPACITY);
    let width = RecordingPolicy::pixel_dimension(r.selection.width, scale);
    let height = RecordingPolicy::pixel_dimension(r.selection.height, scale);
    let fps = RecordingPolicy::FRAMES_PER_SECOND;
    let bitrate = bitrate_for(width, height);
    #[cfg(windows)]
    {
        use kiri_desktop::{capture::windows::WindowsRecorder, record::bounded_audio_channel};
        let (tx1, rx1) = opt.system.then(bounded_audio_channel).unzip();
        let (tx2, rx2) = opt.mic.then(bounded_audio_channel).unzip();
        let mut capture = WindowsRecorder::start(id, r.selection, scale, options, tx, tx1, tx2)?;
        let cfg = EncoderConfig {
            width,
            height,
            fps,
            bitrate,
            audio: capture.system_audio_spec(),
            mic: capture.microphone_spec(),
        };
        let encoder = match SegmentEncoder::start_windows_native(&cfg, path, rx, rx1, rx2) {
            Ok(v) => v,
            Err(e) => {
                let _ = capture.stop();
                return Err(e);
            }
        };
        Ok((Box::new(capture), encoder))
    }
    #[cfg(target_os = "linux")]
    {
        use kiri_desktop::{capture::linux::LinuxRecorder, linux_audio::AUDIO_SPEC};
        let cfg = EncoderConfig {
            width,
            height,
            fps,
            bitrate,
            audio: opt.system.then_some(AUDIO_SPEC),
            mic: opt.mic.then_some(AUDIO_SPEC),
            microphone_device_id: None,
        };
        let mut capture =
            LinuxRecorder::start(id.clone(), r.selection, scale, options, tx, None, None)?;
        let encoder = match SegmentEncoder::start_linux_native(&cfg, path, rx, None, None) {
            Ok(v) => v,
            Err(e) => {
                let _ = capture.stop();
                return Err(e);
            }
        };
        Ok((Box::new(capture), encoder))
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
    let result = (|| -> Result<work::Task> {
        let mut parts = Vec::new();
        let mut saved = Duration::ZERO;
        loop {
            let (mut capture, encoder) = begin(
                &r,
                opt.clone(),
                tmp.path().join(format!("part-{}.mp4", parts.len())),
            )?;
            let mut since = Instant::now();
            let pause = loop {
                #[cfg(target_os = "linux")]
                if let Some(err) = capture
                    .unexpected_failure()
                    .or_else(|| encoder.unexpected_failure())
                {
                    let _ = capture.stop();
                    drop(capture);
                    encoder.cancel();
                    anyhow::bail!("{err}");
                }
                let t = (saved + since.elapsed()).as_secs();
                update(
                    ui,
                    format!("●  录制中    {:02}:{:02}", t / 60, t % 60),
                    false,
                    false,
                );
                match rx.recv_timeout(Duration::from_millis(300)) {
                    Ok(Command::Pause) => {
                        saved += since.elapsed();
                        #[cfg(target_os = "linux")]
                        break true;
                        #[cfg(windows)]
                        {
                            capture.pause()?;
                            encoder.set_windows_paused(true);
                            update(ui, "已暂停录制".into(), true, false);
                            if !matches!(rx.recv(), Ok(Command::Pause)) {
                                break false;
                            }
                            encoder.set_windows_paused(false);
                            capture.resume()?;
                            since = Instant::now();
                        }
                    }
                    Ok(Command::Finish) | Err(RecvTimeoutError::Disconnected) => break false,
                    _ => {}
                }
            };
            update(ui, "正在写入片段…".into(), false, true);
            let stop = capture.stop();
            drop(capture);
            if let Err(e) = stop {
                encoder.cancel();
                return Err(e);
            }
            parts.push(encoder.finish()?);
            if !pause {
                break;
            }
            update(ui, "已暂停录制".into(), true, false);
            if !matches!(rx.recv(), Ok(Command::Pause)) {
                break;
            }
        }
        #[cfg(target_os = "linux")]
        let movie = if parts.len() > 1 {
            let out = tmp.path().join("joined.mp4");
            kiri_desktop::linux_media::merge_segments(&parts, &out)?;
            out
        } else {
            parts.remove(0)
        };
        #[cfg(windows)]
        let movie = parts.remove(0);
        let media = kiri_desktop::media_import::prepare(&movie)?;
        let store = RecordingRecoveryStore::new(dir);
        let pending = store.persist(&media.file, media.width, media.height, media.duration)?;
        Ok(Box::new(move |ctx| {
            import(ctx.library_mut()?, &store, pending, opt.gif)?;
            let _ = slint::invoke_from_event_loop(library::refresh);
            Ok(())
        }))
    })();
    if result.is_err() && tmp.path().read_dir()?.next().is_some() {
        return result.with_context(|| format!("请检查录屏片段 {}", tmp.keep().display()));
    }
    result
}
