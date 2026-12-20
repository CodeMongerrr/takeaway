//! "Stop when meeting ends". When an app that triggered the
//! recording releases the microphone, the stop is confirmed five seconds later against the
//! current microphone users and the meeting window; ambiguous cases ask "Did your meeting
//! end?" and stop after a 30-second countdown. With prompts off, a native app's call stops
//! without asking.

use std::{collections::HashMap, time::Duration};

use desktop_runtime::SessionId;
use takeaway_notification_interface::{Notification, NotificationActionVariant, NotificationIcon};

use super::apps::{Inspection, MeetingPlatform, MicApp, is_browser, is_meeting_capable};

pub const CONFIRM_DELAY: Duration = Duration::from_secs(5);
pub const ACCESSIBILITY_TIMEOUT: Duration = Duration::from_secs(10);
/// With nobody to ask, rechecks back off to this so an unclear browser window isn't walked
/// every few seconds for hours.
const RECHECK_MAX: Duration = Duration::from_secs(120);

/// The wait before the next recheck: steady while a prompt can be shown, doubling otherwise.
pub fn next_recheck(delay: Duration, can_ask: bool) -> Duration {
    if can_ask {
        CONFIRM_DELAY
    } else {
        (delay * 2).min(RECHECK_MAX)
    }
}

/// Whether a trigger holds the microphone again. Detection is cooling down or off at this
/// point, so its event never arrives; the countdown checks before it stops.
pub fn call_resumed(triggers: &[String], mic: &[MicApp]) -> bool {
    mic.iter().any(|app| triggers.contains(&app.id))
}
pub const PROMPT_SECONDS: u64 = 30;
pub const PROMPT_PREFIX: &str = "auto-stop-ended:";
const PROMPT_SEPARATOR: &str = ":prompt:";

/// KakaoTalk keeps reporting the microphone after a call, so it never confirms a stop alone.
const UNRELIABLE_APP_IDS: &[&str] = &["com.kakao.KakaoTalkMac"];

/// The stop candidates: the triggers that went quiet, else every trigger.
pub fn candidates(triggers: &[String], stopped: &[MicApp]) -> Vec<String> {
    let quiet: Vec<&String> = triggers
        .iter()
        .filter(|id| stopped.iter().any(|app| &app.id == *id))
        .collect();
    let chosen: Vec<&String> = if quiet.is_empty() {
        triggers.iter().collect()
    } else {
        quiet
    };
    chosen
        .into_iter()
        .filter(|id| !UNRELIABLE_APP_IDS.contains(&id.as_str()))
        .cloned()
        .collect()
}

/// A recording started by hand has no triggers; a meeting app that held the microphone when
/// it started and just went quiet stands in, so a call joined before pressing Record still
/// ends the recording. A call taken later during an in-person recording never does.
pub fn adopt_quiet_meeting_apps(
    triggers: &[String],
    held_at_start: &[String],
    stopped: &[MicApp],
) -> Vec<String> {
    if !triggers.is_empty() {
        return Vec::new();
    }
    stopped
        .iter()
        .filter(|app| is_meeting_capable(app) && held_at_start.contains(&app.id))
        .map(|app| app.id.clone())
        .collect()
}

/// The apps to check for activity: candidates plus unreliable triggers.
fn active_check(triggers: &[String], candidates: &[String]) -> Vec<String> {
    let mut ids = candidates.to_vec();
    for id in triggers {
        if UNRELIABLE_APP_IDS.contains(&id.as_str()) && !ids.contains(id) {
            ids.push(id.clone());
        }
    }
    ids
}

/// The apps still on the call: the app that went quiet is not always the one
/// carrying the call. When a meeting app went quiet, only another trigger counts, so an
/// unrelated browser tab cannot keep a finished call recording.
fn still_on_call(triggers: &[String], quiet: &[MicApp], mic: &[MicApp]) -> Vec<MicApp> {
    let meeting_app_went_quiet = quiet.iter().any(is_meeting_capable);
    mic.iter()
        .filter(|app| {
            !quiet.iter().any(|quiet| quiet.id == app.id)
                && is_meeting_capable(app)
                && (!meeting_app_went_quiet || triggers.contains(&app.id))
        })
        .cloned()
        .collect()
}

/// Whether an inspection shows an active meeting for one of `app_ids`.
pub fn shows_active_meeting(inspections: &[Inspection], app_ids: &[String]) -> bool {
    inspections.iter().any(|inspection| {
        app_ids.contains(&inspection.app.id)
            && inspection.active_call
            && certain(inspection)
            && inspection.platform != MeetingPlatform::Unknown
            && inspection
                .window_title
                .as_deref()
                .is_some_and(|title| !title.trim().is_empty())
    })
}

/// The window was read with accessibility and nothing about it was ambiguous.
fn certain(inspection: &Inspection) -> bool {
    inspection.accessibility_trusted
        && !inspection.warnings.iter().any(|warning| {
            let warning = warning.to_lowercase();
            warning.contains("ambiguous")
                || warning.contains("incomplete")
                || warning.contains("no uniquely validated")
        })
}

/// Whether an inspection reads a meeting app's window with certainty and finds no call.
fn shows_ended_meeting(inspections: &[Inspection], app_ids: &[String]) -> bool {
    inspections.iter().any(|inspection| {
        app_ids.contains(&inspection.app.id) && !inspection.active_call && certain(inspection)
    })
}

/// A scheduled confirmation of an auto-stop.
#[derive(Clone, Debug, PartialEq)]
pub struct Pending {
    pub session: SessionId,
    pub candidates: Vec<String>,
    pub stopped: Vec<MicApp>,
    /// No trigger app itself went quiet, so only a microphone snapshot can confirm.
    pub require_mic_snapshot: bool,
}

/// After the microphone snapshot.
#[derive(Clone, Debug, PartialEq)]
pub enum MicCheck {
    /// A candidate still uses the microphone: keep recording.
    StillActive,
    /// Other meeting apps carry the call: track them as triggers and keep recording.
    OnCall(Vec<MicApp>),
    /// Without a snapshot the stop cannot be confirmed.
    Unconfirmed,
    /// Ask the meeting window.
    Inspect,
}

impl Pending {
    /// Handles a stopped microphone: returns the pending confirmation, if any.
    pub fn after_stop(
        session: SessionId,
        triggers: &[String],
        stopped: &[MicApp],
        current: Option<&Pending>,
    ) -> Option<Self> {
        let candidates = candidates(triggers, stopped);
        if candidates.is_empty() {
            return None;
        }
        let require_mic_snapshot = !triggers
            .iter()
            .any(|id| stopped.iter().any(|app| &app.id == id));
        // A weaker stop must not replace one that a trigger itself reported.
        if current.is_some_and(|pending| !pending.require_mic_snapshot) && require_mic_snapshot {
            return None;
        }
        Some(Self {
            session,
            candidates,
            stopped: stopped.to_vec(),
            require_mic_snapshot,
        })
    }

    fn active_check(&self, triggers: &[String]) -> Vec<String> {
        active_check(triggers, &self.candidates)
    }

    pub fn check_mic(&self, triggers: &[String], mic: Result<&[MicApp], ()>) -> MicCheck {
        let active_check = self.active_check(triggers);
        match mic {
            Ok(mic) => {
                if mic.iter().any(|app| active_check.contains(&app.id)) {
                    return MicCheck::StillActive;
                }
                // Every app in the stop event went quiet, including meeting apps that never
                // became triggers.
                let mut quiet = self.stopped.clone();
                for id in &self.candidates {
                    if !quiet.iter().any(|app| &app.id == id) {
                        quiet.push(MicApp::new(id.clone(), ""));
                    }
                }
                let on_call = still_on_call(triggers, &quiet, mic);
                if on_call.is_empty() {
                    MicCheck::Inspect
                } else {
                    MicCheck::OnCall(on_call)
                }
            }
            Err(()) => {
                let unreliable = active_check.len() > self.candidates.len();
                if self.require_mic_snapshot || unreliable {
                    MicCheck::Unconfirmed
                } else {
                    MicCheck::Inspect
                }
            }
        }
    }

    /// After the accessibility inspection (`None` when it failed or timed out). `can_ask` is
    /// false when recording prompts are off; then an unclear native-app window stops anyway,
    /// since an unshown prompt would leave the room recording, and anything else rechecks.
    pub fn decide(
        &self,
        triggers: &[String],
        inspections: Option<&[Inspection]>,
        can_ask: bool,
    ) -> Verdict {
        match inspections {
            Some(inspections)
                if shows_active_meeting(inspections, &self.active_check(triggers)) =>
            {
                Verdict::Recheck
            }
            // A browser tab closing does not prove the call ended, and neither does a window
            // Takeaway couldn't read with certainty, so those ask first.
            Some(inspections)
                if !self.candidates.iter().any(|id| is_browser(id))
                    && (!can_ask || shows_ended_meeting(inspections, &self.candidates)) =>
            {
                Verdict::Stop
            }
            // With nobody to ask, a browser call stops only on a window that clearly shows it
            // ended; otherwise keep checking, since an unshown prompt would record forever.
            Some(inspections) if !can_ask && shows_ended_meeting(inspections, &self.candidates) => {
                Verdict::Stop
            }
            _ if !can_ask => Verdict::Recheck,
            _ => Verdict::Prompt,
        }
    }

    /// The app the prompt shows.
    fn primary_app(&self) -> Option<&MicApp> {
        let stopped_candidate = |app: &&MicApp| self.candidates.contains(&app.id);
        self.stopped
            .iter()
            .filter(stopped_candidate)
            .find(|app| is_browser(&app.id))
            .or_else(|| self.stopped.iter().find(stopped_candidate))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The meeting window still shows a call: confirm again after the delay.
    Recheck,
    Prompt,
    Stop,
}

/// One live "Did your meeting end?" key per session; a new trigger or a new recording
/// invalidates it, so a late countdown cannot stop the wrong capture.
#[derive(Default)]
pub struct Prompts {
    active: HashMap<SessionId, String>,
}

impl Prompts {
    pub fn key(&mut self, session: &SessionId) -> String {
        if let Some(key) = self.active.get(session) {
            return key.clone();
        }
        let key = format!(
            "{PROMPT_PREFIX}{}{PROMPT_SEPARATOR}{}",
            session.0,
            uuid::Uuid::new_v4()
        );
        self.active.insert(session.clone(), key.clone());
        key
    }

    /// Forgets the session's prompt and returns its key, so the banner can be taken down.
    pub fn cancel(&mut self, session: &SessionId) -> Option<String> {
        self.active.remove(session)
    }

    pub fn is_active(&self, key: &str) -> bool {
        parse(key).is_some_and(|session| self.active.get(&session).map(String::as_str) == Some(key))
    }

    /// The session to stop, consuming the key, when an active prompt is answered.
    pub fn consume(&mut self, key: &str) -> Option<SessionId> {
        let session = parse(key)?;
        if self.active.get(&session).map(String::as_str) != Some(key) {
            return None;
        }
        self.active.remove(&session);
        Some(session)
    }
}

/// Cancels the session's prompt and takes its banner down, so a countdown never runs on
/// after the call came back or the recording moved on.
pub fn withdraw(prompts: &mut Prompts, session: &SessionId, cx: &mut gpui::App) {
    if let Some(key) = prompts.cancel(session)
        && let Some(notices) = super::notices(cx)
    {
        notices.dismiss(&key, cx);
    }
}

/// The session in a prompt key, if the key is one.
pub fn parse(key: &str) -> Option<SessionId> {
    let value = key.strip_prefix(PROMPT_PREFIX)?;
    let session = value
        .rfind(PROMPT_SEPARATOR)
        .map_or(value, |index| &value[..index]);
    (!session.is_empty()).then(|| SessionId(session.into()))
}

pub fn prompt(key: String, pending: &Pending) -> Notification {
    let mut notification = Notification::builder()
        .key(key)
        .title("Did your meeting end?")
        .message(format!(
            "Takeaway will stop listening in {PROMPT_SECONDS} seconds."
        ))
        .timeout(Duration::from_secs(PROMPT_SECONDS))
        .action_label("Stop")
        .action_variant(NotificationActionVariant::Destructive);
    if let Some(app) = pending
        .primary_app()
        .filter(|app| !app.id.is_empty() && !app.id.starts_with("pid:"))
    {
        notification = notification.icon(if app.id.starts_with('/') || app.id.starts_with("~/") {
            NotificationIcon::Path {
                path: app.id.clone(),
            }
        } else {
            NotificationIcon::BundleId {
                bundle_id: app.id.clone(),
            }
        });
    }
    notification.build()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meeting::schedule::apps::{MeetingApp, MeetingSurface};

    fn session() -> SessionId {
        SessionId("s-1".into())
    }

    fn zoom() -> MicApp {
        MicApp::new("us.zoom.xos", "zoom.us")
    }

    fn chrome() -> MicApp {
        MicApp::new("com.google.Chrome", "Google Chrome")
    }

    fn inspection(app: &MicApp, active: bool) -> Inspection {
        Inspection {
            active_call: active,
            app: MeetingApp {
                id: app.id.clone(),
                name: app.name.clone(),
            },
            pid: 1,
            platform: MeetingPlatform::Zoom,
            surface: MeetingSurface::Native,
            accessibility_trusted: true,
            window_title: Some("Zoom Meeting".into()),
            remote_screen_share: false,
            warnings: vec![],
        }
    }

    #[test]
    fn a_quiet_meeting_app_stops_when_its_window_shows_no_call() {
        let triggers = vec![zoom().id];
        let pending = Pending::after_stop(session(), &triggers, &[zoom()], None).unwrap();
        assert!(!pending.require_mic_snapshot);
        assert_eq!(pending.check_mic(&triggers, Ok(&[])), MicCheck::Inspect);
        assert_eq!(
            pending.decide(&triggers, Some(&[inspection(&zoom(), false)]), true),
            Verdict::Stop
        );
        assert_eq!(
            pending.decide(&triggers, Some(&[inspection(&zoom(), true)]), true),
            Verdict::Recheck
        );
        assert_eq!(pending.decide(&triggers, None, true), Verdict::Prompt);
        // Unsure readings ask instead: no window, no accessibility, or an ambiguous one.
        assert_eq!(pending.decide(&triggers, Some(&[]), true), Verdict::Prompt);
        let mut untrusted = inspection(&zoom(), false);
        untrusted.accessibility_trusted = false;
        assert_eq!(
            pending.decide(&triggers, Some(&[untrusted.clone()]), true),
            Verdict::Prompt
        );
        let mut ambiguous = inspection(&zoom(), false);
        ambiguous.warnings = vec!["Ambiguous meeting window".into()];
        assert_eq!(
            pending.decide(&triggers, Some(&[ambiguous]), true),
            Verdict::Prompt
        );
        // With recording prompts off nobody can be asked, so an unclear window still stops.
        assert_eq!(pending.decide(&triggers, Some(&[]), false), Verdict::Stop);
        assert_eq!(
            pending.decide(&triggers, Some(&[untrusted]), false),
            Verdict::Stop
        );
    }

    #[test]
    fn browsers_and_ongoing_calls_never_stop_without_asking() {
        let triggers = vec![chrome().id, zoom().id];
        let pending = Pending::after_stop(session(), &triggers, &[chrome()], None).unwrap();
        assert_eq!(
            pending.check_mic(&triggers, Ok(&[zoom()])),
            MicCheck::OnCall(vec![zoom()])
        );
        assert_eq!(
            pending.check_mic(&triggers, Ok(&[chrome()])),
            MicCheck::StillActive
        );
        assert_eq!(pending.decide(&triggers, Some(&[]), true), Verdict::Prompt);
        // With prompts off an unclear browser window keeps checking, never asks into the void.
        assert_eq!(
            pending.decide(&triggers, Some(&[]), false),
            Verdict::Recheck
        );
        assert_eq!(pending.decide(&triggers, None, false), Verdict::Recheck);
        assert_eq!(
            pending.decide(&triggers, Some(&[inspection(&chrome(), false)]), false),
            Verdict::Stop
        );
        let weaker = Pending::after_stop(
            session(),
            &triggers,
            &[MicApp::new("x", "X")],
            Some(&pending),
        );
        assert_eq!(weaker, None);
    }

    #[test]
    fn a_prompt_stops_only_its_own_session_once() {
        let mut prompts = Prompts::default();
        let key = prompts.key(&session());
        assert_eq!(prompts.key(&session()), key);
        assert_eq!(parse(&key), Some(session()));
        assert_eq!(prompts.consume(&key), Some(session()));
        assert_eq!(prompts.consume(&key), None);
        let stale = prompts.key(&session());
        assert_eq!(prompts.cancel(&session()), Some(stale.clone()));
        assert_eq!(prompts.cancel(&session()), None);
        assert!(!prompts.is_active(&stale));
        assert_eq!(parse("meeting-detected:1"), None);
    }

    #[test]
    fn a_manual_recording_arms_auto_stop_from_a_quiet_browser() {
        // Joined Meet in Chrome, then pressed Record: nothing ever became a trigger.
        let adopted = adopt_quiet_meeting_apps(&[], &[chrome().id], &[chrome()]);
        assert_eq!(adopted, vec![chrome().id]);
        assert_eq!(Pending::after_stop(session(), &[], &[chrome()], None), None);
        let pending = Pending::after_stop(session(), &adopted, &[chrome()], None).unwrap();
        assert_eq!(pending.check_mic(&adopted, Ok(&[])), MicCheck::Inspect);
        assert_eq!(pending.decide(&adopted, Some(&[]), true), Verdict::Prompt);
        // Real triggers are never replaced.
        assert!(adopt_quiet_meeting_apps(&[zoom().id], &[chrome().id], &[chrome()]).is_empty());
    }

    #[test]
    fn a_side_call_during_an_in_person_recording_is_not_adopted() {
        // Only Takeaway held the mic when Record was pressed; Zoom and Chrome came later.
        let at_start = vec!["com.takeaway.app".to_owned()];
        assert!(adopt_quiet_meeting_apps(&[], &at_start, &[zoom(), chrome()]).is_empty());
    }

    #[test]
    fn the_countdown_spares_a_call_that_took_the_mic_back() {
        let triggers = vec![zoom().id];
        assert!(call_resumed(&triggers, &[zoom()]));
        assert!(!call_resumed(&triggers, &[chrome()]));
        assert!(!call_resumed(&triggers, &[]));
    }

    #[test]
    fn unasked_rechecks_back_off() {
        assert_eq!(next_recheck(CONFIRM_DELAY, true), CONFIRM_DELAY);
        assert_eq!(next_recheck(CONFIRM_DELAY, false), CONFIRM_DELAY * 2);
        assert_eq!(next_recheck(Duration::from_secs(100), false), RECHECK_MAX);
    }

    #[test]
    fn a_quiet_non_meeting_app_never_becomes_a_trigger() {
        let memos = MicApp::new("com.apple.VoiceMemos", "Voice Memos");
        assert!(
            adopt_quiet_meeting_apps(
                &[],
                std::slice::from_ref(&memos.id),
                std::slice::from_ref(&memos)
            )
            .is_empty()
        );
    }

    #[gpui::test]
    fn withdrawing_a_prompt_takes_its_banner_down(cx: &mut gpui::TestAppContext) {
        use std::sync::{Arc, Mutex};

        #[derive(Default)]
        struct Recorder(Mutex<Vec<String>>);
        impl super::super::Notices for Recorder {
            fn trigger_apps(&self, _: &gpui::App) -> Vec<String> {
                Vec::new()
            }
            fn show(&self, _: Notification, _: &mut gpui::App) -> desktop_runtime::Result<bool> {
                Ok(true)
            }
            fn dismiss(&self, key: &str, _: &mut gpui::App) {
                self.0.lock().unwrap().push(key.to_owned());
            }
        }

        let recorder = Arc::new(Recorder::default());
        cx.update(|cx| {
            cx.set_global(super::super::InstalledNotices(recorder.clone()));
            let mut prompts = Prompts::default();
            let key = prompts.key(&session());
            withdraw(&mut prompts, &session(), cx);
            // A second withdraw has no banner left to dismiss.
            withdraw(&mut prompts, &session(), cx);
            assert_eq!(*recorder.0.lock().unwrap(), vec![key]);
        });
    }
}
