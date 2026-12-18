use objc2::{rc::Retained, runtime::ProtocolObject};
use objc2_metal::{MTLTexture, MTLTextureType};
use slint::wgpu_30::wgpu::{self, hal, hal::api::Metal};
use std::ffi::c_void;

unsafe extern "C" {
    fn kiri_grab(device: *const c_void) -> *mut c_void;
    fn kiri_size(texture: *const c_void, w: *mut u32, h: *mut u32);
    fn kiri_pixels(texture: *const c_void, dest: *mut u8);
}

// A single serial capture worker owns the CIContext. The retained texture is
// already initialized before ownership passes into wgpu.
pub fn capture(device: &wgpu::Device) -> Option<wgpu::Texture> {
    unsafe {
        let metal = device.as_hal::<Metal>()?;
        let raw = kiri_grab(Retained::as_ptr(metal.raw_device()).cast());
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
    fn kiri_restore_origin();
}
pub fn remember_origin() {
    // Called from the Slint main thread before activating the overlay.
    unsafe { kiri_remember_origin() }
}
pub fn restore_origin() {
    // AppKit defers activation to the next run loop turn.
    unsafe { kiri_restore_origin() }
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
        fn kiri_tray(cb: extern "C" fn(i32));
    }
    extern "C" fn event(tag: i32) {
        TRAY_UI.with_borrow(|slot| {
            if let Some(weak) = slot {
                let _ = weak.upgrade_in_event_loop(move |ui| {
                    if tag == 0 {
                        super::library::open(&ui);
                    } else if tag == 1 {
                        ui.invoke_start();
                    } else if (2..=4).contains(&tag) {
                        super::session::control(["pause", "finish", "cancel"][(tag - 2) as usize]);
                    } else {
                        if super::session::active() {
                            super::library::error("请先结束录屏或长图会话".into());
                        } else if super::library::current().is_some_and(|u| u.get_busy()) {
                            super::library::error("导出中，请先取消或等待完成".into());
                        } else if super::photo::can_leave() && super::movie::can_leave() {
                            let _ = slint::quit_event_loop();
                        }
                    }
                });
            }
        });
    }
    TRAY_UI.with_borrow_mut(|slot| *slot = Some(ui.as_weak()));
    unsafe { kiri_tray(event) }
}
