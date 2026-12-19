// Keep all HWND and IMFPMediaPlayer access on the Slint window thread.
use super::*;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use windows::{
    Win32::{
        Foundation::HWND, Media::MediaFoundation::*, System::Com::StructuredStorage::PROPVARIANT,
        UI::WindowsAndMessaging::*,
    },
    core::{HSTRING, w},
};
struct Player {
    player: IMFPMediaPlayer,
    child: HWND,
    scale: f64,
    layout: Option<(i32, i32, i32, i32, bool)>,
    pending: Option<f64>,
    rate: f32,
    failed: bool,
    // MFPlay draws nothing until playback starts once; a Play and Pause after
    // the item loads shows the first frame instead of a blank preview.
    primed: bool,
}
impl Drop for Player {
    fn drop(&mut self) {
        unsafe {
            let _ = self.player.Shutdown();
            let _ = DestroyWindow(self.child);
        }
    }
}
thread_local! {static PLAYER:RefCell<Option<Player>>=const{RefCell::new(None)};}
pub(super) fn attach(
    ui: &Library,
    source: &std::path::Path,
    _project: &VideoProject,
) -> Result<()> {
    let parent = ui
        .window()
        .with_winit_window(|w| {
            let RawWindowHandle::Win32(h) = w.window_handle().ok()?.as_raw() else {
                return None;
            };
            Some(HWND(h.hwnd.get() as _))
        })
        .flatten()
        .context("无法绑定播放器窗口")?;
    let path = HSTRING::from(source.as_os_str());
    unsafe {
        let child = CreateWindowExW(
            WINDOW_EX_STYLE::default(),
            w!("STATIC"),
            w!(""),
            WS_CHILD | WS_CLIPSIBLINGS,
            0,
            0,
            1,
            1,
            Some(parent),
            None,
            None,
            None,
        )?;
        let mut slot = None;
        if let Err(e) = MFPCreateMediaPlayer(
            &path,
            false,
            MFP_OPTION_NONE,
            None,
            Some(child),
            Some(&mut slot),
        ) {
            let _ = DestroyWindow(child);
            return Err(e.into());
        }
        let player = slot.context("Media Foundation 初始化失败")?;
        PLAYER.replace(Some(Player {
            player,
            child,
            scale: ui.window().scale_factor().into(),
            layout: None,
            pending: None,
            rate: 0.,
            failed: false,
            primed: false,
        }));
    }
    Ok(())
}
pub(super) unsafe fn kiri_video_close() {
    PLAYER.take();
}
pub(super) unsafe fn kiri_video_layout(x: f64, y: f64, w: f64, h: f64, hidden: bool) {
    PLAYER.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            let px = |v: f64| (v * p.scale).round() as i32;
            let layout = (px(x), px(y), px(w), px(h), hidden);
            if p.layout != Some(layout) {
                p.layout = Some(layout);
                unsafe {
                    let _ = SetWindowPos(
                        p.child,
                        None,
                        layout.0,
                        layout.1,
                        layout.2,
                        layout.3,
                        SWP_NOACTIVATE
                            | SWP_NOZORDER
                            | if hidden {
                                SWP_HIDEWINDOW
                            } else {
                                SWP_SHOWWINDOW
                            },
                    );
                    let _ = p.player.UpdateVideo();
                }
            }
        }
    });
}
pub(super) unsafe fn kiri_video_rate(rate: f32) {
    PLAYER.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            p.rate = rate;
            unsafe {
                if rate == 0. {
                    let _ = p.player.Pause();
                } else if p.pending.is_none() {
                    p.failed = p
                        .player
                        .SetRate(rate)
                        .and_then(|_| p.player.Play())
                        .is_err();
                }
            }
        }
    });
}
pub(super) unsafe fn kiri_video_seek(t: f64, _exact: bool) {
    PLAYER.with_borrow_mut(|slot| {
        if let Some(p) = slot {
            p.pending = Some(t);
            p.failed = false;
            unsafe {
                let _ = p.player.Pause();
            }
        }
    });
}
pub(super) unsafe fn kiri_video_time() -> f64 {
    PLAYER.with_borrow_mut(|slot| {
        let Some(p) = slot else {
            return -2.;
        };
        if p.failed {
            return -2.;
        }
        unsafe {
            if p.player.GetMediaItem().is_err() {
                return -1.;
            }
            if !p.primed {
                p.primed = true;
                if p.rate == 0. {
                    let _ = p.player.Play();
                    let _ = p.player.Pause();
                }
            }
            if let Some(t) = p.pending.take() {
                let value = PROPVARIANT::from((t * 10000000.) as i64);
                if p.player
                    .SetPosition(&MFP_POSITIONTYPE_100NS, &value)
                    .is_err()
                {
                    return -2.;
                }
                if p.rate > 0.
                    && p.player
                        .SetRate(p.rate)
                        .and_then(|_| p.player.Play())
                        .is_err()
                {
                    return -2.;
                }
                return -1.;
            }
            p.player
                .GetPosition(&MFP_POSITIONTYPE_100NS)
                .and_then(|v| i64::try_from(&v))
                .map(|v| v as f64 / 10000000.)
                .unwrap_or(-1.)
        }
    })
}
