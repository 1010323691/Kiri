use super::*;
use tray_icon::{
    Icon, TrayIcon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};
pub fn install(ui: &Overlay) -> anyhow::Result<TrayIcon> {
    let menu = Menu::new();
    for (name, index) in commands::MENU {
        menu.append(&MenuItem::with_id(index.to_string(), name, true, None))?;
    }
    let image = image::load_from_memory(include_bytes!(
        "../../src-tauri/icons/tray-viewfinder-windows.png"
    ))?
    .into_rgba8();
    let (w, h) = image.dimensions();
    let icon = Icon::from_rgba(image.into_raw(), w, h)?;
    let weak = ui.as_weak();
    let target = std::sync::Mutex::new(weak);
    MenuEvent::set_event_handler(Some(move |e: MenuEvent| {
        if let Ok(index) = e.id.0.parse::<usize>()
            && let Ok(weak) = target.lock()
        {
            let _ = weak.upgrade_in_event_loop(move |u| commands::tray(&u, index));
        }
    }));
    Ok(TrayIconBuilder::new()
        .with_icon(icon)
        .with_tooltip("Kiri Slint")
        .with_menu(Box::new(menu))
        .build()?)
}
