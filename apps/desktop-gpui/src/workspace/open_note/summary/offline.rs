use super::*;

impl NoteView {
    /// Whether this note waits for the network that rewriting its notes needs too.
    pub(in crate::workspace::open_note) fn waits_offline(&self, cx: &gpui::App) -> bool {
        !self.model.is_some_and(|model| model.local)
            && self
                .session_id()
                .and_then(|session| crate::application::retry::Waiting::of(session, cx))
                .is_some_and(|waiting| waiting.offline)
    }
}
