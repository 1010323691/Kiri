use kiri_desktop as _;
#[cfg(target_os = "macos")]
#[path = "../../platform/macos/mod.rs"]
mod macos;
slint::include_modules!();
mod appearance;
mod commands;
mod feedback;
mod library;
mod locale;
mod movie;
mod photo;
mod pin;
mod recognition;
#[path = "../../render/mod.rs"]
mod render;
mod save_as;
mod session;
mod settings;
#[cfg(windows)]
#[path = "../../platform/windows/tray.rs"]
mod tray;
#[cfg(target_os = "linux")]
#[path = "../../platform/linux/tray.rs"]
mod tray;
mod work;
use global_hotkey::{GlobalHotKeyEvent, GlobalHotKeyManager, HotKeyState};
use kiri_core::{
    geom::PxRect,
    selection::{Button, Input, Outcome, Phase, SelectionMachine},
    session::{Motion, Sessions, Ticket},
};
use render::Mark;
use slint::{ComponentHandle, wgpu_30::wgpu, winit_030::WinitWindowAccessor};
use std::{
    cell::RefCell,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
};
use work::{Frozen, Job, Output, Reply};

struct Active {
    ticket: Ticket,
    scan: Option<Arc<AtomicBool>>,
    frame: Frozen,
    pixels: Option<Arc<image::RgbaImage>>,
    bounds: (i32, i32),
    windows: Vec<PxRect>,
    selection: SelectionMachine,
    motion: Motion,
    marks: Vec<Mark>,
    revision: u64,
    baking: bool,
    textbox: Option<PxRect>,
    redo: Vec<Mark>,
    ink: Vec<(i32, i32)>,
    anchor: Option<(i32, i32)>,
    color: String,
    deferred: Option<(String, (i32, i32))>,
    #[cfg(target_os = "macos")]
    read: Option<Ticket>,
    #[cfg(target_os = "macos")]
    revealed: bool,
}
struct Desktop {
    sessions: Sessions,
    active: Option<Active>,
    jobs: work::Workers,
    loading: bool,
}
thread_local! {static DESKTOP:RefCell<Option<Desktop>>=const{RefCell::new(None)};}
fn desktop<R>(f: impl FnOnce(&mut Desktop) -> R) -> R {
    DESKTOP.with_borrow_mut(|slot| f(slot.as_mut().unwrap()))
}

fn receive(ui: &Overlay, reply: Reply) {
    match reply {
        Reply::Text(id, result) => {
            let ready = desktop(|d| {
                if !d.sessions.accepts(id) {
                    return None;
                }
                d.active.as_mut()?.scan = None;
                match result {
                    Ok(r) if !r.qr || !r.empty() => return Some(r),
                    Ok(_) => ui.set_status("未识别到内容".into()),
                    Err(_) => ui.set_status("本地识别失败，请检查模型或选区".into()),
                }
                None
            });
            if let Some(report) = ready {
                close(ui);
                if let Err(e) = recognition::show(report, Some(ui.as_weak())) {
                    library::error(e.to_string());
                }
            }
        }
        Reply::Frame(id, result) => {
            if !desktop(|d| d.sessions.accepts(id)) {
                return;
            }
            desktop(|d| d.loading = false);
            let frame = match result {
                Ok(frame) => frame,
                Err(e) => {
                    eprintln!("Capture failed: {e:#}");
                    close(ui);
                    return;
                }
            };
            #[cfg(target_os = "macos")]
            if macos::target() == 0 {
                close(ui);
                return;
            }
            let image = frame.view();
            let size = image.size();
            let bounds = (size.width as i32, size.height as i32);
            let (pixels, _read): (_, Option<Ticket>) = match &frame {
                #[cfg(not(target_os = "macos"))]
                Frozen::Display(p, screen) => {
                    if let Some(id) = &screen.display_identity {
                        ui.window().set_position(slint::PhysicalPosition::new(
                            id.physical_x,
                            id.physical_y,
                        ));
                    }
                    (Some(p.clone()), None)
                }
                #[cfg(target_os = "macos")]
                Frozen::Cpu(p) => (Some(p.clone()), None),
                #[cfg(target_os = "macos")]
                Frozen::Metal(_) => (None, Some(id)),
            };
            desktop(|d| {
                d.active = Some(Active {
                    ticket: id,
                    scan: None,
                    frame,
                    pixels,
                    bounds,
                    windows: vec![],
                    selection: SelectionMachine::new(vec![bounds], vec![12]),
                    motion: Motion::default(),
                    marks: vec![],
                    revision: 0,
                    baking: false,
                    textbox: None,
                    redo: vec![],
                    ink: vec![],
                    anchor: None,
                    color: String::new(),
                    deferred: None,
                    #[cfg(target_os = "macos")]
                    read: _read,
                    #[cfg(target_os = "macos")]
                    revealed: false,
                })
            });
            #[cfg(target_os = "macos")]
            {
                let screen = macos::target();
                let weak = ui.as_weak();
                std::thread::spawn(move || {
                    let windows = macos::window_bounds(screen, bounds);
                    let _ = weak.upgrade_in_event_loop(move |ui| {
                        desktop(|d| {
                            if !d.sessions.accepts(id) {
                                return;
                            }
                            if let Some(a) = d.active.as_mut() {
                                a.windows = windows;
                                if a.selection.phase() == Phase::Idle
                                    && (ui.get_px() != 0 || ui.get_py() != 0)
                                {
                                    paint(&ui, a);
                                }
                            }
                        })
                    });
                });
            }
            ui.set_mode(commands::mode());
            ui.set_magnify(true);
            ui.set_frame(image);
            ui.set_tool("move".into());
            ui.set_status(locale::translate(
                "拖动框选   ·   Esc 取消",
                "Drag to select · Esc to cancel",
            ));
            ui.window()
                .set_size(slint::PhysicalSize::new(size.width, size.height));
            #[cfg(target_os = "macos")]
            ui.window().with_winit_window(macos::setup_overlay);
            if let Err(err) = ui.show() {
                eprintln!("{err}");
                close(ui);
                return;
            }
            ui.window().with_winit_window(|w| {
                #[cfg(target_os = "macos")]
                {
                    macos::setup_overlay(w);
                }
                #[cfg(not(target_os = "macos"))]
                w.set_fullscreen(Some(
                    slint::winit_030::winit::window::Fullscreen::Borderless(w.current_monitor()),
                ));
                #[cfg(target_os = "macos")]
                macos::focus_capture(w);
                #[cfg(not(target_os = "macos"))]
                w.focus_window();
                w.request_redraw();
            });
            // The first drawable can be discarded while AppKit unveils the layer.
            // Request a fresh native drawable after visibility has settled, even
            // for a stationary pointer. Never revive a cancelled generation.
            #[cfg(target_os = "macos")]
            for ms in [12, 48] {
                let weak = ui.as_weak();
                slint::Timer::single_shot(std::time::Duration::from_millis(ms), move || {
                    if desktop(|d| d.sessions.accepts(id))
                        && let Some(ui) = weak.upgrade()
                    {
                        ui.window().with_winit_window(|w| w.request_redraw());
                    }
                });
            }
            ui.window().request_redraw();
        }
        #[cfg(target_os = "macos")]
        Reply::Pixels(id, data) => {
            let pending = desktop(|d| {
                if !d.sessions.accepts(id) {
                    return None;
                }
                let a = d.active.as_mut()?;
                a.pixels = Some(data);
                if !a.marks.is_empty() {
                    refresh_marks(ui, a);
                }
                a.deferred.take()
            });
            if let Some((key, pixel)) = pending {
                action_at(ui, &key, pixel);
            }
        }
    }
}

pub fn close(ui: &Overlay) {
    dismiss_overlay(ui, true);
}

fn dismiss_overlay(ui: &Overlay, _restore: bool) {
    #[cfg(target_os = "macos")]
    {
        settings::unbind_escape();
        if _restore {
            macos::restore_origin();
        }
    }
    ui.window().with_winit_window(|w| {
        w.set_visible(false);
    });
    let _ = ui.hide();
    commands::clear();
    desktop(|d| {
        d.sessions.cancel();
        d.loading = false;
        if let Some(a) = d.active.take() {
            if let Some(cancel) = a.scan {
                cancel.store(true, Ordering::Release);
            }
            let _ = d.jobs.capture.try_send(Job::Retire(a.frame));
        }
    });
    ui.set_frame(slint::Image::from_rgba8(slint::SharedPixelBuffer::new(
        1, 1,
    )));
    ui.set_marks(Default::default());
    ui.set_baked(Default::default());
    ui.set_dimensions(false);
    ui.set_typing(false);
    ui.set_content(Default::default());
    ui.set_can_undo(false);
    ui.set_can_redo(false);
    ui.set_selected(false);
    ui.set_drawing(false);
    ui.set_magnify(false);
    ui.set_l(0.);
    ui.set_t(0.);
    ui.set_w(0.);
    ui.set_h(0.);
    ui.set_at_origin(false);
    ui.set_px(0);
    ui.set_py(0);
}

fn paint(ui: &Overlay, a: &Active) {
    let r = a
        .selection
        .rect()
        .or_else(|| {
            a.windows
                .iter()
                .copied()
                .find(|r| r.contains(ui.get_px(), ui.get_py()))
        })
        .unwrap_or_default();
    let (w, h) = a.bounds;
    ui.set_l(r.x as f32 / w as f32);
    ui.set_t(r.y as f32 / h as f32);
    ui.set_w(r.w as f32 / w as f32);
    ui.set_h(r.h as f32 / h as f32);
    ui.set_selected(a.selection.phase() == Phase::Selected && a.anchor.is_none());
    ui.set_magnify(a.selection.phase() == Phase::Idle);
    ui.set_status(format!("{} × {}    {}", r.w, r.h, a.color).into());
}
fn refresh_marks(ui: &Overlay, a: &mut Active) {
    ui.set_can_undo(!a.marks.is_empty());
    ui.set_can_redo(!a.redo.is_empty());
    a.revision = a.revision.wrapping_add(1);
    if let Some(rect) = a.selection.rect() {
        // Rasterize only committed edits. Keep at most one in-flight job per
        // session and coalesce intermediate revisions while it runs.
        if a.marks.iter().any(|m| {
            matches!(
                m,
                Mark::Mask(..)
                    | Mark::Bubble(..)
                    | Mark::Text(..)
                    | Mark::Label(..)
                    | Mark::Styled(..)
            )
        }) {
            let Some(frame) = a.pixels.clone() else {
                return;
            };
            if a.baking {
                return;
            }
            a.baking = true;
            let (ticket, rev, marks) = (a.ticket, a.revision, a.marks.clone());
            let scale = ui.window().scale_factor();
            let weak = ui.as_weak();
            std::thread::spawn(move || {
                let result = render::Export::crop(&frame, rect, &marks, scale).map(|out| {
                    let data = out.rendered;
                    slint::SharedPixelBuffer::<slint::Rgba8Pixel>::clone_from_slice(
                        data.as_raw(),
                        data.width(),
                        data.height(),
                    )
                });
                let _ = weak.upgrade_in_event_loop(move |u| {
                    desktop(|d| {
                        if !d.sessions.accepts(ticket) {
                            return;
                        }
                        let Some(active) = d.active.as_mut() else {
                            return;
                        };
                        active.baking = false;
                        if active.revision != rev {
                            refresh_marks(&u, active);
                            return;
                        }
                        match result {
                            Ok(buffer) => {
                                u.set_baked(slint::Image::from_rgba8(buffer));
                                u.set_marks(Default::default());
                            }
                            Err(_) => u.set_status("预览失败，请撤销后重试".into()),
                        }
                    })
                });
            });
            return;
        }
        ui.set_baked(Default::default());
        ui.set_marks(
            a.marks
                .iter()
                .map(|r| r.preview(rect, ui.window().scale_factor()))
                .collect::<Vec<_>>()
                .as_slice()
                .into(),
        );
    }
}
fn pointer(ui: &Overlay, kind: i32, x: i32, y: i32) {
    let cancel = desktop(|d| {
        let Some(a) = d.active.as_mut() else {
            return false;
        };
        if a.textbox.is_some() {
            return false;
        }
        if a.scan.is_some() {
            return kind == 3;
        }
        ui.set_px(x);
        ui.set_py(y);
        if let Some(p) = &a.pixels {
            let [r, g, b, _] = p.get_pixel(x as _, y as _).0;
            a.color = format!("#{r:02X}{g:02X}{b:02X}");
        }
        let tool = ui.get_tool();
        if tool != "move"
            && let Some(rect) = a.selection.rect()
        {
            match kind {
                1 if rect.contains(x, y) => {
                    a.anchor = Some((x, y));
                    a.ink.clear();
                    ui.set_draft(Default::default());
                    if tool == "ink"
                        || matches!(tool.as_str(), "mosaic" | "blur")
                            && ui.global::<Brush>().get_mask() == 2
                    {
                        a.ink.push((x, y));
                    }
                }
                0 | 2 if a.anchor.is_some() => {
                    let start = a.anchor.unwrap();
                    let end = (
                        x.clamp(rect.x, rect.right()),
                        y.clamp(rect.y, rect.bottom()),
                    );
                    let mark = match tool.as_str() {
                        "mosaic" | "blur" if ui.global::<Brush>().get_mask() == 2 => {
                            if a.ink.last() != Some(&end) && a.ink.len() < 100000 {
                                a.ink.push(end);
                            }
                            Mark::BrushMask(std::mem::take(&mut a.ink), tool == "blur")
                        }
                        "mosaic" | "blur" => {
                            Mark::Mask(PxRect::from_corners(start, end), tool == "blur")
                        }
                        "line" => Mark::Line(start, end),
                        "arrow" => Mark::Arrow(start, end),
                        "ink" => {
                            if a.ink.last() != Some(&end) && a.ink.len() < 100000 {
                                a.ink.push(end);
                            }
                            Mark::Ink(std::mem::take(&mut a.ink))
                        }
                        _ => Mark::Box(PxRect::from_corners(start, end)),
                    };
                    if kind == 2 {
                        if matches!(tool.as_str(), "text" | "bubble" | "watermark" | "callout") {
                            let scale = ui.window().scale_factor();
                            let mut r = PxRect::from_corners(start, end);
                            if r.w < (30. * scale) as i32 || r.h < (24. * scale) as i32 {
                                r.w = rect.w.min((280. * scale) as i32);
                                r.h = rect.h.min((88. * scale) as i32);
                                r.x = start.0.min(rect.right() - r.w);
                                r.y = start.1.min(rect.bottom() - r.h);
                            }
                            a.textbox = Some(r);
                            ui.set_tx(r.x as f32 / scale);
                            ui.set_ty(r.y as f32 / scale);
                            ui.set_tw(r.w as f32 / scale);
                            ui.set_th(r.h as f32 / scale);
                            ui.set_content(Default::default());
                            ui.set_typing(true);
                        } else if mark.valid()
                            && a.marks.len() < 2048
                            && mark.samples() + a.marks.iter().map(Mark::samples).sum::<usize>()
                                <= 100000
                        {
                            a.marks.push(appearance::styled(mark));
                            a.redo.clear();
                            refresh_marks(ui, a);
                        }
                        a.anchor = None;
                        ui.set_draft(Default::default());
                    } else {
                        ui.set_draft(mark.preview(rect, ui.window().scale_factor()));
                        if let Mark::Ink(ink) | Mark::BrushMask(ink, _) = mark {
                            a.ink = ink;
                        }
                    }
                }
                3 => return true,
                _ => {}
            }
            ui.set_drawing(a.anchor.is_some());
        } else {
            let event = match kind {
                1 | 3 => Input::Press {
                    monitor: 0,
                    x,
                    y,
                    button: if kind == 1 {
                        Button::Left
                    } else {
                        Button::Right
                    },
                },
                2 => Input::Release {
                    monitor: 0,
                    x,
                    y,
                    button: Button::Left,
                },
                _ => Input::Move { monitor: 0, x, y },
            };
            let click = kind == 2
                && matches!(a.selection.phase(),Phase::Creating{anchor} if (anchor.0-x).abs()<3 && (anchor.1-y).abs()<3);
            if a.selection.handle(event) == Outcome::Cancelled {
                return true;
            }
            if click && let Some(hit) = a.windows.iter().find(|r| r.contains(x, y)) {
                a.selection.set_selection(0, *hit);
            }
        }
        paint(ui, a);
        false
    });
    if cancel {
        close(ui);
    }
}
#[cfg(target_os = "macos")]
fn begin_read(ui: &Overlay) {
    desktop(|d| {
        let Some(a) = d.active.as_mut() else {
            return;
        };
        #[cfg(target_os = "macos")]
        if let Some(id) = a.read.take()
            && let Frozen::Metal(t) = &a.frame
            && d.jobs.capture.try_send(Job::Read(id, t.clone())).is_err()
        {
            a.read = Some(id);
            let weak = ui.as_weak();
            slint::Timer::single_shot(std::time::Duration::from_millis(8), move || {
                if desktop(|d| d.sessions.accepts(id))
                    && let Some(ui) = weak.upgrade()
                {
                    begin_read(&ui);
                }
            });
        }
    });
}
fn flush(ui: &Overlay) {
    let latest = desktop(|d| d.active.as_mut()?.motion.take());
    if let Some(((x, y), stroke)) = latest {
        if !stroke.is_empty() {
            desktop(|d| {
                if let Some(a) = d.active.as_mut()
                    && let Some(r) = a.selection.rect()
                {
                    for (x, y) in stroke {
                        let p = (x.clamp(r.x, r.right()), y.clamp(r.y, r.bottom()));
                        if a.ink.len() < 100000 && a.ink.last() != Some(&p) {
                            a.ink.push(p);
                        }
                    }
                }
            });
        }
        pointer(ui, 0, x, y);
    }
}
fn action(ui: &Overlay, key: &str) {
    let pixel = if key == "color" {
        (ui.get_sample_x(), ui.get_sample_y())
    } else {
        (0, 0)
    };
    action_at(ui, key, pixel);
}

fn action_at(ui: &Overlay, key: &str, pixel: (i32, i32)) {
    if key == "choose-mode" {
        commands::choose(ui.get_mode());
        return;
    }
    if matches!(key, "size" | "resize" | "dismiss-size" | "full-screen") {
        desktop(|d| {
            let Some(a) = d.active.as_mut() else { return };
            if key == "dismiss-size" {
                ui.set_dimensions(false);
                return;
            }
            if !a.marks.is_empty() || a.scan.is_some() {
                ui.set_status("请先撤销标注".into());
                return;
            }
            let r = a.selection.rect().unwrap_or_default();
            let (bw, bh) = a.bounds;
            if key == "size" {
                ui.set_width_text(r.w.to_string().into());
                ui.set_height_text(r.h.to_string().into());
                ui.set_dimensions(true);
                return;
            }
            let rect = if key == "full-screen" {
                PxRect::new(0, 0, bw, bh)
            } else {
                let w = ui.get_width_text().parse::<i32>().unwrap_or(0);
                let h = ui.get_height_text().parse::<i32>().unwrap_or(0);
                if !(2..=bw).contains(&w) || !(2..=bh).contains(&h) {
                    ui.set_status(format!("尺寸范围 2 × 2 至 {bw} × {bh}").into());
                    return;
                }
                PxRect::new(r.x.min(bw - w), r.y.min(bh - h), w, h)
            };
            a.selection.set_selection(0, rect);
            a.redo.clear();
            ui.set_dimensions(false);
            paint(ui, a);
        });
        if key == "full-screen" && ui.get_selected() {
            commands::selected(ui)
        }
        return;
    }
    if ui.get_typing() {
        desktop(|d| {
            let Some(a) = d.active.as_mut() else {
                return;
            };
            let Some(r) = a.textbox else {
                return;
            };
            if key == "apply-text" && !ui.get_content().trim().is_empty() {
                let s = ui.get_content().to_string();
                let units: usize = a
                    .marks
                    .iter()
                    .filter_map(|m| {
                        if let Mark::Text(_, s, _) | Mark::Bubble(_, s, _) | Mark::Label(_, s, ..) =
                            m.base()
                        {
                            Some(s.encode_utf16().count())
                        } else {
                            None
                        }
                    })
                    .sum();
                if s.encode_utf16().count() + units > 65536 || a.marks.len() >= 2048 {
                    ui.set_status("标注内容超过上限".into());
                    return;
                }
                let size = 18. * ui.window().scale_factor();
                let mark = match ui.get_tool().as_str() {
                    "bubble" => Mark::Bubble(r, s, size),
                    "watermark" => Mark::Label(r, s, size, None),
                    "callout" => Mark::Label(
                        r,
                        s,
                        size,
                        Some(
                            (1 + a
                                .marks
                                .iter()
                                .filter(|m| matches!(m.base(), Mark::Label(_, _, _, Some(_))))
                                .count())
                            .min(999) as u16,
                        ),
                    ),
                    _ => Mark::Text(r, s, size),
                };
                if !mark.valid() {
                    ui.set_status("请检查标注范围，水印最多 512 个字符".into());
                    return;
                }
                a.marks.push(appearance::styled(mark));
                a.redo.clear();
                refresh_marks(ui, a);
            }
            a.textbox = None;
            ui.set_typing(false);
            ui.set_content(Default::default());
        });
        return;
    }
    if key == "cancel" {
        close(ui);
        return;
    }
    if matches!(key, "record" | "scroll") {
        let Some((rect, bounds)) = desktop(|d| {
            let a = d.active.as_ref()?;
            if a.scan.is_some() || !a.marks.is_empty() {
                return None;
            }
            #[cfg(target_os = "macos")]
            let target = (a.bounds.0, a.bounds.1, macos::target());
            #[cfg(not(target_os = "macos"))]
            let target = match &a.frame {
                Frozen::Display(_, s) => s.clone(),
            };
            Some((a.selection.rect()?, target))
        }) else {
            ui.set_status("请先撤销标注再开始".into());
            return;
        };
        if rect.w < 32 || rect.h < 32 {
            ui.set_status("请扩大选区至至少 32 × 32".into());
            return;
        }
        close(ui);
        if let Err(e) = session::open(rect, bounds, key == "scroll") {
            library::error(e.to_string());
        }
        return;
    }
    if matches!(key, "blur" | "mosaic") {
        ui.global::<Brush>()
            .invoke_adjust("blur".into(), (key == "blur") as i32);
    }
    if key == "ocr" {
        let input = desktop(|d| {
            let a = d.active.as_mut()?;
            if a.scan.is_some() {
                return None;
            }
            let rect = a.selection.rect().filter(|r| !r.is_empty())?;
            let Some(data) = &a.pixels else {
                a.deferred = Some((key.to_owned(), pixel));
                ui.set_status("正在读取选区…".into());
                return None;
            };
            Some((data.clone(), rect, a.marks.clone()))
        });
        if let Some((frame, rect, marks)) = input {
            let scale = ui.window().scale_factor();
            if let Err(e) = recognition::start(Some(ui.as_weak()), move || {
                Ok(render::Export::crop(&frame, rect, &marks, scale)?.rendered)
            }) {
                ui.set_status(format!("无法打开识别窗口：{e}").into());
            }
        }
        return;
    }
    let done = desktop(|d| {
        let Some(a) = d.active.as_mut() else {
            return false;
        };
        if a.scan.is_some() {
            return false;
        }
        match key {
            "rect" | "line" | "arrow" | "ink" | "text" | "bubble" | "callout" | "watermark"
            | "mosaic" | "blur" => {
                ui.set_tool(key.into());
            }
            "move" if a.marks.is_empty() => {
                a.redo.clear();
                ui.set_tool(key.into());
            }
            "undo" => {
                if let Some(mark) = a.marks.pop() {
                    a.redo.push(mark);
                }
                refresh_marks(ui, a);
            }
            "redo" if ui.get_tool() != "move" => {
                if let Some(mark) = a.redo.pop() {
                    a.marks.push(mark);
                }
                refresh_marks(ui, a);
            }
            "done" | "color" | "qr" | "pin" => {
                let Some(data) = &a.pixels else {
                    a.deferred = Some((key.to_owned(), pixel));
                    return false;
                };
                let job = if key == "color" {
                    let [r, g, b, _] = data.get_pixel(pixel.0 as _, pixel.1 as _).0;
                    Output::Text(format!("#{r:02X}{g:02X}{b:02X}"))
                } else {
                    let Some(rect) = a.selection.rect().filter(|r| !r.is_empty()) else {
                        return false;
                    };
                    if key == "qr" {
                        let cancelled = Arc::new(AtomicBool::new(false));
                        let request = work::Scan {
                            ticket: a.ticket,
                            cancelled: cancelled.clone(),
                            rect,
                            frame: data.clone(),
                            marks: a.marks.clone(),
                            scale: ui.window().scale_factor(),
                        };
                        if d.jobs.scan.try_send(request).is_ok() {
                            a.scan = Some(cancelled);
                            ui.set_status("本地识别中  ·  Esc 取消".into());
                        } else {
                            ui.set_status("识别忙，请重试".into());
                        }
                        return false;
                    }
                    Output::Copy(
                        key == "pin",
                        data.clone(),
                        rect,
                        a.marks.clone(),
                        ui.window().scale_factor(),
                    )
                };
                if d.jobs.output.try_send(job).is_ok() {
                    return true;
                }
                ui.set_status("正在保存上一张，请重试".into());
            }
            _ => {}
        }
        false
    });
    if done {
        close(ui);
    }
}
fn bind(ui: &Overlay) {
    locale::init(ui.global::<Locale>());
    let weak = ui.as_weak();
    ui.window().on_close_requested(move || {
        if let Some(ui) = weak.upgrade() {
            close(&ui);
        }
        slint::CloseRequestResponse::KeepWindowShown
    });
    #[cfg(target_os = "macos")]
    let weak = ui.as_weak();
    ui.on_start(move || {
        feedback::dismiss();
        if session::active() {
            return;
        }
        desktop(|d| {
            if d.active.is_none() && !d.loading {
                #[cfg(target_os = "macos")]
                macos::remember_origin();
                let id = d.sessions.start();
                #[cfg(target_os = "macos")]
                let display = macos::target();
                #[cfg(not(target_os = "macos"))]
                let display = 0;
                d.loading = d.jobs.capture.try_send(Job::Grab(id, display)).is_ok();
                #[cfg(target_os = "macos")]
                if d.loading {
                    settings::bind_escape(id);
                    weak.unwrap()
                        .window()
                        .with_winit_window(|w| macos::stage(w, false));
                }
            }
        })
    });
    let weak = ui.as_weak();
    ui.on_action(move |key| action(&weak.unwrap(), &key));
    let weak = ui.as_weak();
    ui.on_nudge(move |dx, dy| {
        desktop(|d| {
            if let Some(a) = d.active.as_mut()
                && a.marks.is_empty()
                && a.scan.is_none()
                && a.selection.nudge(dx, dy)
            {
                paint(&weak.unwrap(), a);
            }
        })
    });
    let weak = ui.as_weak();
    ui.on_input(move |kind, u, v| {
        let ui = weak.unwrap();
        let Some((x, y)) = desktop(|d| {
            let a = d.active.as_mut()?;
            let (w, h) = a.bounds;
            let p = (
                ((u * w as f32) as i32).clamp(0, w - 1),
                ((v * h as f32) as i32).clamp(0, h - 1),
            );
            if kind == 0 {
                if a.motion
                    .push(p, a.anchor.is_some() && ui.get_tool() == "ink")
                {
                    ui.window().with_winit_window(|w| w.request_redraw());
                }
                None
            } else {
                Some(p)
            }
        }) else {
            return;
        };
        flush(&ui);
        pointer(&ui, kind, x, y);
        if kind == 2 {
            if ui.get_selected() {
                commands::selected(&ui);
            }
            ui.window().with_winit_window(|w| w.request_redraw());
        }
    });
    let weak = ui.as_weak();
    ui.window().on_winit_window_event(move |_, event| {
        use slint::winit_030::{EventResult, winit::event::WindowEvent};
        match event {
            WindowEvent::KeyboardInput { event, .. }
                if matches!(
                    event.physical_key,
                    slint::winit_030::winit::keyboard::PhysicalKey::Code(
                        slint::winit_030::winit::keyboard::KeyCode::Escape
                    )
                ) || matches!(
                    event.logical_key,
                    slint::winit_030::winit::keyboard::Key::Named(
                        slint::winit_030::winit::keyboard::NamedKey::Escape
                    )
                ) =>
            {
                if event.state.is_pressed()
                    && !event.repeat
                    && desktop(|d| d.loading || d.active.is_some())
                {
                    close(&weak.unwrap());
                }
                return EventResult::PreventDefault;
            }
            WindowEvent::CursorMoved { position, .. } => {
                let origin = position.x == 0.0 && position.y == 0.0;
                let ui = weak.unwrap();
                if origin != ui.get_at_origin() {
                    ui.set_at_origin(origin);
                    if origin {
                        ui.invoke_input(0, 0.0, 0.0);
                    }
                }
            }
            WindowEvent::CursorLeft { .. } => weak.unwrap().set_at_origin(false),
            WindowEvent::RedrawRequested => flush(&weak.unwrap()),
            _ => {}
        }
        EventResult::Propagate
    });
    #[cfg(target_os = "macos")]
    {
        let weak = ui.as_weak();
        ui.window()
            .set_rendering_notifier(move |state, _| {
                if matches!(state, slint::RenderingState::BeforeRendering) {
                    flush(&weak.unwrap());
                }
                if matches!(state, slint::RenderingState::AfterRendering) {
                    #[cfg(feature = "probe")]
                    {
                        unsafe extern "C" {
                            fn probe_content(content: u64);
                        }
                        let ui = weak.unwrap();
                        let signature = (u64::from(ui.get_selected()) << 62)
                            | (u64::from(ui.get_w().to_bits()) << 31)
                            | u64::from(ui.get_h().to_bits());
                        unsafe {
                            probe_content(signature);
                        }
                    }
                    let ticket =
                        desktop(|d| d.active.as_ref().filter(|a| !a.revealed).map(|a| a.ticket));
                    if let Some(id) = ticket {
                        let _ = weak.upgrade_in_event_loop(move |ui| {
                            if !desktop(|d| d.sessions.accepts(id)) {
                                return;
                            }
                            // Several drawables can finish before the event loop drains.
                            // Submit layer visibility once per session, before any readback.
                            if desktop(|d| {
                                d.active
                                    .as_mut()
                                    .is_some_and(|a| !std::mem::replace(&mut a.revealed, true))
                            }) {
                                ui.window().with_winit_window(|w| macos::stage(w, true));
                                begin_read(&ui);
                            }
                        });
                    }
                }
            })
            .unwrap();
    }
}
fn main() -> anyhow::Result<()> {
    let root = match std::env::var_os("KIRI_DEV_LIBRARY") {
        Some(dir) => std::path::PathBuf::from(dir),
        None => kiri_core::core::library::AssetLibrary::default_root_url()
            .ok_or_else(|| anyhow::anyhow!("No application data directory"))?,
    };
    let dir = settings::config(&root);
    std::fs::create_dir_all(&dir)?;
    let cmd = commands::parse(std::env::args().skip(1))?;
    let Some((_owner, incoming)) = commands::claim(&dir, cmd)? else {
        return Ok(());
    };
    let ui = initialize(root.clone())?;
    let result = settings::install(&root, &ui);
    appearance::bind(ui.global::<Brush>());
    if let Err(e) = result {
        library::error(format!("{e:#}"));
    }
    #[cfg(target_os = "macos")]
    macos::tray(&ui);
    #[cfg(not(target_os = "macos"))]
    let _tray = tray::install(&ui).map_err(|e| {
        eprintln!("Tray unavailable: {e}");
        library::open(&ui);
    });
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        for command in cmd.into_iter().chain(incoming) {
            if weak
                .upgrade_in_event_loop(move |ui| commands::run(&ui, command))
                .is_err()
            {
                break;
            }
        }
    });
    let result = slint::run_event_loop_until_quit();
    close(&ui);
    if let Some(d) = DESKTOP.with_borrow_mut(Option::take) {
        d.jobs.shutdown();
    }
    result?;
    Ok(())
}

#[cfg(all(feature = "probe", target_os = "macos"))]
#[path = "../../tests/roundtrip.rs"]
mod probe;
#[cfg(all(feature = "probe", target_os = "macos"))]
#[allow(unused_imports)]
pub use probe::run_probe;

pub fn initialize(root: std::path::PathBuf) -> anyhow::Result<Overlay> {
    let instance = wgpu::Instance::default();
    let adapter = futures_lite::future::block_on(instance.request_adapter(&Default::default()))?;
    let (device, queue) =
        futures_lite::future::block_on(adapter.request_device(&Default::default()))?;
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
        .renderer_name("femtovg-wgpu".into())
        .require_wgpu_30(slint::wgpu_30::WGPUConfiguration::Manual {
            instance,
            adapter,
            device: device.clone(),
            queue,
        })
        .select()?;
    let ui = Overlay::new()?;
    ui.set_mac(cfg!(target_os = "macos"));
    {
        ui.set_sessions(true);
        session::configure(settings::config(&root));
    }
    let jobs = work::spawn(ui.as_weak(), device, root);
    DESKTOP.with_borrow_mut(|slot| {
        *slot = Some(Desktop {
            sessions: Sessions::default(),
            active: None,
            jobs,
            loading: false,
        })
    });
    bind(&ui);
    Ok(ui)
}

#[cfg(feature = "probe")]
pub fn check_library() -> anyhow::Result<()> {
    use slint::Model;
    use std::time::Duration;
    let temp = tempfile::tempdir()?;
    let root = temp.path().join("library");
    let mut lib = kiri_core::core::library::AssetLibrary::open(root.clone())?;
    for name in ["窗口截图", "截图示例", "裁剪测试"] {
        let file = temp.path().join(format!("{name}.png"));
        image::RgbaImage::from_fn(640, 360, |x, y| {
            image::Rgba([(x / 3) as u8, (y / 2) as u8, 145, 255])
        })
        .save(&file)?;
        library::import_one(&mut lib, &file)?;
    }
    if let Some(video) = std::env::args_os().nth(1) {
        library::import_one(&mut lib, std::path::Path::new(&video))?;
    }
    drop(lib);
    let root_ui = initialize(root)?;
    library::open(&root_ui);
    let lib = library::current().unwrap();
    locale::set(1);
    assert_eq!(lib.global::<Locale>().get_language(), 1);
    locale::set(8);
    assert_eq!(locale::translate("复制", "Copy").as_str(), "コピー");
    locale::set(0);
    let weak = lib.as_weak();
    let timer = slint::Timer::default();
    let mut step = 0;
    let mut waited = 0;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(250),
        move || {
            let grid = weak.unwrap();
            if matches!(step, 0 | 4 | 7 | 9)
                && grid.get_rows().row_count() > 0
                && (step != 4 || grid.get_rows().row_count() == 1)
                && library::viewer().is_none_or(|v| v.get_uid().is_empty())
            {
                grid.invoke_select_asset(grid.get_rows().row_data(0).unwrap().uid);
            }
            let Some(ui) = library::viewer() else {
                waited += 1;
                assert!(waited <= 120, "no viewer");
                return;
            };
            waited += 1;
            if waited > 120 {
                panic!("library timeout at {step}: {}", ui.get_info());
            }
            match step {
                0 if ui.get_movie() && ui.get_editing() => {
                    ui.invoke_action("watch".into());
                    assert_eq!(ui.get_watch(), 1.25);
                    ui.invoke_action("play".into());
                    step = 1;
                }
                0 if ui.get_picture().size().width > 0 => step = 3,
                1 if ui.get_position() > 0.05 => {
                    ui.invoke_action("play".into());
                    ui.invoke_seek(0.6, true);
                    ui.invoke_action("split".into());
                    assert_eq!(ui.get_clips().row_count(), 2);
                    ui.invoke_reorder(1, 0.);
                    ui.invoke_action("undo".into());
                    assert_eq!(ui.get_clips().row_count(), 2);
                    ui.set_fx_power(0.67);
                    if ui.get_native_effects() {
                        ui.set_fx_tool(0);
                        ui.invoke_action("apply-effect".into());
                        assert!(ui.get_info().contains("1 个效果"));
                        ui.set_fx_tool(8);
                        ui.invoke_action("apply-effect".into());
                        assert_eq!(ui.get_layer_names().row_count(), 2, "{}", ui.get_info());
                        ui.invoke_action("layer-up".into());
                        assert!(ui.get_layer_names().row_data(0).unwrap().contains("L2"));
                        ui.set_fx_tool(9);
                        ui.set_fx_text("Kiri 测试".into());
                        ui.invoke_action("apply-effect".into());
                        assert_eq!(ui.get_layer_names().row_count(), 3, "{}", ui.get_info());
                    }
                    ui.invoke_action("draft".into());
                    step = 2;
                }
                2 if ui.get_info().as_str() == "工程已保存" => {
                    assert!(ui.get_clip_info().contains("/2"));
                    ui.invoke_action("export".into());
                    assert!(ui.get_busy());
                    ui.invoke_action("gif".into());
                    ui.invoke_action("gif".into());
                    assert_eq!(ui.get_export_jobs().row_count(), 2);
                    ui.set_job_index(1);
                    ui.invoke_action("cancel-job".into());
                    assert_eq!(ui.get_export_jobs().row_count(), 1);
                    step = 14;
                }
                14 if !ui.get_busy() && grid.get_rows().row_count() == 5 => {
                    assert!(ui.get_movie());
                    step = 3;
                }
                3 => {
                    ui.invoke_action("close-view".into());
                    grid.set_query("示例".into());
                    grid.invoke_action("search".into());
                    step = 4;
                }
                4 if grid.get_rows().row_count() == 1 && ui.get_picture().size().width > 0 => {
                    assert!(ui.get_title_text().contains("示例"));
                    ui.invoke_action("photo".into());
                    step = 11;
                }
                11 if photo::ready().is_some() => {
                    let win = photo::ready().unwrap();
                    assert_eq!(win.get_picture().size().width, 640);
                    win.set_tool(7);
                    win.invoke_draw(1, 0.25, 0.25);
                    win.invoke_draw(2, 0.75, 0.75);
                    step = 12;
                }
                12 if photo::ready().is_some() => {
                    let win = photo::ready().unwrap();
                    assert_eq!(win.get_picture().size().width, 320);
                    win.invoke_action("save".into());
                    step = 13;
                }
                13 if ui.get_picture().size().width == 320 => {
                    ui.invoke_action("favorite".into());
                    step = 5;
                }
                5 if grid.get_rows().row_data(0).is_some_and(|a| a.favorite) => {
                    ui.invoke_action("trash".into());
                    step = 6;
                }
                6 if grid.get_rows().row_count() == 0 => {
                    grid.set_section(6);
                    grid.invoke_action("reload".into());
                    step = 7;
                }
                7 if grid.get_rows().row_count() == 1 => {
                    ui.invoke_action("trash".into());
                    step = 8;
                }
                8 if grid.get_rows().row_count() == 0 => {
                    grid.set_section(0);
                    grid.invoke_action("reload".into());
                    step = 9;
                }
                9 if ui.get_picture().size().width > 0 => {
                    grid.set_settings(true);
                    step = 10;
                }
                10 => {
                    grid.hide().unwrap();
                    ui.hide().unwrap();
                    slint::quit_event_loop().unwrap();
                }
                _ => {}
            }
        },
    );
    slint::run_event_loop_until_quit()?;
    if let Some(d) = DESKTOP.with_borrow_mut(Option::take) {
        d.jobs.shutdown();
    }
    Ok(())
}
#[cfg(all(feature = "probe", target_os = "macos"))]
pub fn check_region() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let _ui = initialize(temp.path().to_owned())?;
    if std::env::args().any(|a| a == "--scroll-check") {
        if std::env::var_os("KIRI_DEV_LIBRARY").is_some() {
            settings::install(temp.path(), &_ui)?;
        }
        let long = std::env::args().any(|a| a == "--long-card");
        let moving = std::env::args().any(|a| a == "--moving-card");
        macos::remember_origin();
        session::open(
            if moving {
                PxRect::new(720, 480, 2400, 1200)
            } else {
                PxRect::new(1793, 985, 255, 191)
            },
            (3840, 2160, macos::target()),
            true,
        )?;
        let ready = std::rc::Rc::new(std::cell::Cell::new(false));
        let flag = ready.clone();
        let overlay = _ui.as_weak();
        let start = std::time::Instant::now();
        let timer = slint::Timer::default();
        timer.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(50),
            move || {
                if !session::active() || start.elapsed().as_secs() > if long { 18 } else { 8 } {
                    let _ = slint::quit_event_loop();
                } else if (!moving || start.elapsed().as_secs() >= if long { 12 } else { 4 })
                    && session::scroll_ready()
                    && !flag.replace(true)
                {
                    if moving {
                        assert!(settings::dispatch_escape(&overlay));
                    } else {
                        session::control("cancel");
                    }
                }
            },
        );
        slint::run_event_loop_until_quit()?;
        anyhow::ensure!(ready.get() && !session::active(), "scroll panel failed");
        eprintln!("scroll panel ready and cancelled");
        if moving {
            return Ok(());
        }
        return std::thread::spawn(session::check_region).join().unwrap();
    }
    let control = SessionPanel::new()?;
    control.show()?;
    let t = std::thread::spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(450));
        let result = session::check_region();
        let _ = slint::invoke_from_event_loop(|| {
            let _ = slint::quit_event_loop();
        });
        result
    });
    slint::run_event_loop_until_quit()?;
    t.join().unwrap()
}

#[cfg(all(feature = "probe", target_os = "macos"))]
pub fn check_toast() -> anyhow::Result<()> {
    let temp = tempfile::tempdir()?;
    let _overlay = initialize(temp.path().join("library"))?;
    slint::Timer::single_shot(std::time::Duration::from_millis(50), || {
        macos::remember_origin();
        feedback::saved(
            uuid::Uuid::nil(),
            image::RgbaImage::new(160, 90),
            "160 × 90".into(),
        )
        .unwrap();
    });
    slint::Timer::single_shot(std::time::Duration::from_secs(3), || {
        feedback::dismiss();
        slint::quit_event_loop().unwrap();
    });
    slint::run_event_loop_until_quit()?;
    Ok(())
}

#[cfg(all(feature = "probe", target_os = "macos"))]
pub fn check_ocr() -> anyhow::Result<()> {
    use std::time::{Duration, Instant};
    let temp = tempfile::tempdir()?;
    let _overlay = initialize(temp.path().join("library"))?;
    let timer = slint::Timer::default();
    let done = std::rc::Rc::new(std::cell::Cell::new(false));
    let passed = done.clone();
    let mut active: Option<(slint::Weak<Recognition>, Instant)> = None;
    let mut round = 0;
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(15),
        move || {
            if let Some((window, start)) = &active {
                let Some(ui) = window.upgrade() else {
                    slint::quit_event_loop().unwrap();
                    return;
                };
                if start.elapsed() > Duration::from_secs(10) || !ui.window().is_visible() {
                    slint::quit_event_loop().unwrap();
                    return;
                }
                if ui.get_pending() {
                    return;
                }
                eprintln!(
                    "OCR {round} result_ms={} nonempty={}",
                    start.elapsed().as_millis(),
                    !ui.get_result().is_empty()
                );
                if ui.get_result().is_empty() {
                    slint::quit_event_loop().unwrap();
                    return;
                }
                ui.hide().unwrap();
                active = None;
                if round == 3 {
                    passed.set(true);
                    slint::quit_event_loop().unwrap();
                }
                return;
            }
            round += 1;
            let now = Instant::now();
            let slow = round == 1;
            let w = recognition::start(None, move || {
                if slow {
                    std::thread::sleep(Duration::from_millis(600));
                }
                Ok(image::load_from_memory(include_bytes!(
                    "../../src-tauri/tests/fixtures/linux-ocr.png"
                ))?
                .into_rgba8())
            })
            .unwrap();
            let ui = w.upgrade().unwrap();
            eprintln!(
                "OCR {round} show_ms={} pending={} visible={}",
                now.elapsed().as_millis(),
                ui.get_pending(),
                ui.window().is_visible()
            );
            assert!(ui.get_pending() && ui.window().is_visible());
            active = Some((w, now));
        },
    );
    slint::run_event_loop_until_quit()?;
    anyhow::ensure!(done.get(), "OCR window failed");
    Ok(())
}
