//! Transcribes recordings whose audio still waits while the app runs: on a backoff timer, and
//! straight away after sign-in, a plan refresh or a recording that ends.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use desktop_runtime::{RuntimeHandle, SessionId};
use futures::{StreamExt, channel::mpsc, future::Either};
use gpui::{App, Global};

use desktop_runtime::TranscriptionErrorKind;

use crate::meeting::{
    MeetingServices,
    config::ProviderServices,
    recovery::{self, Backoff},
};

/// Notes whose recording waits to be transcribed, whether signing in would let it go on, and
/// whether the last try could not reach the network.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Waiting {
    pub sessions: HashSet<SessionId>,
    /// Notes that failed `MAX_TRIES` times in a row, or for good, with the last error, left
    /// alone until the person retries.
    pub gave_up: HashMap<SessionId, Arc<str>>,
    pub sign_in: bool,
    /// Held for the note's wording, which waits on approval.
    #[cfg_attr(not(test), allow(dead_code))]
    pub offline: bool,
}

impl Global for Waiting {}

impl Waiting {
    fn after(sessions: HashSet<SessionId>, error: Option<&desktop_runtime::ServiceError>) -> Self {
        Self {
            sessions,
            gave_up: HashMap::new(),
            sign_in: error.is_some_and(needs_sign_in),
            offline: error.is_some_and(offline),
        }
    }

    /// The error a note that ran out of tries stopped on, for the transcript pane to show.
    pub(crate) fn gave_up_on(&self, session: &SessionId) -> Option<Arc<str>> {
        self.gave_up.get(session).cloned()
    }

    /// Hands a note its tries back, ahead of the pass the kick starts.
    fn retry(&mut self, session: &SessionId) -> bool {
        self.gave_up.remove(session).is_some()
    }

    /// `Some(sign_in)` while `session` waits to be transcribed.
    pub(crate) fn of(session: &SessionId, cx: &App) -> Option<bool> {
        cx.try_global::<Self>()
            .filter(|waiting| waiting.sessions.contains(session))
            .map(|waiting| waiting.sign_in)
    }
}

/// Whether signing in would let the recording go on: the service said so, or the app knew first.
fn needs_sign_in(error: &desktop_runtime::ServiceError) -> bool {
    match error.transcription_kind() {
        Some(kind) => kind == TranscriptionErrorKind::SignedOut,
        None => error.to_string().starts_with("Sign in"),
    }
}

/// Whether a failed pass could not reach the network at all. A transcription failure says so by
/// kind; anything else, such as reaching the account service first, by its transport's words.
fn offline(error: &desktop_runtime::ServiceError) -> bool {
    match error.transcription_kind() {
        Some(kind) => kind == TranscriptionErrorKind::Offline,
        None => offline_text(&error.to_string()),
    }
}

fn offline_text(error: &str) -> bool {
    const MARKERS: &[&str] = &[
        "error sending request",
        "dns error",
        "failed to lookup address",
        "connection refused",
        "network is unreachable",
        "timed out",
        "not connected to the internet",
    ];
    let error = error.to_lowercase();
    MARKERS.iter().any(|marker| error.contains(marker))
}

/// Failed passes in a row before a note's error is shown and it stops being retried on its own.
/// Five spans about 2.5 minutes of backoff (5 s doubling), past a passing outage, while a note
/// that fails for good stops costing an upload every 10 minutes.
const MAX_TRIES: u32 = 5;

/// Each waiting note's failed passes in a row. Offline passes don't count: nothing was sent.
#[derive(Default)]
struct Tries(HashMap<SessionId, (u32, Arc<str>)>);

impl Tries {
    fn record(&mut self, reports: &[recovery::InterruptedCapture]) {
        for report in reports {
            match &report.result {
                Ok(()) => {
                    self.0.remove(&report.session);
                }
                Err(error) if !offline(error) => {
                    let tries = self.0.entry(report.session.clone()).or_default();
                    // A format or length the service refuses won't change by trying again.
                    let hopeless = matches!(
                        error.transcription_kind(),
                        Some(
                            TranscriptionErrorKind::RejectedFormat
                                | TranscriptionErrorKind::TooLong
                        )
                    );
                    *tries = (
                        if hopeless { MAX_TRIES } else { tries.0 + 1 },
                        error.to_string().into(),
                    );
                }
                Err(_) => {}
            }
        }
    }

    /// The notes that ran out of tries, with their last error.
    fn gave_up(&self) -> HashMap<SessionId, Arc<str>> {
        self.0
            .iter()
            .filter(|(_, (tries, _))| *tries >= MAX_TRIES)
            .map(|(session, (_, error))| (session.clone(), error.clone()))
            .collect()
    }
}

struct Retry(mpsc::UnboundedSender<()>);

impl Global for Retry {}

/// The error a note stopped on after running out of tries, or None while it still retries.
// The transcript pane's "Transcription failed" screen reads this (wired by the lead at merge).
#[allow(dead_code)]
pub(crate) fn gave_up(session: &SessionId, cx: &App) -> Option<Arc<str>> {
    cx.try_global::<Waiting>()
        .and_then(|waiting| waiting.gave_up_on(session))
}

/// The person asked to transcribe a note that ran out of tries: clear its error at once and try
/// every waiting note again.
// Retranscribe on that screen calls this (wired by the lead at merge).
#[allow(dead_code)]
pub(crate) fn retry_now(session: &SessionId, cx: &mut App) {
    if let Some(mut waiting) = cx.try_global::<Waiting>().cloned()
        && waiting.retry(session)
    {
        cx.set_global(waiting);
        cx.refresh_windows();
    }
    kick(cx);
}

/// Tries again now, gives every note its tries back, and starts the backoff over. Retry and
/// Retranscribe come through here, so a note that ran out of tries is never stuck for good.
pub(crate) fn kick(cx: &App) {
    if let Some(retry) = cx.try_global::<Retry>() {
        let _ = retry.0.unbounded_send(());
    }
}

/// Starts retrying. Run it after startup recovery, which settles the same recordings first.
pub(crate) fn start(
    runtime: RuntimeHandle,
    services: MeetingServices,
    providers: ProviderServices,
    cx: &mut App,
) {
    let (sender, mut kicks) = mpsc::unbounded();
    cx.set_global(Retry(sender));
    cx.spawn(async move |cx| {
        let mut backoff = Backoff::default();
        let mut tries = Tries::default();
        loop {
            let skip: HashSet<SessionId> = tries.gave_up().into_keys().collect();
            let (work, vault, activities, resolver) = (
                runtime.clone(),
                services.vault.clone(),
                services.capture.activities.clone(),
                providers.recovery_resolver(),
            );
            let pass = match runtime.service(move |_| async move {
                recovery::retry_pending(&work, vault, activities, resolver, skip).await
            }) {
                Ok(reply) => reply.receive().await,
                Err(error) => Err(error),
            };
            let wait = match pass {
                Ok(pass) => {
                    let error = pass
                        .reports
                        .iter()
                        .find_map(|report| report.result.as_ref().err())
                        .cloned();
                    tries.record(&pass.reports);
                    let mut gave_up = tries.gave_up();
                    let mut sessions = pass.waiting;
                    sessions.retain(|session| !services.capture.is_active(session));
                    gave_up.retain(|session, _| sessions.contains(session));
                    sessions.retain(|session| !gave_up.contains_key(session));
                    let mut waiting = Waiting::after(sessions, error.as_ref());
                    waiting.gave_up = gave_up;
                    let idle = waiting.sessions.is_empty();
                    cx.update(|cx| {
                        for report in pass.reports.iter().filter(|report| report.result.is_ok()) {
                            super::toasts::dismiss(&super::recovery_toast_id(&report.session), cx);
                            // A sleep-ended recording whose transcript only lands now.
                            let uploads = crate::meeting::upload::Uploads::global(cx);
                            if uploads
                                .update(cx, |uploads, cx| uploads.retried(&report.session, cx))
                            {
                                crate::workspace::SummaryJobs::global(cx).update(cx, |jobs, cx| {
                                    jobs.claim_auto_summary(
                                        runtime.clone(),
                                        report.session.clone(),
                                        cx,
                                    )
                                });
                            }
                        }
                        if cx.try_global::<Waiting>() != Some(&waiting) {
                            cx.set_global(waiting);
                            cx.refresh_windows();
                        }
                    });
                    (!idle).then(|| backoff.after(error.as_ref()))
                }
                Err(desktop_runtime::ServiceError::Closed) => break,
                Err(error) => {
                    tracing::warn!(%error, "transcription retry failed");
                    Some(backoff.after(Some(&error)))
                }
            };
            let kicked = match wait {
                Some(wait) => {
                    let timer = cx.background_executor().timer(wait);
                    match futures::future::select(timer, kicks.next()).await {
                        Either::Left(_) => Some(false),
                        Either::Right((kick, _)) => kick.map(|()| true),
                    }
                }
                None => kicks.next().await.map(|()| true),
            };
            match kicked {
                None => break,
                Some(true) => {
                    backoff.reset();
                    tries = Tries::default();
                }
                Some(false) => {}
            }
            while kicks.try_recv().is_ok() {}
        }
    })
    .detach();
}

#[cfg(test)]
mod tests {
    use desktop_runtime::ServiceError;

    use super::*;

    #[test]
    fn a_connect_error_marks_waiting_offline() {
        let error = ServiceError::Failed(
            "error sending request for url (https://api.example.com/v1/transcriptions)".into(),
        );
        let waiting = Waiting::after(HashSet::new(), Some(&error));
        assert!(waiting.offline && !waiting.sign_in);
    }

    #[test]
    fn a_note_that_ran_out_of_tries_shows_its_error_until_retried() {
        let session = SessionId("s".into());
        let mut waiting = Waiting::default();
        waiting
            .gave_up
            .insert(session.clone(), "Transcription failed.".into());
        assert_eq!(
            waiting.gave_up_on(&session).as_deref(),
            Some("Transcription failed.")
        );
        assert!(waiting.retry(&session));
        assert_eq!(waiting.gave_up_on(&session), None);
        assert!(!waiting.retry(&session));
    }

    #[test]
    fn a_refused_format_or_length_gives_up_at_once() {
        let mut tries = Tries::default();
        let refused = ServiceError::Transcription {
            kind: TranscriptionErrorKind::RejectedFormat,
            message: "Send MP3 or WAV.".into(),
        };
        tries.record(&[report("s", Err(refused))]);
        assert_eq!(
            tries.gave_up().get(&SessionId("s".into())).map(|e| &**e),
            Some("Send MP3 or WAV.")
        );
    }

    #[test]
    fn a_typed_offline_or_sign_in_failure_marks_waiting_whatever_its_words() {
        let typed = |kind| ServiceError::Transcription {
            kind,
            message: "Something new".into(),
        };
        let offline = Waiting::after(
            HashSet::new(),
            Some(&typed(TranscriptionErrorKind::Offline)),
        );
        assert!(offline.offline && !offline.sign_in);
        let sign_in = Waiting::after(
            HashSet::new(),
            Some(&typed(TranscriptionErrorKind::SignedOut)),
        );
        assert!(sign_in.sign_in && !sign_in.offline);
        let mut tries = Tries::default();
        for _ in 0..10 {
            tries.record(&[report("s", Err(typed(TranscriptionErrorKind::Offline)))]);
        }
        assert!(tries.gave_up().is_empty());
    }

    fn report(session: &str, result: desktop_runtime::Result<()>) -> recovery::InterruptedCapture {
        recovery::InterruptedCapture {
            session: SessionId(session.into()),
            transcript: "".into(),
            title: "".into(),
            retained: true,
            result,
        }
    }

    #[test]
    fn a_note_gives_up_after_five_failures_in_a_row_and_not_before() {
        let mut tries = Tries::default();
        let failed = || report("s", Err(ServiceError::Failed("status: 500".into())));
        for _ in 0..MAX_TRIES - 1 {
            tries.record(&[failed()]);
        }
        assert!(tries.gave_up().is_empty());
        tries.record(&[failed()]);
        assert_eq!(
            tries
                .gave_up()
                .get(&SessionId("s".into()))
                .map(|e| &**e),
            Some("status: 500")
        );
    }

    #[test]
    fn offline_passes_dont_count_and_a_success_starts_over() {
        let mut tries = Tries::default();
        let offline = report(
            "s",
            Err(ServiceError::Failed("error sending request".into())),
        );
        for _ in 0..10 {
            tries.record(std::slice::from_ref(&offline));
        }
        assert!(tries.gave_up().is_empty());
        let failed = || report("s", Err(ServiceError::Failed("status: 500".into())));
        for _ in 0..MAX_TRIES - 1 {
            tries.record(&[failed()]);
        }
        tries.record(&[report("s", Ok(()))]);
        tries.record(&[failed()]);
        assert!(tries.gave_up().is_empty());
    }

    #[test]
    fn a_sign_in_error_is_not_offline() {
        let error = ServiceError::Failed("Sign in to transcribe this recording.".into());
        let waiting = Waiting::after(HashSet::new(), Some(&error));
        assert!(waiting.sign_in && !waiting.offline);
        assert!(!Waiting::after(HashSet::new(), None).offline);
    }
}
