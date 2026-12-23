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
    capture_end_of_note(cx, window, out);
}

/// Clean notes scrolled to the end: the last line and the caret stay above the Ask box.
fn capture_end_of_note(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<ApplicationView>,
    out: &std::path::Path,
) {
    // Coming from another note, this one opens on its notes.
    open(
        cx,
        window,
        Route::Session(SessionId("s-blank-upload".into())),
    );
    open(cx, window, Route::Session(SessionId("s-retro".into())));
    click(cx, window, 600., 300.);
    type_text(cx, window, &["cmd-down"]);
    let mut lines = ["enter"; 30].to_vec();
    lines.extend(["l", "a", "s", "t"]);
    type_text(cx, window, &lines);
    capture(cx, window, out, "note-end-above-ask");
    type_text(cx, window, &["cmd-z"; 34]);
}
