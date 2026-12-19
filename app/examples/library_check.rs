//! Exercises the real window callbacks on a disposable library.
#[allow(dead_code)]
#[path = "../src/main.rs"]
mod desktop;
fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("--toast") {
        return desktop::check_toast();
    }
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).as_deref() == Some("--ocr") {
        return desktop::check_ocr();
    }
    desktop::check_library()
}
