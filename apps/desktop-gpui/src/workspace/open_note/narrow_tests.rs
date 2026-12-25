//! The recording controls stay in sight at the narrowest windows.

use desktop_runtime::{Profile, RuntimeHandle};
use gpui::{TestAppContext, px, size};

use super::NoteView;
use crate::meeting::live::{LiveMeeting, LiveState, SessionMode};

#[gpui::test]
fn stop_and_pause_stay_in_the_smallest_windows(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::ui::theme::UiFonts::init);
    let directory = tempfile::tempdir().unwrap();
    let (runtime, ready) = RuntimeHandle::start(Profile {
        database: directory.path().join("library.sqlite"),
    })
    .unwrap();
    futures::executor::block_on(ready.receive()).unwrap();
    let open =
        futures::executor::block_on(runtime.create_note("Weekly sync".into()).unwrap().receive())
            .unwrap();
    let session = open.summary.id.clone();
    let live = cx.update(LiveState::install);
    let (note, cx) = cx.add_window_view(|window, cx| NoteView::new(runtime.clone(), window, cx));
    note.update(cx, |note, cx| note.open(session.clone(), cx));
    cx.simulate_resize(size(px(420.), px(500.)));
    // Too narrow for a Share button: its rows lead the "..." menu, which stays in the window.
    let mut more = None;
    for _ in 0..2_000 {
        cx.update(|window, cx| window.draw(cx).clear(cx));
        cx.run_until_parked();
        more = cx
            .debug_bounds("note-more")
            .filter(|_| note.read_with(cx, |note, cx| !note.share_rows(cx).is_empty()));
        if more.is_some() {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    let more = more.expect("a narrow note offers its share rows");
    assert!(
        more.right() <= px(420.),
        "the menu button leaves the window: {more:?}"
    );
    live.update(cx, |state, cx| {
        state.set(Some(LiveMeeting::new(session, SessionMode::Active)), cx)
    });
    // A note window at its minimum, then the main window at its own with the sidebar closed.
    for (width, standalone) in [(420., true), (500., false)] {
        note.update(cx, |note, cx| {
            note.standalone = standalone;
            note.sidebar_expanded = false;
            cx.notify();
        });
        cx.simulate_resize(size(px(width), px(500.)));
        for _ in 0..2_000 {
            cx.update(|window, cx| window.draw(cx).clear(cx));
            cx.run_until_parked();
            let shown = cx
                .debug_bounds("pause-note")
                .filter(|_| note.read_with(cx, |note, _| note.compact_header));
            if shown.is_some() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        cx.update(|window, cx| window.draw(cx).clear(cx));
        for name in ["pause-note", "record-note"] {
            let bounds = cx
                .debug_bounds(name)
                .expect("a live note shows its controls");
            assert!(
                bounds.left() >= px(0.) && bounds.right() <= px(width),
                "{name} leaves a {width}px window: {bounds:?}"
            );
        }
    }
    futures::executor::block_on(runtime.shutdown()).unwrap();
}
