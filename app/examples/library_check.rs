//! Exercises the real window callbacks on a disposable library.
#[allow(dead_code)]
#[path = "../src/main.rs"]
mod desktop;
fn main() -> anyhow::Result<()> {
    desktop::check_library()
}
