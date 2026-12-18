#![cfg_attr(windows, windows_subsystem = "windows")]
mod geom;
mod selection;
use geom::PxRect;
use selection::{Button, Input, Outcome, Phase, SelectionMachine};
use slint::{ComponentHandle, winit_030::WinitWindowAccessor};
use std::io::{BufRead, Read};
use std::{cell::RefCell, rc::Rc};

slint::slint! {
export component Overlay inherits Window {
    no-frame: true;
    always-on-top: true;
    background: #101214;
    in property <image> frame;
    in property <int> px;
    in property <int> py;
    in property <bool> magnify;
    in property <float> l;
    in property <float> t;
    in property <float> w;
    in property <float> h;
    in property <string> status;
    in property <bool> pending;
    private property <length> a: l * self.width;
    private property <length> b: t * self.height;
    private property <length> c: w * self.width;
    private property <length> d: h * self.height;
    callback nudge(int,int);
    callback input(int,float,float);
    callback action(string);
    // The source is in physical pixels. The overlay and pointer use logical points.
    desktop := Image {
        x: 0px; y: 0px;
        width: root.width; height: root.height;
        source: root.frame; image-fit: fill;
    }
    out property <float> frame-w: desktop.width / 1px;
    out property <float> frame-h: desktop.height / 1px;
    // Slint centres a sized child on any axis without an explicit origin.
    // Anchor every strip so they tile the complement of the selection once.
    Rectangle {
        x: 0px; y: 0px; width: root.width; height: root.b;
        background: #0007;
    }
    Rectangle {
        x: 0px; y: root.b + root.d;
        width: root.width; height: max(0px, root.height - self.y);
        background: #0007;
    }
    Rectangle {
        x: 0px; y: root.b; width: root.a; height: root.d;
        background: #0007;
    }
    Rectangle {
        x: root.a + root.c; y: root.b;
        width: max(0px, root.width - self.x); height: root.d;
        background: #0007;
    }
    if root.w > 0: Rectangle {
        x:root.a; y:root.b; width:root.c; height:root.d;
        border-width:1px; border-color:#53c8ff;
        for p in [{u:0,v:0},{u:1,v:0},{u:2,v:0},{u:0,v:1},{u:2,v:1},{u:0,v:2},{u:1,v:2},{u:2,v:2}]: Rectangle {
            x:parent.width * p.u / 2 - 3px; y:parent.height * p.v / 2 - 3px;
            width:6px; height:6px; border-radius:3px; background:white;
        }
    }
    if root.magnify && area.has-hover && !area.pressed: Rectangle {
        x: area.mouse-x + 152px > root.width ? area.mouse-x - 146px : area.mouse-x + 18px;
        y: area.mouse-y + 152px > root.height ? area.mouse-y - 146px : area.mouse-y + 18px;
        width:126px; height:126px; background:#141920; border-radius:6px;
        Image {
            x:3px; y:3px; width:120px; height:120px; source:root.frame;
            source-clip-x: max(0,min(root.px - 7,root.frame.width - 15));
            source-clip-y: max(0,min(root.py - 7,root.frame.height - 15));
            source-clip-width:15; source-clip-height:15; image-fit:fill; image-rendering:pixelated;
        }
        Rectangle {
            x: 3px + 8px * (root.px - max(0,min(root.px - 7,root.frame.width - 15)));
            y: 3px + 8px * (root.py - max(0,min(root.py - 7,root.frame.height - 15)));
            width:8px; height:8px; border-width:1px; border-color:#00aaff;
        }
    }
    focus := FocusScope {
        key-pressed(e) => {
            if (e.text == Key.LeftArrow) { root.nudge(-1,0); return accept; }
            if (e.text == Key.RightArrow) { root.nudge(1,0); return accept; }
            if (e.text == Key.UpArrow) { root.nudge(0,-1); return accept; }
            if (e.text == Key.DownArrow) { root.nudge(0,1); return accept; }
            if (e.text == Key.Escape) { root.action("cancel"); return accept; }
            if (e.text == Key.Return) { root.action("done"); return accept; }
            if (e.text == "e") { root.action("edit"); return accept; }
            if (e.modifiers.control && e.text == "c") { root.action("color"); return accept; }
            return reject;
        }
    }
    forward-focus: focus;
    area := TouchArea {
        mouse-cursor: crosshair;
        pointer-event(e) => {
            if (e.kind == PointerEventKind.down || e.kind == PointerEventKind.up) {
                root.input(e.button == PointerEventButton.right ? (e.kind == PointerEventKind.down ? 3 : 4) : (e.kind == PointerEventKind.down ? 1 : 2), self.mouse-x / root.width,self.mouse-y / root.height);
            }
        }
        moved => { root.input(0,self.mouse-x / root.width,self.mouse-y / root.height); }
    }
    if !root.pending: Rectangle {
        x: 16px; y:16px; width:220px; height:30px; background:#161b24ed; border-radius:7px;
        Text {text:root.status; color:white; font-size:13px; horizontal-alignment:center; vertical-alignment:center;}
    }

}
}
struct Session {
    id: String,
    w: i32,
    h: i32,
    selection: SelectionMachine,
    windows: Vec<PxRect>,
    press: Option<(i32, i32, bool)>,
    queued: Option<String>,
    pixels: slint::SharedPixelBuffer<slint::Rgba8Pixel>,
    color: String,
}
fn paint(ui: &Overlay, s: &Session, r: PxRect) {
    ui.set_l(r.x as f32 / s.w as f32);
    ui.set_t(r.y as f32 / s.h as f32);
    ui.set_w(r.w as f32 / s.w as f32);
    ui.set_h(r.h as f32 / s.h as f32);

    ui.set_status(
        if r.is_empty() {
            format!("{}, {}    {}", ui.get_px(), ui.get_py(), s.color)
        } else {
            format!("{} × {}    {}", r.w, r.h, s.color)
        }
        .into(),
    );
}
fn withdraw(ui: &Overlay) {
    // Order out before Slint drops the native window. Restore AppKit's
    // presentation options while the original winit handle still exists.
    #[cfg(target_os = "macos")]
    ui.window().with_winit_window(|w| {
        use slint::winit_030::winit::platform::macos::WindowExtMacOS;
        w.set_visible(false);
        w.set_simple_fullscreen(false);
    });
    let _ = ui.hide();
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    run(|_, _| {})
}

pub fn run(on_shown: fn(&Overlay, &str)) -> Result<(), Box<dyn std::error::Error>> {
    let backend = slint::BackendSelector::new();
    #[cfg(target_os = "macos")]
    let backend = {
        use slint::winit_030::winit::{
            event_loop::EventLoop,
            platform::macos::{ActivationPolicy, EventLoopBuilderExtMacOS},
        };
        let mut builder = EventLoop::with_user_event();
        builder
            .with_activation_policy(ActivationPolicy::Accessory)
            .with_default_menu(false)
            .with_activate_ignoring_other_apps(false);
        backend.with_winit_event_loop_builder(builder)
    };
    backend
        .backend_name("winit".into())
        .renderer_name(
            if std::env::args().any(|a| a == "--cpu") {
                "software"
            } else {
                "femtovg-wgpu"
            }
            .into(),
        )
        .select()?;
    let ui = Overlay::new()?;
    let state = Rc::new(RefCell::new(None::<Session>));
    let weak = ui.as_weak();
    let inner = state.clone();
    ui.on_action(move |action| {
        let Some(ui) = weak.upgrade() else { return };
        let mut slot = inner.borrow_mut();
        let Some(s) = slot.as_mut() else { return };
        if ui.get_pending() && action != "dismiss" {
            if action == "cancel" && s.queued.as_deref() != Some("cancel") {
                // Escape never depends on a WebKit paint or a parent reply.
                // Retain the session solely to acknowledge the matching dismiss.
                s.queued = Some("cancel".into());
                withdraw(&ui);
                println!("{} abort", s.id);
            } else if action == "done" && s.queued.is_none() {
                s.queued = Some("done".into());
            }
            return;
        }
        if action == "color" {
            if !s.color.is_empty() {
                println!("{} color {}", s.id, s.color);
            }
            return;
        }
        let r = s.selection.rect().unwrap_or_default();
        if action == "done" && (r.w < 3 || r.h < 3) {
            return;
        }
        if action == "edit" {
            ui.set_pending(true);
            ui.set_magnify(false);
            println!("{} edit {} {} {} {}", s.id, r.x, r.y, r.w, r.h);
            return;
        }
        withdraw(&ui);
        ui.set_frame(Default::default());
        ui.set_magnify(false);
        ui.set_l(0.);
        ui.set_t(0.);
        ui.set_w(0.);
        ui.set_h(0.);
        ui.set_status(Default::default());
        if action == "dismiss" {
            println!("{} hidden {}", s.id, s.queued.as_deref().unwrap_or("none"));
        } else {
            println!("{} {} {} {} {} {}", s.id, action, r.x, r.y, r.w, r.h);
        }
        *slot = None;
    });
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            ui.invoke_action("cancel".into());
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
    let weak = ui.as_weak();
    let inner = state.clone();
    ui.on_nudge(move |x, y| {
        let Some(ui) = weak.upgrade() else { return };
        if ui.get_pending() {
            return;
        }
        if let Some(s) = inner.borrow_mut().as_mut() {
            if s.selection.nudge(x, y) {
                paint(&ui, s, s.selection.rect().unwrap_or_default())
            }
        }
    });
    let weak = ui.as_weak();
    let inner = state.clone();
    ui.on_input(move |kind, u, v| {
        let Some(ui) = weak.upgrade() else { return };
        let mut slot = inner.borrow_mut();
        let Some(s) = slot.as_mut() else { return };
        if ui.get_pending() {
            return;
        }
        let (x, y) = (
            ((u * s.w as f32).round() as i32).clamp(0, s.w),
            ((v * s.h as f32).round() as i32).clamp(0, s.h),
        );
        let at = 4 * (y.min(s.h - 1) * s.w + x.min(s.w - 1)) as usize;
        s.color = format!(
            "#{:02X}{:02X}{:02X}",
            s.pixels.as_bytes()[at],
            s.pixels.as_bytes()[at + 1],
            s.pixels.as_bytes()[at + 2]
        );
        ui.set_px(x.min(s.w - 1));
        ui.set_py(y.min(s.h - 1));
        ui.set_magnify(s.w >= 15 && s.h >= 15);
        let hover = s.windows.iter().copied().find(|r| r.contains(x, y));
        let event = match kind {
            1 | 3 => {
                s.press = (kind == 1).then(|| (x, y, s.selection.rect().is_none()));

                Input::Press {
                    monitor: 0,
                    x,
                    y,
                    button: if kind == 1 {
                        Button::Left
                    } else {
                        Button::Right
                    },
                }
            }
            2 => Input::Release {
                monitor: 0,
                x,
                y,
                button: Button::Left,
            },
            0 => Input::Move { monitor: 0, x, y },
            _ => return,
        };
        let out = s.selection.handle(event);
        if kind == 0
            && s.press
                .is_some_and(|(a, b, _)| (x - a).abs() >= 3 || (y - b).abs() >= 3)
        {
            s.press = None;
        }
        if kind == 2 {
            if let Some((a, b, true)) = s.press.take()
                && (x - a).abs() < 3
                && (y - b).abs() < 3
                && let Some(r) = hover
            {
                s.selection.set_selection(0, r);
            }
        }
        if out == Outcome::Cancelled {
            drop(slot);
            ui.invoke_action("cancel".into());
            return;
        }
        paint(&ui, s, s.selection.rect().or(hover).unwrap_or_default());
        if kind == 2
            && s.selection.phase() == Phase::Selected
            // The editor requires three logical points on both axes.
            && s.selection.rect().is_some_and(|r| {
                r.w >= 3 && r.h >= 3 &&
                r.w as f32 * ui.get_frame_w() >= 3. * s.w as f32 &&
                r.h as f32 * ui.get_frame_h() >= 3. * s.h as f32
            })
        {
            drop(slot);
            ui.invoke_action("edit".into());
        }
    });
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut reader = std::io::stdin().lock();
        let mut mapping = None;
        println!("ready");
        loop {
            let mut line = String::new();
            if reader.read_line(&mut line).unwrap_or(0) == 0 {
                std::process::exit(0)
            }
            let meta: serde_json::Value = serde_json::from_str(&line).unwrap();
            if let Some(id) = meta["dismiss"].as_str() {
                let id = id.to_owned();
                let weak = weak.clone();
                slint::invoke_from_event_loop(move || {
                    let current = ACTIVE.with(|f| {
                        f.borrow()
                            .as_ref()
                            .unwrap()
                            .borrow()
                            .as_ref()
                            .is_some_and(|s| s.id == id)
                    });
                    if let Some(ui) = weak.upgrade()
                        && current
                        && ui.get_pending()
                    {
                        ui.invoke_action("dismiss".into());
                    }
                })
                .unwrap();
                continue;
            }
            if let Some(key) = meta["map"].as_str() {
                mapping = kiri_frame::Mapping::open(key, false).ok();
                println!("{}", if mapping.is_some() { "mapped" } else { "pipe" });
                continue;
            }
            let (w, h) = (
                meta["w"].as_i64().unwrap() as i32,
                meta["h"].as_i64().unwrap() as i32,
            );
            assert!(w > 0 && h > 0 && i64::from(w) * i64::from(h) <= 67108864);
            let mut pixels = slint::SharedPixelBuffer::<slint::Rgba8Pixel>::new(w as u32, h as u32);
            if meta["shared"] == true {
                mapping.as_mut().unwrap().read(pixels.make_mut_bytes());
            } else {
                reader.read_exact(pixels.make_mut_bytes()).unwrap();
            }
            let weak = weak.clone();
            slint::invoke_from_event_loop(move || {
                let ui = weak.upgrade().unwrap();
                ui.set_frame(slint::Image::from_rgba8(pixels.clone()));
                let windows = meta["windows"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|r| {
                        let n = |i: usize| r[i].as_i64().unwrap() as i32;
                        PxRect::new(n(0), n(1), n(2), n(3)).clamp_to(w, h)
                    })
                    .collect();
                let s = Session {
                    id: meta["id"].as_str().unwrap().into(),
                    w,
                    h,
                    selection: SelectionMachine::new(vec![(w, h)], vec![8]),
                    windows,
                    press: None,
                    queued: None,
                    pixels,
                    color: String::new(),
                };
                ui.set_px(0);
                ui.set_py(0);
                ui.set_pending(false);
                ui.set_magnify(false);
                paint(&ui, &s, PxRect::default());
                ACTIVE.with(|f| f.borrow().as_ref().unwrap().replace(Some(s)));
                ui.show().unwrap();
                let x = meta["x"].as_i64().unwrap() as i32;
                let y = meta["y"].as_i64().unwrap() as i32;
                // On re-entry Slint may create the replacement window on the
                // next event-loop turn. Apply placement and focus to it before
                // acknowledging the frame, without retaining it across hide.
                slint::spawn_local(async move {
                    let ww = ui.window().winit_window().await.unwrap();
                    #[cfg(target_os = "macos")]
                    {
                        use slint::winit_030::winit::raw_window_handle::{
                            HasWindowHandle, RawWindowHandle,
                        };
                        use slint::winit_030::winit::{
                            dpi::LogicalPosition, platform::macos::WindowExtMacOS,
                        };
                        if let Ok(handle) = ww.window_handle()
                            && let RawWindowHandle::AppKit(handle) = handle.as_raw()
                        {
                            // SAFETY: winit owns the NSView during this borrow,
                            // and Slint dispatches here on the AppKit main thread.
                            let view =
                                unsafe { handle.ns_view.cast::<objc2_app_kit::NSView>().as_ref() };
                            if let Some(window) = view.window() {
                                window.setAnimationBehavior(
                                    objc2_app_kit::NSWindowAnimationBehavior::None,
                                );
                            }
                        }
                        ww.set_outer_position(LogicalPosition::new(x, y));
                        ww.set_simple_fullscreen(true);
                    }
                    #[cfg(not(target_os = "macos"))]
                    {
                        let target = ww
                            .available_monitors()
                            .find(|m| m.position().x == x && m.position().y == y);
                        ww.set_fullscreen(Some(
                            slint::winit_030::winit::window::Fullscreen::Borderless(target),
                        ));
                    }
                    ww.focus_window();
                    drop(ww);
                    let id = meta["id"].as_str().unwrap();
                    println!("{id} shown");
                    on_shown(&ui, id);
                })
                .unwrap();
            })
            .unwrap();
        }
    });
    ACTIVE.with(|f| f.replace(Some(state)));
    slint::run_event_loop_until_quit()?;
    Ok(())
}
thread_local! {static ACTIVE:RefCell<Option<Rc<RefCell<Option<Session>>>>>=const{RefCell::new(None)};}

#[cfg(test)]
#[test]
fn frozen_frame_matches_window_on_scaled_displays() {
    use slint::platform::{
        Platform, WindowAdapter, WindowEvent,
        software_renderer::{MinimalSoftwareWindow, RepaintBufferType},
    };
    use slint::{PhysicalSize, PlatformError, Rgb8Pixel};
    struct TestPlatform(Rc<MinimalSoftwareWindow>);
    impl Platform for TestPlatform {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, PlatformError> {
            Ok(self.0.clone())
        }
    }
    let surface = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    slint::platform::set_platform(Box::new(TestPlatform(surface.clone()))).unwrap();
    let ui = Overlay::new().unwrap();
    let (width, height) = (1920usize, 1080usize);
    let mut image = slint::SharedPixelBuffer::<Rgb8Pixel>::new(width as _, height as _);
    for (i, pixel) in image.make_mut_slice().iter_mut().enumerate() {
        let x = i % width;
        let y = i / width;
        *pixel = Rgb8Pixel::new(
            if x >= width / 2 { 240 } else { 20 },
            if y >= height / 2 { 240 } else { 20 },
            40,
        );
    }
    let original = image.clone();
    ui.set_frame(slint::Image::from_rgb8(image));
    ui.show().unwrap();
    for scale_factor in [2.0, 1.5, 1.0] {
        ui.window()
            .dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor });
        surface.set_size(PhysicalSize::new(width as _, height as _));
        let mut out = vec![Rgb8Pixel::default(); width * height];
        ui.window().request_redraw();
        assert!(surface.draw_if_needed(|renderer| {
            renderer.render(&mut out, width);
        }));
        for y in [height / 4, height * 3 / 4] {
            for x in [width / 4, width * 3 / 4] {
                let p = out[y * width + x];
                assert_eq!(
                    (p.r > 80, p.g > 80),
                    (x >= width / 2, y >= height / 2),
                    "scale={scale_factor} at {x},{y}, pixel={p:?}"
                );
            }
        }
        // Non-centred, edge-aligned, full-screen and empty selections.
        for (left, top, w, h) in [
            (3, 3, 7, 8),
            (0, 0, 9, 10),
            (8, 6, 8, 10),
            (0, 0, 16, 16),
            (0, 0, 0, 0),
        ] {
            ui.set_l(left as f32 / 16.);
            ui.set_t(top as f32 / 16.);
            ui.set_w(w as f32 / 16.);
            ui.set_h(h as f32 / 16.);
            ui.window().request_redraw();
            assert!(surface.draw_if_needed(|renderer| {
                renderer.render(&mut out, width);
            }));
            // Skip top HUD and sample away from borders. Blue is uniform
            // across the entire test frame, so double shading is detectable.
            for row in 2..16 {
                for col in 0..16 {
                    let x = (2 * col + 1) * width / 32;
                    let y = (2 * row + 1) * height / 32;
                    let inside = (left..left + w).contains(&col) && (top..top + h).contains(&row);
                    let pixel = out[y * width + x];
                    if inside {
                        assert_eq!(
                            pixel,
                            original.as_slice()[y * width + x],
                            "selection darkened at {x},{y}"
                        );
                    } else {
                        assert!(
                            (19..=23).contains(&pixel.b),
                            "expected one shade at {x},{y} scale={scale_factor}, got {pixel:?}"
                        );
                    }
                }
            }
        }
    }
    ui.hide().unwrap();
}
