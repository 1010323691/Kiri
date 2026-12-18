//! Permission-sensitive local timing diagnostic, no image files or clipboard writes.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../src/main.rs"]
mod desktop;
#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("Metal test requires macOS")
}
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    use slint::ComponentHandle;
    use std::time::{Duration, Instant};
    unsafe extern "C" {
        fn install_probe();
        fn probe_system();
        fn probe_overloaded() -> bool;
        fn probe_rss() -> u64;
        fn probe_clock() -> f64;
        fn CGPreflightScreenCaptureAccess() -> bool;
    }
    anyhow::ensure!(
        std::env::args().any(|a| a == "--timings"),
        "explicit --timings required"
    );
    if std::env::args().any(|a| a == "--region-check") {
        return desktop::check_region();
    }
    let drag = std::env::args().any(|a| a == "--drag");
    let warm = std::env::args().any(|a| a == "--warm");
    let cycles = if warm { 101 } else { 3 };
    let start = Instant::now();
    anyhow::ensure!(
        unsafe { CGPreflightScreenCaptureAccess() },
        "missing screen recording access"
    );
    unsafe {
        install_probe();
        probe_system();
    }
    let temp = tempfile::tempdir()?;
    let ui = desktop::initialize(temp.path().to_owned())?;
    eprintln!("init_ms={:.3}", start.elapsed().as_secs_f64() * 1000.);
    ui.on_action(|key| {
        if key == "cancel" {
            let _ = slint::quit_event_loop();
        }
    });
    let weak = ui.as_weak();
    let timer = slint::Timer::default();
    let mut step = 0;
    let mut moving = None;
    let mut cycle = 0;
    let mut when = Instant::now();
    let clock = || unsafe { probe_clock() };
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(1),
        move || {
            if unsafe { probe_overloaded() } {
                eprintln!("aborted for system load");
                let _ = slint::quit_event_loop();
                return;
            }
            let ui = weak.unwrap();
            let elapsed = when.elapsed().as_secs_f32();
            match step {
                0 if elapsed >= (if cycle == 0 { 4.1 } else { 0.25 }) => {
                    eprintln!("idle,{cycle},{}", unsafe { probe_rss() });
                    eprintln!("start,{cycle},{:.9}", clock());
                    ui.invoke_start();
                    when = Instant::now();
                    step = 1;
                }
                1 if ui.window().is_visible() && ui.get_frame().size().width > 1 => {
                    eprintln!("shown,{cycle},{:.9},{:?}", clock(), ui.window().size());
                    when = Instant::now();
                    step = 2;
                }
                1 if elapsed > 3. => {
                    eprintln!("timeout");
                    slint::quit_event_loop().unwrap();
                }
                2 if elapsed > 0.15 => {
                    ui.invoke_input(1, 0.1, 0.2);
                    eprintln!("drag,{cycle},{:.9}", clock());
                    when = Instant::now();
                    step = 3;
                    let flag = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
                    moving = Some(flag.clone());
                    let target = ui.as_weak();
                    let origin = when;
                    std::thread::spawn(move || {
                        use std::sync::atomic::{AtomicBool, Ordering::*};
                        let pending = std::sync::Arc::new(AtomicBool::new(false));
                        while flag.load(Acquire) {
                            if !pending.swap(true, AcqRel) {
                                let pending = pending.clone();
                                let flag = flag.clone();
                                if target
                                    .upgrade_in_event_loop(move |ui| {
                                        pending.store(false, Release);
                                        if flag.load(Acquire) {
                                            let t = origin.elapsed().as_secs_f32();
                                            ui.invoke_input(
                                                0,
                                                0.65 + 0.22 * (t * 4.).sin(),
                                                0.65 + 0.20 * (t * 3.).cos(),
                                            );
                                        }
                                    })
                                    .is_err()
                                {
                                    break;
                                }
                            }
                            std::thread::sleep(Duration::from_millis(1));
                        }
                    });
                }
                3 if elapsed
                    < (if drag {
                        30.25
                    } else if !warm && cycle == 2 {
                        5.
                    } else {
                        0.2
                    }) => {}
                3 => {
                    moving
                        .take()
                        .unwrap()
                        .store(false, std::sync::atomic::Ordering::Release);
                    eprintln!("release,{cycle},{:.9}", clock());
                    ui.invoke_input(2, 0.7, 0.7);
                    assert!(ui.get_selected());
                    when = Instant::now();
                    step = 4;
                }
                4 if elapsed > 0.15 => {
                    eprintln!("hide,{cycle},{:.9}", clock());
                    desktop::close(&ui);
                    when = Instant::now();
                    cycle += 1;
                    step = if cycle == cycles { 5 } else { 0 };
                }
                5 if elapsed > 2.2 => {
                    slint::quit_event_loop().unwrap();
                }
                _ => {}
            }
        },
    );
    slint::run_event_loop_until_quit()?;
    Ok(())
}
