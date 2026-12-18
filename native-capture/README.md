# Kiri Slint · native quick capture

Kiri starts in the tray. Open the library with the tray icon or `--library`.
The parent owns capture, OS permissions, clipboard writes and persistence.
The helper uses Slint 1.19.1 and Rust 1.95+. The main Cargo build stages the
target-specific helper. No checkout of the original private projects is needed.

- Drag to select or click a window. On release, the full Kiri toolbar opens automatically. Move or resize the selection before picking a tool.
- Copy the sampled HEX color with Ctrl/Cmd+C before selecting.
- Press Enter or double-click inside the selection to copy and save.
- Press E before selecting to open the original mode selector. There is no intermediate Edit button.
- Esc cancels. Right-click clears an existing selection, then cancels.
- Direct OCR and recording shortcuts use the original UI.

The host starts PNG encoding off the input thread after the helper shows the frame.
Slint keeps the selection visible until the WebView loads its image and crosses two
animation frames. The dismissal is scoped to the capture UUID and returns any
Enter queued by Slint. Escape hides Slint immediately and signals cancellation
independently of WebKit. Missing paint acknowledgement cancels the handoff after
1.5 s from editor creation. On macOS create the WebView visible on release.
A hidden preload may be suspended before its animation frame callbacks run.
The overlay route suspends at the React root to avoid an empty fallback delay.

Set `KIRI_CAPTURE_ENGINE=software` to select the software renderer or
`KIRI_CAPTURE_ENGINE=webview` to skip the helper. By default the helper tries
FemtoVG WGPU. If a session fails the same frozen frame opens in the WebView.
The next attempt uses software. Two consecutive failures disable the helper
until restart. A private shared mapping holds up to 4096 × 2304 RGBA pixels.
Larger frames or unavailable mappings use the inherited pipe. The helper
never receives library paths, credentials or file write instructions.

## Checks

From the repository root, run `cargo test --locked --manifest-path native-capture/Cargo.toml`
and `./scripts/check.sh`. With an interactive desktop, these commands briefly
cover the display with a generated 3840 × 2160 frame. The example is not
bundled and does not capture the desktop or write to the clipboard.

```sh
cd native-capture
cargo run --locked --example roundtrip
cargo run --locked --example roundtrip -- --cpu
cargo run --locked --release --example roundtrip -- --drag
```

The example injects pointer and keyboard events into Slint, then checks the
release endpoint for confirmation, handoff and cancellation. The optional
8-second drag counts Slint AfterRendering callbacks. These are not physical
display presentations. Window request latency excludes desktop capture and
does not measure first visible frame. Escape interrupts the run.

## Source and licenses

The owner authorized the necessary original selection and rectangle logic
from SnipPad revision `eed050d` (derived from ReviewTool) for redistribution
under this repository's MIT license. The imported code is limited to
`src/selection.rs` and the PxRect portion of `src/geom.rs`. No other files
from either private repository are included. The upstream Kiri copyright and
license remain in the repository root. Slint is used under its
[Royalty-free Desktop, Mobile, and Web Applications License 2.0](https://www.slint.dev/legal/royalty-free/).
Keep the Slint attribution badge visible on the public distribution page.
