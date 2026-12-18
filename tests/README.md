# Native capture checks

The inventory in `baseline.tsv` names the 13 legacy windows, 135 command declarations including conditional variants, and 27 Rust modules using Tauri at `e1157c0`. A row records scope, not parity.

Run from the repository root. The workspace has no Tauri dependency. The old host and the new binaries currently share the same Rust sources for data formats, selection, OCR and QR.

```sh
cargo xtask test
cargo check --locked -p kiri-desktop --target x86_64-pc-windows-msvc
cargo xtask prepare aarch64-apple-darwin --offline
cargo run --locked --release --example roundtrip --features probe
```

The Metal roundtrip uses a generated image and a disposable library. It never requests capture access. Test the signed OCR engine independently with the bundled fixture by setting `KIRI_TEST_PADDLE_OCR_BIN` and `KIRI_TEST_PADDLE_OCR_MODELS` to absolute paths in the verified runtime and running `cargo test --release -p kiri-core packaged_helper_reads_a_real_fixture -- --ignored`.

## Local display diagnostics

The `mac-bundle` development app needs a new directory path in `KIRI_DEV_LIBRARY`. Its development shortcut is Control + Option + K. Use the stable local certificate fingerprint in `KIRI_SIGNING_IDENTITY`. Do not distribute the diagnostic bundle or replace the installed app.

`cargo xtask mac-probe` produces a separate signed timing harness. Install via `scripts/install-app.sh` with the printed absolute path as `KIRI_BUILD_APP` and an isolated absolute `KIRI_INSTALL_PATH`. Run the installed diagnostic executable with `--timings` on a dedicated interactive desktop. It temporarily covers the display containing the pointer and uses real screen capture. Esc ends the run. It records timestamps and selection geometry signatures only. Direct stdout to `RUN.csv` and stderr to `RUN.log`.

- `--timings` runs a short smoke test.
- `--timings --drag` runs three 30.25 second drag trials. It generates pointer updates internally using a bounded queue and the application input callback.
- `--timings --warm` runs 101 capture cycles. Each idle sample is taken before the next trigger. Sample zero is the initial baseline.
- `cargo xtask trace RUN` reads the two files. It discards zero presentation times and consecutive duplicate selection states. FPS uses the entire drag interval. The toolbar timestamp uses the first presented frame marked selected. A physical click and Esc disappearance require separate verification.

## Acceptance

`cargo xtask gate` checks macOS development evidence. `cargo xtask release-gate` also requires Windows and both Linux display protocols. The default directory is `target/evidence`. Store a JSON report and the matching raw trace for each platform, named e.g. `macos.json` and `macos.trace`. The input structure and required checks are defined in `xtask/src/main.rs`. Evidence must match HEAD and must be reviewed alongside the raw trace. Synthetic tests, remote builds and abbreviated timing reports are never promoted automatically.

Each new Mac timing log includes one low-priority sample per second, plus idle time before and after the run. The comma-separated `system` fields are monotonic seconds, whole-host CPU %, process CPU % relative to one logical core, whole-device GPU %, process RSS bytes, kernel VM pressure level, swap bytes in use, cumulative pages swapped out, and NSProcessInfo thermal state. Pressure 1 is normal. Thermal 0 is nominal. GPU -1 means unavailable. High device utilization alone cannot be attributed to Kiri. A process RSS drop does not establish driver texture reclamation.

The timing probe stops on critical VM pressure, serious or critical thermal state, or five consecutive whole-host CPU samples of at least 95%. These are diagnostic guardrails only. No system polling is compiled into the default app.

## Mac measurements on 2dcd3f7

The signed arm64 diagnostic ran on Apple M6, macOS 27.2.1, external 3840 × 2160 at 120 Hz. Measurements use the app's start callback, Metal presentation timestamps, and a changing selection signature. They exclude keyboard delivery, toolbar hit testing and visible Esc withdrawal.

| Trial | Duration | Unique frames | FPS | Interval P95 | Intervals over 33 ms |
|---|---:|---:|---:|---:|---:|
| 1 | 30.255 s | 3626 | 119.850 | 8.334 ms | 0 |
| 2 | 30.251 s | 3628 | 119.931 | 8.334 ms | 0 |
| 3 | 30.250 s | 3628 | 119.933 | 8.334 ms | 0 |

The 100 warm cycles had P95 112.690 ms to the first presented frame, exceeding 100 ms. Toolbar presentation P95 was 31.806 ms. Idle RSS median increased by 0.195 MiB during the selection and dismissal workload. This does not certify the mixed 4K/5K workload. The macOS gate remains closed.

A later experiment mapping a hidden placeholder before capture missed the stationary frame in 16 of 100 trials. That experiment was reverted. Its 88 load samples showed 41.67% maximum host CPU, 14.59% maximum process CPU relative to one core, 68% maximum device GPU, normal pressure, nominal thermal state and no new swapouts. These load samples belong to the rejected experiment only.

## Native workflow checks

Use a temporary library throughout development. Never point the test executable at an installed library. The normal app reads the existing Slint configuration and starts in the tray. The development environment variable changes both the library and settings root.

```sh
export KIRI_DEV_LIBRARY="$(mktemp -d)/library"
cargo run --release --locked --example library_check --features probe
cargo run --release --locked --example library_check --features probe -- /absolute/path/to/test-card.mp4
cargo check --locked --target x86_64-pc-windows-msvc -p kiri-desktop --tests
```

The video check needs a disposable, decodable MP4 longer than one second on macOS. It exercises playback, seeking, splitting, a privacy mask, arrow and text layers, changing layer priority, saving the project and exporting a new MP4 into the temporary library. Both variants exercise search, photo cropping, favorite, trash and restore through Slint callbacks. The harness does not operate on the installed app. All synthetic sources are confined to tests or explicit examples.

For a second launch, run the same installed executable with the same test environment and exactly one of the following arguments.

| Command | Expected result |
| --- | --- |
| `--library` | Focus or open the library |
| `--capture` | Enter selection |
| `--record` | Select a region, then configure recording |
| `--ocr` | Select a region, then recognize locally |
| `--toggle-recording-pause` | Pause or resume an active recording |
| `--stop-recording` | Finish the current recording |
| `--finish-scroll-capture` | Finish a validated scrolling capture |
| `--cancel-scroll-capture` | Discard the current scrolling capture |

The single-instance test uses a private per-launch directory and a filesystem watcher. It checks that duplicate and malformed flags are rejected, and that stale requests from a previous launch cannot control the new owner.

## Packaging for internal checks

Set the local certificate fingerprint in `KIRI_SIGNING_IDENTITY` on macOS. Run `cargo xtask package --offline` on a host with prepared OCR models. Omit `--offline` to allow retrieval of missing pinned OCR resources. Cargo dependency resolution is controlled separately by Cargo. The package command builds for the current host and writes an isolated directory in `target/packages`. Run `shasum -a 256 -c SHA256SUMS` there. macOS uses codesign and hdiutil, Windows uses NSIS makensis, and Linux uses dpkg-deb. Packaging does not install, upload, notarize, or attest to an interactive display test.

The signed macOS probe supports `--timings --region-check`. It requires a 3840 × 2160 primary display with the centered 256 × 192 physical pixels fully covered by an external green test card throughout the run. It intentionally excludes the probe itself, records two short silent segments in a temporary directory, validates the merged dimensions and duration, and drops the files. Use a dedicated desktop with screen recording access. A successful probe is not evidence of microphone, loopback, or long-recording reliability.

## Mac regression checklist

- Run the signed capture probe on an idle desktop. A short run has three samples. Use the warm and drag modes for percentile and sustained frame-rate claims.
- Test a secondary display above and to the left of the main display. Move the cursor to the other display immediately after invoking capture. The frame, overlay, scroll area and recording region should stay on the original display. Change its scale before starting a recording and check that the invalid selection is rejected.
- In the synthetic roundtrip, verify that the next session starts without marks. Click the injected 1500 × 900 window and change its size to 640 × 480. The synthetic test exercises selection geometry independently of the WindowServer query.
- Test editing an existing screenshot in a temporary library. Remove individual layers, undo and redo, replace text, then save. Removing the last layer should restore clean pixels. For pins, C copies the sampled color, E edits a copy, and the arrow keys adjust opacity.
- Select several items and export twice to the same temporary folder. Confirm that existing files keep their contents. Check the visible thumbnails after changing the search text or library.
- Remote recognition always starts with local OCR. Confirm that cancelling the disclosure sends nothing. Test network behavior with a local mock and synthetic data only. Check that the endpoint origin, model name, width, height and PNG byte count match the request.
- In Settings, switch between Simplified Chinese, English and Japanese. Reopen the library to check the language preference. Untranslated controls fall back to English. Some Rust status messages remain Chinese.
