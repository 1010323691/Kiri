use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLTexture, MTLTextureType};
use slint::wgpu_30::wgpu::{self, hal, hal::api::Metal};
use std::ffi::c_void;

unsafe extern "C" {
    fn kiri_grab(device: *const c_void, display: u32) -> *mut c_void;
    fn kiri_size(texture: *const c_void, w: *mut u32, h: *mut u32);
    fn kiri_pixels(texture: *const c_void, dest: *mut u8);
}

// A single serial capture worker owns the CIContext. The retained texture is
// already initialized before ownership passes into wgpu.
pub fn capture(device: &wgpu::Device, display: u32) -> Option<wgpu::Texture> {
    unsafe {
        let metal = device.as_hal::<Metal>()?;
        let raw = kiri_grab(Retained::as_ptr(metal.raw_device()).cast(), display);
        drop(metal);
        import(device, raw)
    }
}
pub(super) unsafe fn import(device: &wgpu::Device, raw: *mut c_void) -> Option<wgpu::Texture> {
    unsafe {
        let texture = Retained::<ProtocolObject<dyn MTLTexture>>::from_raw(raw.cast())?;
        let (mut width, mut height) = (0, 0);
        kiri_size(raw, &mut width, &mut height);
        let size = wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        };
        let format = wgpu::TextureFormat::Rgba8Unorm;
        let native = hal::metal::Device::texture_from_raw(
            texture,
            format,
            MTLTextureType::Type2D,
            1,
            1,
            size.into(),
            None,
        );
        Some(device.create_texture_from_hal::<Metal>(
            native,
            &wgpu::TextureDescriptor {
                label: Some("Kiri frozen desktop"),
                size,
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING
                    | wgpu::TextureUsages::RENDER_ATTACHMENT,
                view_formats: &[],
            },
            wgpu::TextureUses::RESOURCE,
        ))
    }
}
pub fn pixels(texture: &wgpu::Texture) -> image::RgbaImage {
    let mut out = image::RgbaImage::new(texture.width(), texture.height());
    // Only imported shared RGBA8 textures reach this worker after GPU completion.
    unsafe {
        let native = texture.as_hal::<Metal>().unwrap();
        kiri_pixels(
            std::ptr::from_ref(native.raw_handle()).cast(),
            out.as_mut_ptr(),
        );
    }
    out
}

unsafe extern "C" {
    fn kiri_remember_origin();
    fn kiri_target() -> u32;
    fn kiri_restore_origin();
}
pub fn target() -> u32 {
    unsafe { kiri_target() }
}
pub fn remember_origin() {
    // Called from the Slint main thread before activating the overlay.
    unsafe { kiri_remember_origin() }
}
pub fn restore_origin() {
    // On the main thread, before ordering out the capture window.
    unsafe { kiri_restore_origin() }
}

pub fn focus_capture(window: &slint::winit_030::winit::window::Window) {
    unsafe extern "C" {
        fn kiri_focus_capture(view: *mut c_void);
    }
    with_view(window, |view| unsafe { kiri_focus_capture(view) });
}

pub fn saved_position() -> slint::LogicalPosition {
    unsafe extern "C" {
        fn kiri_saved_position(x: *mut f64, y: *mut f64);
    }
    let (mut x, mut y) = (0., 0.);
    unsafe { kiri_saved_position(&mut x, &mut y) };
    slint::LogicalPosition::new(x as f32, y as f32)
}

pub fn place_saved(window: &slint::winit_030::winit::window::Window, undo: bool) {
    unsafe extern "C" {
        fn kiri_place_saved(view: *mut c_void, height: f64);
    }
    with_view(window, |view| unsafe {
        kiri_place_saved(view, if undo { 60. } else { 124. })
    });
}

fn with_view(window: &slint::winit_030::winit::window::Window, f: impl FnOnce(*mut c_void)) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::AppKit(handle) = handle.as_raw()
    {
        f(handle.ns_view.as_ptr());
    }
}

pub fn setup_overlay(window: &slint::winit_030::winit::window::Window) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    unsafe extern "C" {
        fn kiri_setup_overlay(view: *mut c_void);
    }
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::AppKit(handle) = handle.as_raw()
    {
        // Borrow the NSView only while winit holds it on the main thread.
        unsafe { kiri_setup_overlay(handle.ns_view.as_ptr()) }
    }
}
unsafe extern "C" {
    fn kiri_prime(view: *mut c_void);
    fn kiri_reveal(view: *mut c_void);
}
pub fn stage(window: &slint::winit_030::winit::window::Window, reveal: bool) {
    use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
    if let Ok(handle) = window.window_handle()
        && let RawWindowHandle::AppKit(handle) = handle.as_raw()
    {
        unsafe {
            if reveal {
                kiri_reveal(handle.ns_view.as_ptr());
            } else {
                kiri_prime(handle.ns_view.as_ptr());
            }
        }
    }
}

thread_local! {
    static TRAY_UI: std::cell::RefCell<Option<slint::Weak<super::Overlay>>> = const {std::cell::RefCell::new(None)};
}
pub fn tray(ui: &super::Overlay) {
    use slint::ComponentHandle;
    unsafe extern "C" {
        fn kiri_tray(cb: extern "C" fn(i32), visible: extern "C" fn() -> u32);
    }
    extern "C" fn event(tag: i32) {
        TRAY_UI.with_borrow(|slot| {
            if let Some(weak) = slot {
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    super::commands::tray(&ui, tag as usize);
                });
            }
        });
    }
    TRAY_UI.with_borrow_mut(|slot| *slot = Some(ui.as_weak()));
    unsafe { kiri_tray(event, super::session::tray_commands) }
    localize_menu();
}

pub fn window_bounds(display: u32, (w, h): (i32, i32)) -> Vec<super::PxRect> {
    unsafe extern "C" {
        fn kiri_windows(display: u32, w: i32, h: i32, rects: *mut i32, max_count: usize) -> usize;
    }
    let mut rects = [[0i32; 4]; 256];
    let n = unsafe { kiri_windows(display, w, h, rects.as_mut_ptr().cast(), rects.len()) };
    rects
        .into_iter()
        .take(n)
        .map(|[x, y, w, h]| super::PxRect::new(x, y, w, h))
        .collect()
}

pub fn localize_menu() {
    unsafe extern "C" {
        fn kiri_menu_title(index: i32, title: *const std::ffi::c_char);
    }
    for (index, (zh, en)) in [
        ("打开素材库", "Open Library"),
        ("截图", "Screenshot"),
        ("暂停录屏", "Pause recording"),
        ("结束并保存", "Stop and save"),
        ("取消长图", "Cancel scrolling capture"),
        ("退出 Kiri Slint", "Quit Kiri Slint"),
        ("录屏", "Record"),
        ("文字识别", "Text Recognition"),
        ("继续录屏", "Resume recording"),
    ]
    .into_iter()
    .enumerate()
    {
        let text = super::locale::translate(zh, en);
        if let Ok(s) = std::ffi::CString::new(text.as_str()) {
            unsafe { kiri_menu_title(index as i32, s.as_ptr()) }
        }
    }
}
