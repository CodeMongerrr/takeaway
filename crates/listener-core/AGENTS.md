# listener-core

Records a meeting and runs the transcription pipeline through its session actors.

## Key places

- `src/actors/`: the recorder, source and session actors.
- `src/actors/recorder/chunks.rs`: chunked persistence, with its tests next to the code.
- `src/runtime.rs`, `src/lib.rs`: the public surface.

## Traps

- Recording tests use `crates/audio-mock`, never a real microphone.
- Tests check the order of events, never a clock, and every wait is bounded.
- Schema and migrations do not belong here. See `crates/db-app`.
- Ask before adding a dependency.

## How to test

- `cargo test --locked -p listener-core`
- One test: `cargo test --locked -p listener-core <name>`
