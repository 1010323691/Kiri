use super::*;
use std::time::Duration;
thread_local! {
    static TOAST:RefCell<Option<(ToastWindow,slint::Timer)>>=const{RefCell::new(None)};
}

/// Transparent wgpu windows render black on Windows, so popups there are
/// opaque and take the system's rounded corners instead.
pub(crate) const OPAQUE: bool = cfg!(windows);

/// A message box that is sure to appear. On Windows a MessageBox shows itself
/// only once its modal loop finds the queue idle, which Slint's redraw traffic
/// can postpone forever: the box stays hidden while it blocks every window. A
/// watcher thread shows any hidden dialog of the calling thread instead.
pub(crate) fn dialog() -> rfd::MessageDialog {
    #[cfg(windows)]
    {
        use windows::Win32::{
            Foundation::{HWND, LPARAM},
            System::Threading::GetCurrentThreadId,
            UI::WindowsAndMessaging::*,
        };
        let thread = unsafe { GetCurrentThreadId() };
        std::thread::spawn(move || {
            unsafe extern "system" fn reveal(hwnd: HWND, found: LPARAM) -> windows::core::BOOL {
                let mut class = [0u16; 16];
                let n = unsafe { GetClassNameW(hwnd, &mut class) } as usize;
                let dialog = windows::core::w!("#32770");
                if class[..n] == *unsafe { dialog.as_wide() }
                    && !unsafe { IsWindowVisible(hwnd) }.as_bool()
                {
                    unsafe {
                        let _ = ShowWindow(hwnd, SW_SHOW);
                        let _ = SetForegroundWindow(hwnd);
                        *(found.0 as *mut bool) = true;
                    }
                }
                true.into()
            }
            for _ in 0..40 {
                std::thread::sleep(Duration::from_millis(50));
                let mut found = false;
                unsafe {
                    let _ = EnumThreadWindows(
                        thread,
                        Some(reveal),
                        LPARAM(&raw mut found as isize),
                    );
                }
                if found {
                    break;
                }
            }
        });
    }
    rfd::MessageDialog::new()
}

/// Run `f` once the native window behind a just-shown component exists:
/// Slint creates it on a later event-loop turn, not inside `show()`.
pub(crate) fn when_mapped<C: slint::ComponentHandle + 'static>(ui: &C, f: impl FnOnce(&C) + 'static) {
    let weak = ui.as_weak();
    slint::Timer::single_shot(Duration::from_millis(30), move || {
        if let Some(ui) = weak.upgrade() {
            f(&ui);
        }
    });
}

/// Ask Windows 11 to round a shown borderless window. Earlier systems ignore it.
pub(crate) fn round_corners<C: slint::ComponentHandle + 'static>(ui: &C) {
    #[cfg(windows)]
    when_mapped(ui, |ui| round_now(ui.window()));
    #[cfg(not(windows))]
    let _ = ui;
}

#[cfg(windows)]
fn round_now(window: &slint::Window) {
    window.with_winit_window(|w| {
        use slint::winit_030::winit::raw_window_handle::{HasWindowHandle, RawWindowHandle};
        use windows::Win32::{
            Foundation::HWND,
            Graphics::Dwm::{DWMWA_WINDOW_CORNER_PREFERENCE, DWMWCP_ROUND, DwmSetWindowAttribute},
        };
        let Ok(handle) = w.window_handle() else {
            return;
        };
        if let RawWindowHandle::Win32(win) = handle.as_raw() {
            let preference = DWMWCP_ROUND;
            unsafe {
                let _ = DwmSetWindowAttribute(
                    HWND(win.hwnd.get() as _),
                    DWMWA_WINDOW_CORNER_PREFERENCE,
                    (&raw const preference).cast(),
                    std::mem::size_of_val(&preference) as u32,
                );
            }
        }
    });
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
    ui.set_opaque(OPAQUE);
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
    round_corners(&ui);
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
    ui.set_opaque(OPAQUE);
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
    when_mapped(&ui, |ui| {
        // Top right of the primary monitor. Move it through Slint: a winit move
        // is overwritten by the position Slint keeps for the window.
        let spot = ui.window().with_winit_window(|w| {
            let m = w.primary_monitor().or_else(|| w.current_monitor())?;
            let (p, size) = (m.position(), m.size());
            let pad = (16. * m.scale_factor()) as i32;
            let width = (360. * m.scale_factor()) as i32;
            Some(slint::PhysicalPosition::new(
                p.x + size.width as i32 - width - pad,
                p.y + 3 * pad,
            ))
        });
        if let Some(Some(spot)) = spot {
            ui.window().set_position(spot);
        }
        #[cfg(windows)]
        round_now(ui.window());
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
