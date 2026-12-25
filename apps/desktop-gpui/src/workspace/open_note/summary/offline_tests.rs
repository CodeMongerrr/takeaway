use super::*;
use crate::{
    application::retry::Waiting,
    workspace::open_note::{TabMenu, theme},
};

const READY: ModelState = ModelState {
    configured: true,
    hosted: false,
    local: false,
};

/// Offline, a waiting note offers nothing that can't run: not Generate, the plan screen (an
/// account that can't load looks like no plan) or Regenerate. All of it returns with the network.
#[gpui::test]
fn a_note_waiting_offline_offers_no_generate_until_the_network_returns(
    cx: &mut gpui::TestAppContext,
) {
    cx.executor().allow_parking();
    let directory = tempfile::tempdir().unwrap();
    let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
        database: directory.path().join("library.sqlite"),
    })
    .unwrap();
    futures::executor::block_on(ready.receive()).unwrap();
    let created = runtime.create_note("Standup".into()).unwrap().receive();
    let session = futures::executor::block_on(created).unwrap().summary.id;
    cx.update(crate::ui::theme::UiFonts::init);
    let (note, cx) = cx.add_window_view(|window, cx| NoteView::new(runtime.clone(), window, cx));
    note.update(cx, |note, cx| note.open(session.clone(), cx));
    for _ in 0..12_000 {
        cx.run_until_parked();
        if note.read_with(cx, |note, _| note.session_id().is_some()) {
            break;
        }
        std::thread::sleep(Duration::from_millis(5));
    }

    let offers = |cx: &mut gpui::VisualTestContext, waiting: Waiting, model: ModelState| {
        note.update_in(cx, |note, window, cx| {
            cx.set_global(waiting);
            note.model = Some(model);
            let colors = theme(window);
            let screen = note.summary_state(None, false, "", colors, cx).is_some();
            let regenerate = note
                .tab_menu_items(&TabMenu::Summary("d".into()), cx)
                .into_iter()
                .any(|(label, disabled, _)| label == "Regenerate" && !disabled);
            (screen, regenerate)
        })
    };
    let offline = || {
        let mut waiting = Waiting::default();
        waiting.sessions = [session.clone()].into();
        waiting.offline = true;
        waiting
    };
    assert_eq!(offers(cx, offline(), READY), (false, false));
    let no_plan = ModelState {
        hosted: true,
        ..READY
    };
    assert_eq!(offers(cx, offline(), no_plan), (false, false));
    let started = note.update(cx, |note, cx| {
        cx.set_global(offline());
        note.model = Some(READY);
        note.generate_summary(None, None, cx);
        SummaryJobs::global(cx).read(cx).has_job(&session)
    });
    assert!(!started, "an open picker must not start a run offline");
    let on_device = ModelState {
        local: true,
        ..READY
    };
    assert_eq!(offers(cx, offline(), on_device), (false, true));
    assert_eq!(offers(cx, Waiting::default(), READY), (true, true));
    futures::executor::block_on(runtime.shutdown()).unwrap();
}
