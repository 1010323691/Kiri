use super::*;
use crate::{
    capture::CapturedDisplay,
    core::annotation::{AnnotationPixelSize, AnnotationSize},
    fast_capture::{select, Intent},
};
use uuid::Uuid;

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
        s.overlay_labels = vec!["overlay".into()];
        crate::protocol::set_frozen_png(&app.state::<crate::protocol::ProtocolStore>(), id, png)
    };
    if let Some(rect) = region {
        let r = logical(&d, rect);
        token.push_str(&format!("&region={},{},{},{}", r.x, r.y, r.width, r.height));
    }
    create_overlay_window(app, d.screen_frame, d.backing_scale, &token)
        .map_err(|e| e.to_string())?;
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
    let mut aborted = crate::fast_capture::aborts();
    let mut handoff = false;
    let mut prepared = None;
    let region = match select(id, &d, || {
        if d.png_data.is_empty() {
            if let Some(frame) = d.rgba.clone() {
                prepared = std::thread::Builder::new()
                    .name("capture-png".into())
                    .spawn(move || encode(&frame))
                    .ok();
            }
        }
    }) {
        Ok(Intent::Cancel) => return cancel(&app, id),
        Ok(Intent::Done(r)) => match complete(&app, id, &d, r) {
            Ok(()) => return,
            Err(e) => {
                log::error!("quick save failed: {e}");
                Some(r)
            }
        },
        Ok(Intent::Edit(r)) => {
            handoff = true;
            r
        }
        Err(e) => {
            log::warn!("native overlay unavailable: {e}");
            None
        }
    };
    if let Some(task) = prepared {
        if let Ok(Ok(bytes)) = task.join() {
            d.png_data = bytes.into();
        }
    }
    if handoff && *aborted.borrow() == Some(id) {
        return cancel(&app, id);
    }
    let show = move |target: &AppHandle| {
        if let Err(error) = web(target, id, d, region) {
            log::error!("overlay fallback failed: {error}");
            cancel(target, id);
        } else if handoff {
            // Arm only after creation so teardown cannot race a late builder
            // and leave an orphan window. watch also retains earlier Escape.
            let target = target.clone();
            tauri::async_runtime::spawn(async move {
                let timed_out = tokio::time::timeout(
                    std::time::Duration::from_millis(1500),
                    aborted.wait_for(|owner| *owner == Some(id)),
                )
                .await
                .is_err();
                if crate::fast_capture::dismiss(id).is_some() {
                    if timed_out {
                        log::warn!("editor paint timeout; cancelling capture");
                    }
                    cancel(&target, id);
                }
            });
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
