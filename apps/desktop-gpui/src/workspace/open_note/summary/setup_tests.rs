use super::*;
use crate::{application::retry::Waiting, workspace::open_note::theme};

/// A recording can wait because the hours ran out. The way to get more stays on screen.
#[gpui::test]
fn a_waiting_note_without_hours_still_shows_setup(cx: &mut gpui::TestAppContext) {
    cx.executor().allow_parking();
    cx.update(crate::ui::theme::UiFonts::init);
    let directory = tempfile::tempdir().unwrap();
    let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
        database: directory.path().join("library.sqlite"),
    })
    .unwrap();
    futures::executor::block_on(ready.receive()).unwrap();
    let open = runtime.create_note("Review".into()).unwrap().receive();
    let session = futures::executor::block_on(open).unwrap().summary.id;
    let (note, cx) = cx.add_window_view(|window, cx| NoteView::new(runtime.clone(), window, cx));
    note.update(cx, |note, cx| note.open(session.clone(), cx));
    for _ in 0..12_000 {
        cx.run_until_parked();
        if note.read_with(cx, |note, _| note.session_id().is_some()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    note.update_in(cx, |note, window, cx| {
        let mut waiting = Waiting::default();
        waiting.sessions = [session.clone()].into();
        cx.set_global(waiting);
        note.model = Some(ModelState {
            configured: true,
            hosted: true,
            local: false,
        });
        assert!(note.waiting_to_transcribe(cx).is_some(), "the note waits");
        let colors = theme(window);
        assert!(
            note.summary_state(None, false, "", colors, cx).is_some(),
            "no setup screen"
        );
    });
    futures::executor::block_on(runtime.shutdown()).unwrap();
}
