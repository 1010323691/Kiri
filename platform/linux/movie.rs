// The GL sink owns its native output surface and video clock. No RGBA frame
// transport through the Slint event loop or local HTTP server.
use super::*;
use gstreamer::{self as gst, prelude::*};
struct Player {
    pipeline: gst::Element,
    rate: f64,
    pending: Option<(f64, bool)>,
    hidden: bool,
}
impl Drop for Player {
    fn drop(&mut self) {
        let _ = self.pipeline.set_state(gst::State::Null);
    }
}
thread_local! {static PLAYER:RefCell<Option<Player>>=const{RefCell::new(None)};}
pub(super) fn attach(
    _ui: &Library,
    source: &std::path::Path,
    _project: &VideoProject,
) -> Result<()> {
    gst::init()?;
    let uri = glib::filename_to_uri(source, None)?;
    let sink = gst::ElementFactory::make("glimagesink").build()?;
    let pipeline = gst::ElementFactory::make("playbin")
        .property("video-sink", &sink)
        .property("uri", uri.as_str())
        .build()?;
    let player = Player {
        pipeline,
        rate: 0.,
        pending: None,
        hidden: false,
    };
    player.pipeline.set_state(gst::State::Paused)?;
    PLAYER.replace(Some(player));
    Ok(())
}
pub(super) unsafe fn kiri_video_close() {
    PLAYER.take();
}
pub(super) unsafe fn kiri_video_layout(_x: f64, _y: f64, _w: f64, _h: f64, hidden: bool) {
    PLAYER.with_borrow_mut(|s| {
        if let Some(p) = s {
            if p.hidden != hidden {
                p.hidden = hidden;
                let _ = p.pipeline.set_state(if hidden || p.rate == 0. {
                    gst::State::Paused
                } else {
                    gst::State::Playing
                });
            }
        }
    });
}
pub(super) unsafe fn kiri_video_rate(rate: f32) {
    PLAYER.with_borrow_mut(|s| {
        if let Some(p) = s {
            if rate > 0. && p.pending.is_none() {
                p.pending = Some((
                    p.pipeline
                        .query_position::<gst::ClockTime>()
                        .map(|v| v.seconds_f64())
                        .unwrap_or(0.),
                    true,
                ));
            }
            p.rate = rate.into();
            if rate == 0. {
                let _ = p.pipeline.set_state(gst::State::Paused);
            }
        }
    });
}
pub(super) unsafe fn kiri_video_seek(t: f64, exact: bool) {
    PLAYER.with_borrow_mut(|s| {
        if let Some(p) = s {
            p.pending = Some((t, exact));
            let _ = p.pipeline.set_state(gst::State::Paused);
        }
    });
}
pub(super) unsafe fn kiri_video_time() -> f64 {
    PLAYER.with_borrow_mut(|s| {
        let Some(p) = s else {
            return -2.;
        };
        if let Some(bus) = p.pipeline.bus() {
            while let Some(message) = bus.pop() {
                if matches!(message.view(), gst::MessageView::Error(_)) {
                    return -2.;
                }
            }
        }
        if p.pipeline.current_state() < gst::State::Paused {
            return -1.;
        }
        if let Some((t, exact)) = p.pending.take() {
            let flags = gst::SeekFlags::FLUSH
                | if exact {
                    gst::SeekFlags::ACCURATE
                } else {
                    gst::SeekFlags::KEY_UNIT
                };
            let rate = if p.rate == 0. { 1. } else { p.rate };
            if p.pipeline
                .seek(
                    rate,
                    flags,
                    gst::SeekType::Set,
                    gst::ClockTime::from_nseconds((t * 1e9) as u64),
                    gst::SeekType::None,
                    gst::ClockTime::NONE,
                )
                .is_err()
            {
                return -2.;
            }
            if p.rate > 0. && !p.hidden {
                let _ = p.pipeline.set_state(gst::State::Playing);
            }
            return -1.;
        }
        p.pipeline
            .query_position::<gst::ClockTime>()
            .map(|v| v.seconds_f64())
            .unwrap_or(-1.)
    })
}
