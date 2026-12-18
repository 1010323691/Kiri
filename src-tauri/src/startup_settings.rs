//! Explicit, OS-owned login startup. Merely launching Kiri never registers it.
use tauri::WebviewWindow;

const LOAD_ERROR: &str = "Couldn't load startup settings.";
const CHANGE_ERROR: &str = "Couldn't change startup settings.";
const OPEN_ERROR: &str = "Couldn't open system startup settings.";

include!("startup_native.rs");

fn library_owner(window: &WebviewWindow) -> Result<(), String> {
    if window.label() != "library" {
        return Err("Startup settings are only available in Settings.".into());
    }
    Ok(())
}

fn report<T>(result: Result<T, String>, message: &str) -> Result<T, String> {
    result.map_err(|error| {
        log::warn!("[startup] {message} {error}");
        message.to_string()
    })
}

#[tauri::command]
pub fn get_startup_settings(window: WebviewWindow) -> Result<StartupSettingsDto, String> {
    library_owner(&window)?;
    report(native::get(), LOAD_ERROR)
}

#[tauri::command]
pub fn set_startup_enabled(
    window: WebviewWindow,
    enabled: bool,
) -> Result<StartupSettingsDto, String> {
    library_owner(&window)?;
    report(native::set(enabled), CHANGE_ERROR)
}

#[tauri::command]
pub fn open_system_startup_settings(window: WebviewWindow) -> Result<(), String> {
    library_owner(&window)?;
    report(native::open_settings(), OPEN_ERROR)
}
