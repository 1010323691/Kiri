use super::*;
use std::{ffi::c_void, time::Duration};
unsafe extern "C" {
    fn kiri_test_texture(device: *const c_void) -> *mut c_void;
}
pub fn run_probe() -> anyhow::Result<()> {
    let instance = wgpu::Instance::default();
    let adapter = futures_lite::future::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) =
        futures_lite::future::block_on(adapter.request_device(&Default::default()))?;
    let t = unsafe {
        let native = device.as_hal::<wgpu::hal::api::Metal>().unwrap();
        let raw = kiri_test_texture(objc2::rc::Retained::as_ptr(native.raw_device()).cast());
        drop(native);
        macos::import(&device, raw).unwrap()
    };
    let second = unsafe {
        let native = device.as_hal::<wgpu::hal::api::Metal>().unwrap();
        let raw = kiri_test_texture(objc2::rc::Retained::as_ptr(native.raw_device()).cast());
        drop(native);
        macos::import(&device, raw).unwrap()
    };
    let data = macos::pixels(&t);
    eprintln!(
        "upper {:?}, lower {:?}",
        data.get_pixel(10, 10),
        data.get_pixel(10, 2150)
    );
    assert_eq!(data.get_pixel(10, 10).0, [255, 0, 0, 255]);
    assert_eq!(data.get_pixel(10, 2150).0, [0, 0, 255, 255]);
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("femtovg-wgpu".into())
        .require_wgpu_30(slint::wgpu_30::WGPUConfiguration::Manual {
            instance,
            adapter,
            device: device.clone(),
            queue,
        })
        .select()?;
    let ui = Overlay::new()?;
    let temp = tempfile::tempdir()?;
    let jobs = work::spawn(ui.as_weak(), device, temp.path().to_owned());
    DESKTOP.with_borrow_mut(|slot| {
        *slot = Some(Desktop {
            sessions: Sessions::default(),
            active: None,
            jobs,
            loading: false,
        })
    });
    bind(&ui);
    macos::remember_origin();
    let id = desktop(|d| d.sessions.start());
    receive(&ui, Reply::Frame(id, Ok(Frozen::Metal(t.clone()))));
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(350), move || {
        let ui = weak.unwrap();
        assert!(desktop(|d| d.active.as_ref().unwrap().pixels.is_some()));
        ui.invoke_input(1, 0.2, 0.2);
        for i in 0..1000 {
            ui.invoke_input(0, 0.2 + i as f32 / 2000., 0.6);
        }
        ui.invoke_input(2, 0.8, 0.8);
        assert!(ui.get_selected());
        ui.invoke_action("rect".into());
        ui.invoke_input(1, 0.3, 0.3);
        ui.invoke_input(2, 0.4, 0.4);
        assert_eq!(slint::Model::row_count(&ui.get_marks()), 1);
        for key in ["line", "arrow", "ink"] {
            ui.invoke_action(key.into());
            ui.invoke_input(1, 0.3, 0.3);
            for i in 0..1000 {
                ui.invoke_input(0, 0.3 + i as f32 / 3000., 0.6);
            }
            ui.invoke_input(2, 0.7, 0.7);
        }
        ui.invoke_action("undo".into());
        assert_eq!(slint::Model::row_count(&ui.get_marks()), 3);
        ui.invoke_action("redo".into());
        assert_eq!(slint::Model::row_count(&ui.get_marks()), 4);
        desktop(|d| {
            let a = d.active.as_ref().unwrap();
            assert_eq!(a.marks[3].samples(), 1002);
        });
        ui.invoke_action("text".into());
        ui.invoke_input(1, 0.25, 0.25);
        ui.invoke_input(2, 0.45, 0.45);
        assert!(ui.get_typing());
        ui.set_content("中文\nKiri".into());
        ui.invoke_action("apply-text".into());
        assert!(!ui.get_typing());
        for key in ["blur", "mosaic"] {
            ui.invoke_action(key.into());
            ui.invoke_input(1, 0.4, 0.4);
            ui.invoke_input(2, 0.5, 0.5);
        }
        ui.invoke_action("undo".into());
        ui.invoke_action("redo".into());
        slint::Timer::single_shot(Duration::from_millis(900), move || {
            assert_eq!(ui.get_baked().size().width, 2304);
            assert_eq!(slint::Model::row_count(&ui.get_marks()), 0);
            ui.invoke_action("undo".into());
            ui.invoke_action("cancel".into());
            assert!(!ui.get_selected() && ui.get_frame().size().width == 1);
            macos::remember_origin();
            let next = desktop(|d| d.sessions.start());
            receive(&ui, Reply::Frame(id, Ok(Frozen::Metal(t.clone()))));
            assert!(!ui.window().is_visible());
            receive(&ui, Reply::Frame(next, Ok(Frozen::Metal(second))));
            assert_eq!(ui.get_w(), 0.);
            assert_eq!(slint::Model::row_count(&ui.get_marks()), 0);
            slint::Timer::single_shot(Duration::from_millis(250), move || {
                assert_eq!(ui.get_baked().size().width, 0);
                desktop(|d| {
                    d.active.as_mut().unwrap().windows = vec![PxRect::new(10, 10, 1500, 900)]
                });
                ui.invoke_input(1, 0.1, 0.1);
                ui.invoke_input(2, 0.1, 0.1);
                assert!(ui.get_selected());
                ui.invoke_action("size".into());
                assert_eq!(ui.get_width_text().as_str(), "1500");
                ui.set_width_text("640".into());
                ui.set_height_text("480".into());
                ui.invoke_action("resize".into());
                assert_eq!(
                    desktop(|d| d.active.as_ref().unwrap().selection.rect()),
                    Some(PxRect::new(10, 10, 640, 480))
                );
                close(&ui);
                slint::quit_event_loop().unwrap();
            });
        });
    });
    slint::run_event_loop_until_quit()?;
    Ok(())
}
