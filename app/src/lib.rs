// The native media services share the original codecs and export validation.
pub use kiri_core::core;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../src-tauri/src/capture/mod.rs"]
pub mod capture;
#[path = "../../src-tauri/src/gif.rs"]
pub mod gif;
#[cfg(target_os = "linux")]
#[path = "../../src-tauri/src/linux_audio.rs"]
pub mod linux_audio;
#[cfg(target_os = "linux")]
#[path = "../../src-tauri/src/linux_media.rs"]
pub mod linux_media;
#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/macos_media.rs"]
pub mod macos_media;
#[path = "../../src-tauri/src/media_import.rs"]
pub mod media_import;
#[cfg(windows)]
#[path = "../../src-tauri/src/media_source_windows.rs"]
pub mod media_source_windows;
#[cfg(target_os = "linux")]
#[path = "../../platform/linux/mod.rs"]
pub mod platform;
#[cfg(any(windows, target_os = "linux"))]
#[path = "../../src-tauri/src/record.rs"]
pub mod record;
#[path = "../../src-tauri/src/video_export.rs"]
pub mod video_export;
#[path = "../../src-tauri/src/video_export_failure.rs"]
pub mod video_export_failure;
#[cfg(any(windows, target_os = "linux"))]
pub mod microphone {
    pub mod devices {
        pub const SELECTED_UNAVAILABLE: &str =
            "The selected microphone is unavailable. Choose another microphone and try again.";
        #[derive(Debug, Clone, serde::Serialize, PartialEq, Eq)]
        pub struct MicrophoneDevice {
            pub id: String,
            pub name: String,
        }
        #[cfg(windows)]
        pub use crate::win::cpal_input_device;
    }
}
#[path = "../../src-tauri/src/startup_native.rs"]
pub mod startup;
#[cfg(windows)]
#[path = "../../platform/windows/mod.rs"]
pub mod win;

#[cfg(target_os = "macos")]
pub fn with_preview_layers<T>(
    effects: &[video_export::VideoEffect],
    annotations: &[video_export::VideoAnnotation],
    open: impl FnOnce(*const std::ffi::c_void, usize, &[usize]) -> T,
) -> anyhow::Result<T> {
    use video_export::*;
    let pixels = prepare_annotations_controlled(annotations, &ExportControl::default())?;
    let order = composition_order(effects, &pixels);
    let descriptors = native_descriptors(&pixels);
    Ok(open(descriptors.as_ptr().cast(), descriptors.len(), &order))
}

#[path = "../../src-tauri/src/remote_ocr.rs"]
pub mod remote_ocr;

#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/provider_store.rs"]
pub mod providers;

#[cfg(target_os = "macos")]
#[path = "../../src-tauri/src/support_info.rs"]
pub mod support_info;
