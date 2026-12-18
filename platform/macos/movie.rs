use super::*;
use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
use std::ffi::{CString, c_char, c_void};
unsafe extern "C" {
    pub(super) fn kiri_video_open(
        view: *mut c_void,
        path: *const c_char,
        effects: *const VideoEffect,
        count: usize,
        layers: *const c_void,
        len: usize,
        order: *const usize,
    ) -> bool;
    pub(super) fn kiri_video_close();
    pub(super) fn kiri_video_layout(x: f64, y: f64, w: f64, h: f64, hide: bool);
    pub(super) fn kiri_video_time() -> f64;
    pub(super) fn kiri_video_seek(position: f64, exact: bool);
    pub(super) fn kiri_video_rate(rate: f32);
}
pub(super) fn attach(ui: &Library, source: &std::path::Path, project: &VideoProject) -> Result<()> {
    let effects = effect_list(project);
    let layers = overlay_list(project)?;
    let path = CString::new(source.as_os_str().as_encoded_bytes())?;
    let opened = kiri_desktop::with_preview_layers(&effects, &layers, |ptr, len, order| {
        ui.window().with_winit_window(|w| {
            let Ok(handle) = w.window_handle() else {
                return false;
            };
            let RawWindowHandle::AppKit(h) = handle.as_raw() else {
                return false;
            };
            unsafe {
                kiri_video_open(
                    h.ns_view.as_ptr(),
                    path.as_ptr(),
                    effects.as_ptr(),
                    effects.len(),
                    ptr,
                    len,
                    order.as_ptr(),
                )
            }
        })
    })?;
    ensure!(opened == Some(true), "无法打开 AVFoundation 预览");
    Ok(())
}
