//! Standalone desktop integration test. No capture permissions or user data.
#[path = "../src/main.rs"]
#[allow(dead_code)]
mod overlay;
use slint::{
    ComponentHandle, LogicalPosition,
    platform::{Key, PointerEventButton, WindowEvent},
};
use std::{
    io::{BufRead, BufReader, Write},
    process::{Command, Stdio},
    time::{Duration, Instant},
};

fn gestures(ui: &overlay::Overlay, id: &str) {
    assert!(!ui.get_pending() && !ui.get_magnify());
    assert_eq!(
        (ui.get_l(), ui.get_t(), ui.get_w(), ui.get_h()),
        (0., 0., 0., 0.)
    );
    assert_eq!((ui.get_px(), ui.get_py()), (0, 0));
    let weak = ui.as_weak();
    let action = id.to_owned();
    let frames = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let trace = id == "done" && std::env::args().any(|a| a == "--drag");
    if trace {
        let times = frames.clone();
        ui.window()
            .set_rendering_notifier(move |phase, _| {
                if matches!(phase, slint::RenderingState::AfterRendering) {
                    times.borrow_mut().push(Instant::now());
                }
            })
            .expect("This backend does not report frame callbacks");
    }
    slint::Timer::single_shot(Duration::from_millis(150), move || {
        let ui = weak.upgrade().unwrap();
        let size = ui.window().size().to_logical(ui.window().scale_factor());
        // Check the real Winit layout: a headless surface can clip implicitly
        // sized images differently, masking a 2x zoom on Retina displays.
        assert!((ui.get_frame_w() - size.width).abs() < 0.01);
        assert!((ui.get_frame_h() - size.height).abs() < 0.01);
        eprintln!(
            "frame {}x{} logical, scale {}",
            ui.get_frame_w(),
            ui.get_frame_h(),
            ui.window().scale_factor()
        );
        let pt = |f| LogicalPosition::new(size.width * f, size.height * f);
        let send = |e| ui.window().dispatch_event(e);
        let button = PointerEventButton::Left;
        send(WindowEvent::PointerPressed {
            position: pt(0.25),
            button,
        });
        if action == "window" {
            send(WindowEvent::PointerReleased {
                position: pt(0.25),
                button,
            });
            assert!(ui.get_pending());
            assert!(ui.window().is_visible());
            return;
        }
        if trace {
            frames.borrow_mut().clear();
            let weak = ui.as_weak();
            let timer = std::rc::Rc::new(slint::Timer::default());
            let t = timer.clone();
            let start = Instant::now();
            timer.start(slint::TimerMode::Repeated,Duration::from_millis(3),move||{
                let ui=weak.upgrade().unwrap();
                let secs=start.elapsed().as_secs_f32();
                if secs < 8.0 {
                    let position = LogicalPosition::new(
                        size.width*(0.65+0.22*(secs*7.).sin()),
                        size.height*(0.68+0.21*(secs*5.).cos()),
                    );
                    ui.window().dispatch_event(WindowEvent::PointerMoved{position});
                    return;
                }
                t.stop();
                let times=frames.borrow();
                let mut ms=times.windows(2).map(|v|(v[1]-v[0]).as_secs_f64()*1000.).collect::<Vec<_>>();
                assert!(ms.len()>1);
                let fps=ms.len() as f64*1000./ms.iter().sum::<f64>();
                ms.sort_by(f64::total_cmp);
                let slow = ms.iter().filter(|&&v|v>33.0).count();
                eprintln!(
                    "4K source, surface {:?}, callbacks {:.1}/s, P95 {:.2} ms, P99 {:.2} ms, >33 ms {}/{}",
                    ui.window().size(),fps,ms[ms.len()*95/100],ms[ms.len()*99/100],slow,ms.len()
                );
                let end=LogicalPosition::new(size.width*0.75,size.height*0.75);
                ui.window().dispatch_event(WindowEvent::PointerReleased{position:end,button});
                ui.window().dispatch_event(WindowEvent::KeyPressed{text:Key::Return.into()});
            });
            return;
        }
        send(WindowEvent::PointerMoved { position: pt(0.60) });
        send(WindowEvent::PointerReleased {
            position: pt(0.75),
            button,
        });
        assert!(ui.get_pending());
        assert!(ui.window().is_visible());
        let text = match action.as_str() {
            "done" => Key::Return.into(),
            "edit" => return,
            _ => Key::Escape.into(),
        };
        send(WindowEvent::KeyPressed { text });
        if action == "cancel" {
            assert!(
                !ui.window().is_visible(),
                "Escape must hide without a paint acknowledgement"
            );
        }
    });
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    if std::env::args().any(|v| v == "--child") {
        return overlay::run(gestures);
    }
    let mut command = Command::new(std::env::current_exe()?);
    #[cfg(target_os = "macos")]
    command.env("SLINT_DESTROY_WINDOW_ON_HIDE", "1");
    let mut child = command
        .arg("--child")
        .args(std::env::args().skip(1))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()?;
    let mut input = child.stdin.take().unwrap();
    let stdout = child.stdout.take().unwrap();
    let (tx, rx) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        for line in BufReader::new(stdout).lines().map_while(Result::ok) {
            if tx.send(line).is_err() {
                break;
            }
        }
    });
    let next = || {
        rx.recv_timeout(Duration::from_secs(15))
            .expect("helper unresponsive")
    };
    assert_eq!(next(), "ready");
    let key = format!("{:024x}", std::process::id());
    let mut mapping = kiri_frame::Mapping::open(&key, true)?;
    writeln!(input, "{}", serde_json::json!({"map":key}))?;
    assert_eq!(next(), "mapped");
    mapping.seal();

    for action in ["done", "edit", "cancel", "window"] {
        // Distinct frames make a stale surface immediately visible on re-entry.
        let frame = match action {
            "done" | "cancel" => [25, 45, 78, 255],
            _ => [62, 101, 82, 255],
        }
        .repeat(3840 * 2160);
        let shared = action != "cancel";
        let windows = if action == "window" {
            vec![[400, 300, 1200, 800]]
        } else {
            vec![]
        };
        let start = Instant::now();
        if shared {
            mapping.write(&frame);
        }
        writeln!(
            input,
            "{}",
            serde_json::json!({"id":action,"shared":shared,"w":3840,"h":2160,"x":0,"y":0,"windows":windows})
        )?;
        if !shared {
            input.write_all(&frame)?;
        }
        assert_eq!(next(), format!("{action} shown"));
        println!("{action}: window requested in {:?}", start.elapsed());
        mapping.clear(frame.len());
        let reply = next();
        if action != "cancel" && reply.starts_with(&format!("{action} cancel ")) {
            drop(input);
            child.wait()?;
            return Err("desktop run cancelled before measurement completed".into());
        }
        let rect = if action == "window" {
            "400 300 1200 800"
        } else {
            "960 540 1920 1080"
        };
        assert_eq!(reply, format!("{action} edit {rect}"));
        if action == "cancel" {
            assert_eq!(next(), "cancel abort");
        }
        writeln!(input, "{}", serde_json::json!({"dismiss":"stale"}))?;
        writeln!(input, "{}", serde_json::json!({"dismiss":action}))?;
        let queued = if matches!(action, "edit" | "window") {
            "none"
        } else {
            action
        };
        assert_eq!(next(), format!("{action} hidden {queued}"));
    }
    drop(input);
    assert!(child.wait()?.success());
    Ok(())
}
