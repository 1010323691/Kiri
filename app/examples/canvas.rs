//! Run in isolation. A drawable callback measures presentation, not redraw requests.
use kiri_desktop as _;
use slint::ComponentHandle;
slint::slint! {
    #[edition = "1.19"]
    export component Canvas inherits Window {
        no-frame:true;
        background:#182332;
        in property<int> tick;
        Rectangle {
            x:mod(root.tick * 4, 1200) * 1px; y:root.height * 0.5;
            width:180px; height:4px; background:#54bfff;
        }
        Text { text:"Kiri  ·  Esc to exit"; color:#ccddee; horizontal-alignment:center; y:root.height * 0.42; }
        forward-focus: scope;
        scope := FocusScope {
            key-pressed(e) => {
                if e.text == Key.Escape { root.stop(); return accept; }
                return reject;
            }
        }
        callback stop();
    }
}
fn main() -> Result<(), Box<dyn std::error::Error>> {
    #[cfg(target_os = "macos")]
    unsafe {
        unsafe extern "C" {
            fn install_probe();
        }
        install_probe();
    }
    slint::BackendSelector::new()
        .backend_name("winit".into())
        .renderer_name("femtovg-wgpu".into())
        .select()?;
    let ui = Canvas::new()?;
    ui.on_stop(|| {
        let _ = slint::quit_event_loop();
    });
    ui.window().set_size(slint::PhysicalSize::new(3840, 2160));
    let weak = ui.as_weak();
    let start = std::time::Instant::now();
    ui.window()
        .set_rendering_notifier(move |phase, _| {
            if matches!(phase, slint::RenderingState::AfterRendering) {
                let Some(ui) = weak.upgrade() else { return };
                let tick = ui.get_tick() + 1;
                if tick == 1 {
                    eprintln!(
                        "size={:?} scale={}",
                        ui.window().size(),
                        ui.window().scale_factor()
                    );
                }
                ui.set_tick(tick);
                if start.elapsed().as_secs() >= 5 {
                    eprintln!("callbacks={tick}");
                    let _ = slint::quit_event_loop();
                } else {
                    ui.window().request_redraw();
                }
            }
        })
        .unwrap();
    ui.run()?;
    Ok(())
}
