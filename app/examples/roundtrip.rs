//! Development-only synthetic Metal import and overlay lifecyle test.
#[cfg(target_os = "macos")]
#[allow(dead_code)]
#[path = "../src/main.rs"]
mod desktop;
#[cfg(not(target_os = "macos"))]
fn main() {
    panic!("Metal test requires macOS")
}
#[cfg(target_os = "macos")]
fn main() -> anyhow::Result<()> {
    desktop::run_probe()
}
