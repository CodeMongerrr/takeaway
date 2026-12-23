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
