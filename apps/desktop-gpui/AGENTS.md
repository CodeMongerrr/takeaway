# The Mac app

The GPUI window, recorder, editor and Settings. This is its own Cargo workspace with its own lockfile and toolchain, so run every command from here.

## Key places

- `src/application.rs`: the window and root view.
- `src/product/`: Settings, onboarding, account and plan, providers.
- `src/workspace/`: note list, open note, search, calendar.
- `src/meeting/`: recording, upload, summaries.
- `src/editor/`: the editor and transcript view.
- `tests/screens.rs`: renders the screens to PNGs from `tests/screens/*.sql`.

## Traps

- A root `cargo` command does not cover this workspace.
- Long files: `src/workspace/open_note.rs`, `src/workspace/calendar.rs`, `src/editor/transcript.rs`. Split them rather than growing them.
- UI text goes through `src/i18n.rs` and `locales/en/messages.po`; a test fails on an unused string.
- Use design kit values: `build.rs` reads `packages/design-system/src/tokens.css`.
- The screens test does nothing unless `TAKEAWAY_SCREENS_DIR` is set.
- A recording test uses `crates/audio-mock`, never a real microphone.

## How to test

- `cargo fmt --check`
- `cargo clippy --locked --workspace --all-targets --no-deps -- -D warnings`
- `cargo test --locked --workspace`
- One test: `cargo test --locked --workspace <name>`
- Screens: `TAKEAWAY_SCREENS_DIR=screens cargo test --locked --test screens` (add `TAKEAWAY_SCREENS_DARK=1` for the dark theme)
