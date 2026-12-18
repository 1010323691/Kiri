//! Offscreen snapshots of the actual Slint components. Never reads a library or desktop.
use slint::{
    ComponentHandle,
    platform::{
        WindowAdapter,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    },
};
use std::rc::Rc;
slint::include_modules!();
#[path = "../src/library/grid.rs"]
mod grid;
struct Screen(Rc<MinimalSoftwareWindow>);
impl slint::platform::Platform for Screen {
    fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
        Ok(self.0.clone())
    }
}
fn main() -> anyhow::Result<()> {
    let dir = std::env::args_os()
        .nth(1)
        .map(std::path::PathBuf::from)
        .expect("output directory");
    std::fs::create_dir_all(&dir)?;
    let win = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(Screen(win.clone()))).unwrap();
    let click = |x: f32, y: f32| {
        use slint::platform::{PointerEventButton, WindowEvent};
        let position = slint::LogicalPosition::new(x, y);
        win.window()
            .dispatch_event(WindowEvent::PointerMoved { position });
        win.window().dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        win.window().dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
    };
    let snap = |name: &str, w: u32, h: u32| {
        win.set_size(slint::PhysicalSize::new(w, h));
        let mut pixels = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(w, h);
        win.request_redraw();
        assert!(win.draw_if_needed(|renderer| {
            renderer.render(pixels.make_mut_slice(), w as usize);
        }));
        image::save_buffer(
            dir.join(format!("{name}.png")),
            pixels.as_bytes(),
            w,
            h,
            image::ColorType::Rgb8,
        )
        .unwrap();
    };
    let img = slint::Image::load_from_path(
        std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../src-tauri/tests/fixtures/linux-ocr.png")
            .as_path(),
    )?;
    {
        let u = Library::new()?;
        u.set_mac(true);
        grid::bind(&u);
        let list = (0..12)
            .map(|i| AssetRow {
                uid: i.to_string().into(),
                name: "工作笔记".into(),
                day: "今天".into(),
                thumb: img.clone(),
                favorite: i == 1,
                detail: "640 × 120".into(),
                summary: "识别结果 / 工作记录".into(),
                ..Default::default()
            })
            .collect::<Vec<_>>();
        u.set_rows(slint::ModelRc::new(slint::VecModel::from(list)));
        u.invoke_reflow();
        u.show()?;
        snap("library", 1100, 760);
        assert_eq!(u.get_columns(), 4);
        assert_eq!(u.invoke_locate_row(319.), 4);
        let selected = Rc::new(std::cell::RefCell::new(slint::SharedString::default()));
        let output = selected.clone();
        u.on_select_asset(move |id| *output.borrow_mut() = id);
        click(320., 270.);
        assert_eq!(selected.borrow().as_str(), "0");
        snap("library-small", 940, 640);
        assert_eq!(u.get_columns(), 3);
        u.set_section(5);
        snap("history", 1100, 760);
        u.set_settings(true);
        u.set_login_ready(true);
        u.set_dock(true);
        u.set_pretty_keys(slint::ModelRc::new(slint::VecModel::from(
            ["⇧ ⌘ A", "⇧ ⌘ R", "⇧ ⌘ T", "⇧ ⌘ L", "⇧ ⌘ P", "⇧ ⌘ S"]
                .map(slint::SharedString::from)
                .to_vec(),
        )));
        snap("settings", 940, 640);
        for (i, x) in [216., 277., 350., 416.].into_iter().enumerate() {
            click(x, 82.);
            assert_eq!(u.get_settings_tab(), i as i32);
            snap(&format!("tab{i}"), 1100, 760);
            snap(&format!("small-tab{i}"), 940, 640);
        }
        u.set_settings(false);
        u.set_viewer(true);
        u.set_title_text("截图示例".into());
        u.set_picture(img.clone());
        u.set_uid("1".into());
        u.set_section(0);
        snap("viewer", 1100, 760);
        u.set_movie(true);
        u.set_can_video(true);
        u.set_native_effects(true);
        u.set_duration(8.);
        u.set_editing(true);
        u.set_clips(slint::ModelRc::new(slint::VecModel::from(vec![
            ClipBlock {
                offset: 0.,
                fraction: 0.4,
                start: 0.,
                end: 3.,
                speed: 1.,
            },
            ClipBlock {
                offset: 0.4,
                fraction: 0.6,
                start: 3.,
                end: 8.,
                speed: 1.,
            },
        ])));
        snap("movie", 1100, 760);
        u.hide()?;
    }
    {
        let u = Overlay::new()?;
        u.set_sessions(true);
        u.set_frame(img.clone());
        u.set_tool("move".into());
        u.set_magnify(true);
        u.show()?;
        snap("modes", 1100, 680);
        // Deliberately leave Rust motion unflushed. A first hover must sample
        // the live physical pixel, including at the clipped desktop edges.
        let mut pattern = slint::SharedPixelBuffer::<slint::Rgb8Pixel>::new(2200, 1360);
        for (i, p) in pattern.make_mut_slice().iter_mut().enumerate() {
            *p = slint::Rgb8Pixel::new((i % 2200) as u8, (i / 2200) as u8, 103);
        }
        u.set_frame(slint::Image::from_rgb8(pattern));
        for (name, x, y, cx, cy) in [
            ("lens", 314, 301, 395, 382),
            ("lens-start", 1, 1, 82, 82),
            ("lens-origin", 0, 0, 81, 81),
            ("lens-end", 1099, 679, 1016, 596),
        ] {
            u.set_at_origin(x == 0 && y == 0);
            win.window()
                .dispatch_event(slint::platform::WindowEvent::PointerMoved {
                    position: slint::LogicalPosition::new(x as f32, y as f32),
                });
            snap(name, 1100, 680);
            assert_eq!((u.get_sample_x(), u.get_sample_y()), (2 * x, 2 * y));
            let rendered = image::open(dir.join(format!("{name}.png")))?.to_rgb8();
            assert_eq!(
                rendered.get_pixel(cx, cy).0,
                [(2 * x) as u8, (2 * y) as u8, 103]
            );
            assert_eq!(rendered.get_pixel(cx - 4, cy).0, [0, 170, 255]);
        }
        u.set_frame(img.clone());
        click(550., 65.);
        assert_eq!(u.get_mode(), 1);
        click(470., 65.);
        assert_eq!(u.get_mode(), 0);
        u.set_magnify(false);
        u.set_selected(true);
        u.set_l(0.15);
        u.set_t(0.12);
        u.set_w(0.7);
        u.set_h(0.55);
        u.set_status("1540 × 748".into());
        u.set_tool("ink".into());
        u.global::<Brush>().set_pen(3);
        snap("overlay", 1100, 680);
        u.hide()?;
    }
    {
        let u = SessionPanel::new()?;
        u.set_click_supported(true);
        u.set_status("3840 × 2160".into());
        u.show()?;
        snap("record", 436, 204);
        u.set_started(true);
        u.set_countdown(true);
        snap("countdown", 112, 112);
        u.set_countdown(false);
        u.set_status("01:20".into());
        snap("control", 270, 44);
        u.set_scrolling(true);
        u.set_preview(img.clone());
        snap("scroll", 306, 256);
        u.hide()?;
    }
    {
        let u = Photo::new()?;
        u.set_picture(img.clone());
        u.show()?;
        snap("editor", 980, 700);
        assert_eq!(u.get_tool(), 11);
        click(93., 26.);
        assert_eq!(u.get_tool(), 3);
        snap("editor-pen", 980, 700);
        u.hide()?;
    }
    {
        let u = ToastWindow::new()?;
        u.set_preview(img.clone());
        u.set_detail("3840 × 2160".into());
        u.show()?;
        snap("toast", 360, 124);
        let log = Rc::new(std::cell::RefCell::new(Vec::new()));
        let events = log.clone();
        u.on_action(move |op| events.borrow_mut().push(op.to_string()));
        for x in [151., 226., 300.] {
            click(x, 85.);
        }
        assert_eq!(&*log.borrow(), &["copy", "pin", "trash"]);
        u.set_undo(true);
        snap("undo", 360, 60);
        click(300., 30.);
        assert_eq!(log.borrow().last().unwrap(), "undo");
        u.hide()?;
        let c = ConfirmWindow::new()?;
        c.set_title_text("清空回收站".into());
        c.set_message("永久删除回收站中的 12 项？此操作无法撤销。".into());
        c.set_accept_text("永久删除".into());
        c.show()?;
        snap("confirm", 340, 164);
        let log = Rc::new(std::cell::RefCell::new(Vec::new()));
        let events = log.clone();
        c.on_decide(move |answer| events.borrow_mut().push(answer));
        click(191., 126.);
        click(275., 126.);
        assert_eq!(&*log.borrow(), &[false, true]);
        c.hide()?;
    }
    {
        let u = Pin::new()?;
        u.set_picture(img);
        u.show()?;
        snap("pin", 500, 300);
        click(250., 273.);
        snap("pin-menu", 500, 300);
        u.hide()?;
    }
    {
        let u = Recognition::new()?;
        u.set_caption("识别文本".into());
        u.set_result("Kiri · 文字识别".into());
        u.show()?;
        snap("ocr", 620, 440);
        u.set_qr(true);
        u.set_caption("二维码".into());
        snap("qr", 620, 440);
        u.hide()?;
    }
    Ok(())
}
