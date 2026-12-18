use super::*;
use crate::{
    capture::CapturedDisplay,
    core::annotation::{AnnotationPixelSize, AnnotationSize},
    fast_capture::{select, Intent},
};
use std::sync::Mutex;
use tokio::sync::watch;
use uuid::Uuid;

// Retain the release even if the drag ends before the WebView subscribes.
// Empty string denotes switching modes without a region (E).
type RegionGate = (Uuid, watch::Sender<Option<String>>);
static PRELOAD: Mutex<Option<RegionGate>> = Mutex::new(None);

pub(super) fn clear_preload(id: Uuid) {
    let mut gate = PRELOAD.lock().unwrap();
    if gate.as_ref().is_some_and(|(owner, _)| *owner == id) {
        gate.take();
    }
}
pub(super) async fn wait_region(id: Uuid) -> Result<String, String> {
    let mut rx = PRELOAD
        .lock()
        .unwrap()
        .as_ref()
        .filter(|(owner, _)| *owner == id)
        .map(|(_, tx)| tx.subscribe())
        .ok_or("stale editor")?;
    let value = rx
        .wait_for(Option::is_some)
        .await
        .map_err(|_| "editor closed")?;
    Ok(value.clone().unwrap())
}

fn region_string(d: &CapturedDisplay, rect: [u32; 4]) -> String {
    let r = logical(d, rect);
    format!("{},{},{},{}", r.x, r.y, r.width, r.height)
}

fn encode(frame: &image::RgbaImage) -> Result<Vec<u8>, String> {
    use image::{
        codecs::png::{CompressionType, FilterType, PngEncoder},
        ImageEncoder,
    };
    let mut bytes = Vec::new();
    PngEncoder::new_with_quality(&mut bytes, CompressionType::Fast, FilterType::Sub)
        .write_image(
            frame.as_raw(),
            frame.width(),
            frame.height(),
            image::ExtendedColorType::Rgba8,
        )
        .map_err(|e| e.to_string())?;
    Ok(bytes)
}
fn logical(d: &CapturedDisplay, [x, y, w, h]: [u32; 4]) -> Rect {
    let sx = d.screen_frame.width / d.pixel_width as f64;
    let sy = d.screen_frame.height / d.pixel_height as f64;
    Rect::new(x as f64 * sx, y as f64 * sy, w as f64 * sx, h as f64 * sy)
}
pub(super) fn cancel(app: &AppHandle, id: Uuid) {
    let state = app.state::<AppState>();
    let mut capture = state.capture.lock().unwrap();
    if capture.session.as_ref().is_some_and(|s| s.capture_id == id) {
        let session = capture.session.take().unwrap();
        drop(capture);
        teardown_cancelled_capture(app, session, true);
    }
}
pub(super) fn web(
    app: &AppHandle,
    id: Uuid,
    d: CapturedDisplay,
    region: Option<[u32; 4]>,
) -> Result<(), String> {
    open_editor(app, id, d, region, false)
}
fn open_editor(
    app: &AppHandle,
    id: Uuid,
    d: CapturedDisplay,
    region: Option<[u32; 4]>,
    preload: bool,
) -> Result<(), String> {
    let png = if d.png_data.is_empty() {
        encode(d.rgba.as_ref().ok_or("missing frame")?)?.into()
    } else {
        d.png_data.clone()
    };
    let mut token = {
        let state = app.state::<AppState>();
        let mut capture = state.capture.lock().unwrap();
        let s = capture
            .session
            .as_mut()
            .filter(|s| s.capture_id == id)
            .ok_or("capture expired")?;
        s.display.png_data = png.clone();
        s.display.rgba = None;
        if preload {
            *PRELOAD.lock().unwrap() = Some((id, watch::channel(None).0));
        } else {
            s.overlay_labels = vec!["overlay".into()];
        }
        crate::protocol::set_frozen_png(&app.state::<crate::protocol::ProtocolStore>(), id, png)
    };
    if preload {
        token.push_str(&format!("&preload={id}"));
    } else if let Some(rect) = region {
        token.push_str(&format!("&region={}", region_string(&d, rect)));
    }
    let start = std::time::Instant::now();
    create_overlay_window(app, d.screen_frame, d.backing_scale, &token, preload)
        .map_err(|e| e.to_string())?;
    log::info!(
        "editor window build+place {:?} preload={preload}",
        start.elapsed()
    );
    #[cfg(windows)]
    platform::activate_self();
    Ok(())
}
fn complete(app: &AppHandle, id: Uuid, d: &CapturedDisplay, rect: [u32; 4]) -> Result<(), String> {
    let [x, y, width, height] = rect;
    let frame = d.rgba.as_ref().ok_or("missing frame")?;
    let png = encode(&image::imageops::crop_imm(frame.as_ref(), x, y, width, height).to_image())?;
    let state = app.state::<AppState>();
    let guard = state.library_transition.lock().unwrap();
    let r = logical(d, rect);
    let document = AnnotationDocument {
        schema_version: 1,
        canvas: AnnotationSize {
            width: r.width,
            height: r.height,
        },
        source_pixels: AnnotationPixelSize { width, height },
        marks: vec![],
    };
    let token = {
        let mut capture = state.capture.lock().unwrap();
        if !capture.session.as_ref().is_some_and(|s| s.capture_id == id) {
            return Err("stale selection".into());
        }
        stage_capture_annotation(&mut capture, "native", r, document)?
    };
    let pending = state.pending_capture_completion.lock().unwrap().is_some();
    let (session, feedback) = save_capture_confirmation(
        &state.capture,
        pending,
        id,
        Uuid::parse_str(&token).map_err(|e| e.to_string())?,
        |s| confirm_capture_inner(app, &state, s, &png, (width.into(), height.into()), None),
        |s| invalidate_capture_resources(app, s),
    )
    .map_err(|e| e.message)?;
    if let Some(asset) = feedback
        .preview
        .asset_id
        .as_ref()
        .and_then(|s| Uuid::parse_str(s).ok())
    {
        state.capture_pin_placements.lock().unwrap().remember(
            asset,
            crate::core::pin_placement::CapturePinPlacement::new(
                d.screen_frame,
                r,
                d.backing_scale,
                (width.into(), height.into()),
            ),
        );
    }
    *state.pending_capture_completion.lock().unwrap() = Some(PendingCaptureCompletion {
        session,
        preview: feedback.preview,
        monitor: feedback.monitor,
        pin_on_top: false,
    });
    drop(guard);
    finalize_confirmed_capture_after_overlay_destroyed(app, "native");
    Ok(())
}
pub(super) fn run(app: AppHandle, id: Uuid, mut d: CapturedDisplay) {
    // One background encode, never on the Slint pointer/render thread.
    let mut prepared = None;
    let intent = select(id, &d, || {
        if let Some(frame) = d.rgba.clone() {
            let mut display = d.clone();
            let target = app.clone();
            prepared = std::thread::Builder::new()
                .name("capture-png".into())
                .spawn(move || -> Result<_, String> {
                    let start = std::time::Instant::now();
                    if display.png_data.is_empty() {
                        display.png_data = encode(&frame)?.into();
                    }
                    log::info!("editor PNG {:?}", start.elapsed());
                    let bytes = display.png_data.clone();
                    let warm = cfg!(target_os = "macos")
                        && match open_editor(&target, id, display, None, true) {
                            Ok(()) => true,
                            Err(e) => {
                                clear_preload(id);
                                log::warn!("editor preload failed: {e}");
                                false
                            }
                        };
                    Ok((bytes, warm))
                })
                .ok();
        }
    });
    let released = std::time::Instant::now();
    let mut warm = None;
    if let Some(Ok(Ok((bytes, ready)))) = prepared.map(|task| task.join()) {
        d.png_data = bytes;
        if ready {
            warm = app.get_webview_window("overlay");
        }
    }
    log::info!(
        "editor preparation remaining at release {:?}",
        released.elapsed()
    );
    if matches!(intent, Ok(Intent::Cancel | Intent::Done(_))) {
        clear_preload(id);
        if let Some(window) = warm.take() {
            let _ = window.destroy();
        }
    }
    let region = match intent {
        Ok(Intent::Cancel) => return cancel(&app, id),
        Ok(Intent::Done(r)) => match complete(&app, id, &d, r) {
            Ok(()) => return,
            Err(e) => {
                log::error!("quick save failed: {e}");
                Some(r)
            }
        },
        Ok(Intent::Edit(r)) => {
            let target = app.clone();
            tauri::async_runtime::spawn(async move {
                tokio::time::sleep(std::time::Duration::from_secs(10)).await;
                if crate::fast_capture::dismiss(id).is_some() {
                    log::warn!("editor did not paint before timeout");
                    cancel(&target, id);
                }
            });
            r
        }
        Err(e) => {
            log::warn!("native overlay unavailable: {e}");
            None
        }
    };
    if let Some(window) = warm {
        let state = app.state::<AppState>();
        {
            let mut capture = state.capture.lock().unwrap();
            let Some(session) = capture.session.as_mut().filter(|s| s.capture_id == id) else {
                drop(capture);
                clear_preload(id);
                let _ = window.destroy();
                return;
            };
            session.overlay_labels = vec!["overlay".into()];
        }
        let value = region.map(|r| region_string(&d, r)).unwrap_or_default();
        if window.set_ignore_cursor_events(false).is_err() {
            cancel(&app, id);
            return;
        }
        let _ = window.set_focus();
        if let Some((_, tx)) = PRELOAD
            .lock()
            .unwrap()
            .as_ref()
            .filter(|(owner, _)| *owner == id)
        {
            tx.send_replace(Some(value));
            log::info!("editor region sent after {:?}", released.elapsed());
            return;
        }
        cancel(&app, id);
        return;
    }
    clear_preload(id);
    let show = move |target: &AppHandle| {
        if let Err(error) = web(target, id, d, region) {
            log::error!("overlay fallback failed: {error}");
            cancel(target, id);
        }
    };
    #[cfg(target_os = "linux")]
    {
        let target = app.clone();
        if app.run_on_main_thread(move || show(&target)).is_err() {
            cancel(&app, id)
        }
    }
    #[cfg(not(target_os = "linux"))]
    show(&app);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[tokio::test]
    async fn release_before_subscribe_is_retained_and_scoped_to_the_capture() {
        let owner = Uuid::new_v4();
        let stale = Uuid::new_v4();
        let (tx, _) = watch::channel(None);
        tx.send_replace(Some("1,2,3,4".to_owned()));
        *PRELOAD.lock().unwrap() = Some((owner, tx));
        clear_preload(stale);
        assert!(wait_region(stale).await.is_err());
        assert_eq!(wait_region(owner).await.unwrap(), "1,2,3,4");
        clear_preload(owner);
        assert!(wait_region(owner).await.is_err());
    }

    #[test]
    fn native_selection_preserves_physical_pixels_on_fractional_secondary() {
        let d = CapturedDisplay {
            rgba: None,
            png_data: Default::default(),
            pixel_width: 1920,
            pixel_height: 1080,
            screen_frame: Rect::new(-1280., 0., 1280., 720.),
            window_rects: Vec::new(),
            display_id: 1,
            display_identity: None,
            backing_scale: 1.5,
        };
        let r = logical(&d, [1103, 539, 817, 541]);
        assert_eq!((r.x * 1.5).round(), 1103.);
        assert_eq!((r.y * 1.5).round(), 539.);
        assert_eq!((r.width * 1.5).round(), 817.);
        assert_eq!((r.height * 1.5).round(), 541.);
    }
    #[test]
    fn fast_png_matches_exact_crop() {
        let frame =
            image::RgbaImage::from_fn(12, 9, |x, y| image::Rgba([x as u8, y as u8, 255, 255]));
        let png = encode(&image::imageops::crop_imm(&frame, 3, 4, 9, 5).to_image()).unwrap();
        let result = image::load_from_memory(&png).unwrap().to_rgba8();
        assert_eq!(result.dimensions(), (9, 5));
        for (x, y, pixel) in result.enumerate_pixels() {
            assert_eq!(pixel, frame.get_pixel(x + 3, y + 4));
        }
    }
}
