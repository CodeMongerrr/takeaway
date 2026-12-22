# The recorder helper

A Swift package that records microphone and system audio for the Mac app, and writes the live wire format.

## Key places

- `Sources/CaptureCore/`: capture, timeline, call audio, wire format.
- `Tests/CaptureCoreTests/`: the tests, including `LiveOutputTests` and `MicrophoneRecoveryTests`.
- `Info.plist`: the permission descriptions.

## Traps

- Audio callbacks run on realtime threads: no allocation there, and no lock held across a callback.
- Tests check the order of events, never a clock. A sleep-based wait flakes on a loaded runner.
- A fake backend's flags default off; do not leave a test depending on a sleep.
- Never ask for a permission the app does not use.

## How to test

- `swift test --package-path tools/meeting-capture`
- One test: `swift test --package-path tools/meeting-capture --filter <name>`
