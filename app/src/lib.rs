// The native media services share the original codecs and export validation.
pub use kiri_core::core;
#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/gif.rs"]
pub mod gif;
#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/macos_media.rs"]
pub mod macos_media;
#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/video_export.rs"]
pub mod video_export;
