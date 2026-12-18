use super::*;
use std::time::Duration;
thread_local! {
    static TOAST:RefCell<Option<(ToastWindow,slint::Timer)>>=const{RefCell::new(None)};
}

pub fn dismiss() {
    if let Some((ui, timer)) = TOAST.take() {
        timer.stop();
        let _ = ui.hide();
    }
}

pub fn confirm(
    title: &str,
    message: &str,
    accept: &str,
    commit: impl FnOnce() + 'static,
) -> anyhow::Result<()> {
    let ui = ConfirmWindow::new()?;
    locale::init(ui.global::<Locale>());
    ui.set_title_text(title.into());
    ui.set_message(message.into());
    ui.set_accept_text(accept.into());
    let pending = RefCell::new(Some(commit));
    let weak = ui.as_weak();
    ui.on_decide(move |yes| {
        if let Some(ui) = weak.upgrade() {
            let _ = ui.hide();
        }
        if let Some(f) = pending.take() {
            if yes {
                f();
            }
        }
    });
    ui.show()?;
    Ok(())
}

pub fn saved(
    id: uuid::Uuid,
    img: image::RgbaImage,
    detail: String,
) -> Result<(), slint::PlatformError> {
    if desktop(|d| d.loading || d.active.is_some()) || session::active() {
        return Ok(());
    }
    dismiss();
    let ui = ToastWindow::new()?;
    locale::init(ui.global::<Locale>());
    ui.set_preview(slint::Image::from_rgba8(
        slint::SharedPixelBuffer::clone_from_slice(img.as_raw(), img.width(), img.height()),
    ));
    ui.set_detail(detail.into());
    let weak = ui.as_weak();
    ui.on_action(move |key| {
        let Some(card) = weak.upgrade() else {
            return;
        };
        if card.get_pending() {
            return;
        }
        if matches!(key.as_str(), "trash" | "undo") {
            let restore = key == "undo";
            let target = card.as_weak();
            let task = Output::Library(Box::new(move |ctx| {
                let result = (|| -> anyhow::Result<()> {
                    let lib = ctx.library_mut()?;
                    let item = lib
                        .asset_by_id(&id)
                        .ok_or_else(|| anyhow::anyhow!("素材已不存在"))?;
                    anyhow::ensure!(item.trashed_at.is_some() == restore, "素材状态已变化");
                    if restore {
                        lib.restore(&id)?;
                    } else {
                        lib.move_to_trash(&id)?;
                    }
                    Ok(())
                })();
                let success = result.is_ok();
                let _ = slint::invoke_from_event_loop(move || {
                    if success {
                        library::refresh();
                    }
                    if let Some(card) = target.upgrade() {
                        card.set_pending(false);
                        if success && card.window().is_visible() {
                            if restore {
                                dismiss();
                            } else {
                                card.set_undo(true);
                                #[cfg(target_os = "macos")]
                                position_saved(&card);
                            }
                        }
                    }
                });
                result
            }));
            if desktop(|d| d.jobs.output.try_send(task)).is_ok() {
                card.set_pending(true);
            } else {
                library::error("操作队列忙，请重试".into());
            }
            return;
        }
        dismiss();
        match key.as_str() {
            "open" => photo::open(id),
            "copy" | "pin" => library::asset_action(id, key.to_string(), None, String::new()),
            _ => (),
        }
    });
    #[cfg(target_os = "macos")]
    position_saved(&ui);
    ui.show()?;
    #[cfg(target_os = "macos")]
    anchor_saved(&ui);
    #[cfg(not(target_os = "macos"))]
    ui.window().with_winit_window(|w| {
        if let Some(m) = w.current_monitor() {
            let p = m.position();
            let size = m.size();
            let pad = (16. * m.scale_factor()) as i32;
            w.set_outer_position(slint::winit_030::winit::dpi::PhysicalPosition::new(
                p.x + size.width as i32 - w.outer_size().width as i32 - pad,
                p.y + 3 * pad,
            ));
        }
    });
    let timer = slint::Timer::default();
    let weak = ui.as_weak();
    let elapsed = std::cell::Cell::new(0u32);
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(250),
        move || {
            let Some(u) = weak.upgrade() else {
                return;
            };
            if u.get_pending() || u.get_hovered() {
                elapsed.set(0);
                return;
            }
            elapsed.set(elapsed.get() + 250);
            if elapsed.get() >= if u.get_undo() { 3000 } else { 8000 } {
                dismiss();
            }
        },
    );
    TOAST.set(Some((ui, timer)));
    Ok(())
}

#[cfg(target_os = "macos")]
fn position_saved(ui: &ToastWindow) {
    let undo = ui.get_undo();
    ui.window()
        .set_size(slint::LogicalSize::new(360., if undo { 60. } else { 124. }));
    ui.window().set_position(macos::saved_position());
    anchor_saved(ui);
}

#[cfg(target_os = "macos")]
fn anchor_saved(ui: &ToastWindow) {
    ui.window()
        .with_winit_window(|w| macos::place_saved(w, ui.get_undo()));
}
