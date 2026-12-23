//! A note with some words and the rest still on its way.

use super::*;

pub(super) fn capture_rest(
    cx: &mut HeadlessAppContext,
    window: WindowHandle<ApplicationView>,
    out: &std::path::Path,
) {
    let session = SessionId("s-retro".into());
    cx.update(|cx| desktop_gpui::ui::writing::coming_for_captures(session, cx));
    capture(cx, window, out, "transcript-rest");
}
