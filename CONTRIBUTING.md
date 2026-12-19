# Contributing to kiri

Thanks for helping make kiri better. Pull requests are welcome for bug fixes,
features, documentation, and translations, including your first contribution.

AI-assisted contributions are welcome. You may use AI tools to help with code,
tests, documentation, or translations. Please review and understand everything
you submit, verify it with checks appropriate to the change, and include a
summary of the change and your verification results in the PR.

CI runs required checks on ordinary commits; request platform acceptance packages
or full verification explicitly. See `.github/workflows/build.yml` and `scripts/qa/ci-plan.py` for CI profiles.

## Development setup

Kiri Slint is a native Rust + Slint application. The root Cargo workspace holds
`app/` (the application), `core/` (business logic), and `xtask/` (packaging and
evidence gates); `ui/`, `render/`, and `platform/` are compiled into `app/`.
`native-capture/` is a separate workspace for the capture helper.

`src-tauri/` and `src/` are the legacy Tauri/React host. They are excluded from
the root workspace but still supply shared Rust and Objective-C sources, locale
catalogs, icons, OCR assets, and fixtures to the native build, so a change to a
shared file must keep both hosts building. See `AGENTS.md` and
`docs/native-rewrite.md`.

Use Rust 1.95+. Node.js 20.19+ (or 22.12+) and pnpm are needed only for the
legacy host and the release-tool tests. macOS development requires macOS 14+;
Windows-specific behavior is also built in CI.

Install Xcode Command Line Tools on macOS, MSVC C++ build tools on Windows,
or the [Ubuntu dependencies](docs/linux.md#build-from-source) on Linux.

```bash
git clone https://github.com/yuxino/kiri.git
cd kiri
cargo check --workspace --locked
# Fetch and verify the OCR engine and models for a target, e.g.:
cargo xtask prepare aarch64-apple-darwin
# Legacy host only:
pnpm install --frozen-lockfile
pnpm tauri dev
```

`cargo check` and `cargo build` never download models or package anything.
`cargo xtask prepare` and `cargo xtask package` do that explicitly and verify
the pinned OCR engine and PP-OCRv6 small models first. Recognition works
offline after installation.

Before submitting changes:

```bash
./scripts/check.sh
```

During iteration, `./scripts/check.sh --quick native` checks and tests the
Slint workspace and the capture helper; `--quick frontend|rust|ci` cover the
legacy host and repository scripts. With an interactive desktop the helper
tests briefly cover the display with a generated frame. Acceptance evidence
and timing probes are described in `tests/README.md`.

Capture tests must use injected data or an isolated harness; normal development
and production builds always capture the real desktop and use the real local
library.

For macOS capture, recording, focus, or permission work, sign with a stable
identity (`KIRI_SIGNING_IDENTITY`; see `scripts/codesign-identity.sh`).
`cargo xtask mac-bundle` builds a signed diagnostic app that needs a fresh
directory in `KIRI_DEV_LIBRARY`; do not distribute it or let it replace the
installed app. It bundles local translation from the offline cache, so run
`cargo xtask translate <target>` once with network access first (`cargo xtask
package` does this itself). `./scripts/package-app.sh` still packages the legacy host. Do
not reset privacy permissions or use the user's capture library as test data.

## Pull requests

- Keep each change focused and explain the user-facing behavior.
- Add or update core tests when changing storage, metadata, or geometry.
- Keep feature claims aligned with current source and `AGENTS.md`.
- Preserve local-first behavior. Network features require an explicit user
  action and a documented privacy model.
- Remove unused dependencies and avoid adding new ones without a concrete
  platform or product need.

Use Issues for bugs and feature discussion. Do not include private captures,
credentials, or personal paths in reports.
