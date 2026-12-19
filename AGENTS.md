# AGENTS.md

Kiri Slint is a local-first native desktop capture workspace for macOS, Windows, and Linux, written in Rust with a Slint UI. It starts in the tray; the library opens on demand.

## Layout

- Root `Cargo.toml` is the workspace: `app/` (`kiri-desktop`, the Slint application), `core/` (`kiri-core`, pure Rust business logic), `xtask/` (packaging, evidence gates).
- `ui/*.slint` holds the interface, `render/` the annotation renderer, `platform/{macos,windows,linux}/` the system calls (macOS goes through the Objective-C files there). These directories are not crates; `app/` pulls them in with `#[path]`.
- `native-capture/` (`kiri-slint-capture` + `transport/`) is a separate workspace. `core/` reuses its `selection.rs` and `geom.rs`.
- `src-tauri/` and `src/` are the legacy Tauri/React host and are excluded from the workspace, but they are not dead code: `app/` and `core/` compile `src-tauri/src` modules (capture, record, video export, GIF, OCR, QR, remote OCR, provider store, `core/`) and its Objective-C sources via `#[path]` and `app/build.rs`; locale catalogs come from `src/i18n/*.json`; icons, OCR assets, and test fixtures live under `src-tauri/`. A change to a shared file must keep both hosts building. Do not delete or move these files without updating every `#[path]`, `include_*!`, and `xtask` reference.
- `docs/native-rewrite.md` is the migration plan; `tests/README.md` covers native checks, timing probes, and evidence gates.

## Non-automatable constraints

- Screenshot completion stays clipboard-first and restores focus to the originating app; never open the library automatically after every capture.
- Keep Kiri local-first: never add silent uploads, analytics, accounts, periodic update timers, or automatic remote OCR retries/fallbacks. Upstream updates stay disabled. Remote OCR always requires explicit per-image user disclosure (origin, model, dimensions, byte size), and credentials never reach the UI layer, the capture helper, or the legacy WebView.
- Local OCR runs as an on-demand separate process; the main process never loads recognition models.
- Keep `AssetLibrary` compatible with existing user libraries, preserve recoverable Trash, never touch a user's real library during QA (development bundles need a fresh directory in `KIRI_DEV_LIBRARY`), and never add a runtime synthetic-capture mode to the shipping app.
- On macOS, verify permission-sensitive changes with a build signed by a stable `KIRI_SIGNING_IDENTITY`; never use ad-hoc signing or `tccutil reset`. `cargo xtask mac-bundle` output is diagnostic only: do not distribute it or let it replace the installed app. Install a prebuilt bundle through `./scripts/install-app.sh` with `KIRI_BUILD_APP` and an isolated `KIRI_INSTALL_PATH`; without `KIRI_BUILD_APP` that script still builds the legacy Tauri bundle.
- Synthetic tests, remote builds, Xvfb, and browser emulation do not establish native Wayland, Windows DPI, macOS permission, or physical display frame-rate acceptance. `cargo xtask gate` / `release-gate` evidence must match HEAD and be reviewed with the raw trace.
- Public release notes must be English first then Simplified Chinese (`## English` / `## 中文`).

## Verification

Run `./scripts/check.sh` before submitting. During iteration use `--quick native` (Slint workspace and capture helper check/test), `--quick rust` and `--quick frontend` (legacy host, needed when `src-tauri/` or `src/` changes), or `--quick ci` (repository scripts).
