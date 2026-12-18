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
    ui.on_action(move |key| {
        dismiss();
        match key.as_str() {
            "open" => photo::open(id),
            "copy" | "pin" | "trash" => {
                library::asset_action(id, key.to_string(), None, String::new())
            }
            _ => (),
        }
    });
    #[cfg(target_os = "macos")]
    macos::remember_origin();
    let shown = ui.show();
    #[cfg(target_os = "macos")]
    macos::restore_origin();
    shown?;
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
    timer.start(
        slint::TimerMode::Repeated,
        Duration::from_millis(1200),
        move || {
            if weak.upgrade().is_some_and(|u| !u.get_hovered()) {
                dismiss();
            }
        },
    );
    TOAST.set(Some((ui, timer)));
    Ok(())
}
