//! A note with some words and the rest still on its way: 62 of 86 minutes written.

use super::*;

pub(super) fn capture_rest(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<ApplicationView>,
    profile: &std::path::Path,
    out: &std::path::Path,
) {
    let waiting = profile.join("vault/sessions/s-retro/audio-recovery");
    std::fs::create_dir_all(&waiting).unwrap();
    for minute in 62..86 {
        let (start, end) = (minute * 60_000, (minute + 1) * 60_000);
        std::fs::write(waiting.join(format!("1-{start}-{end}-{start}.mp3")), b"x").unwrap();
    }
    // The view counts every two seconds.
    cx.advance_clock(Duration::from_secs(3));
    cx.run_until_parked();
    capture(cx, window, out, "transcript-rest");
    std::fs::remove_dir_all(waiting).unwrap();
}

/// `TAKEAWAY_SCREENS_ONLY=note-end` captures only this: long clean notes scrolled to the end,
/// their last line and the caret above the Ask box. `false` for any other run.
pub(super) fn only_end_of_note(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<ApplicationView>,
    runtime: &RuntimeHandle,
    out: &std::path::Path,
) -> bool {
    if std::env::var("TAKEAWAY_SCREENS_ONLY").as_deref() != Ok("note-end") {
        return false;
    }
    script(runtime, include_str!("late/long-notes.sql"));
    open(cx, window, Route::Session(SessionId("s-long".into())));
    click(cx, window, 600., 300.);
    type_text(cx, window, &["cmd-down"]);
    capture(cx, window, out, "note-end-above-ask");
    true
}
