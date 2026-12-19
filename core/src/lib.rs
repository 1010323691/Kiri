// Shared sources until the legacy host is retired. No desktop runtime dependency.
#[path = "../../src-tauri/src/core/mod.rs"]
pub mod core;
#[path = "../../native-capture/src/geom.rs"]
pub mod geom;
#[path = "../../src-tauri/src/ocr/paddle.rs"]
mod paddle;
#[path = "../../src-tauri/src/qr.rs"]
pub mod qr;
#[path = "../../native-capture/src/selection.rs"]
pub mod selection;
pub mod session;
pub mod translate;

pub fn recognize_local(
    models: &std::path::Path,
    png: &[u8],
    cancel: &std::sync::atomic::AtomicBool,
) -> anyhow::Result<String> {
    paddle::recognize_cancellable(models, png, cancel)
}
pub use paddle::recognize as recognize_image;
