//! Transcribes recordings whose audio still waits while the app runs: on a backoff timer, and
//! straight away after sign-in, a plan refresh or a recording that ends.

use std::collections::HashSet;

use desktop_runtime::{RuntimeHandle, SessionId};
use futures::{StreamExt, channel::mpsc, future::Either};
use gpui::{App, Global};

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
    pub sign_in: bool,
    pub offline: bool,
}

impl Global for Waiting {}

impl Waiting {
    fn after(sessions: HashSet<SessionId>, error: Option<&desktop_runtime::ServiceError>) -> Self {
        let text = error.map(|error| error.to_string()).unwrap_or_default();
        Self {
            sessions,
            sign_in: text.starts_with("Sign in"),
            offline: offline(&text),
        }
    }

    /// `Some` while `session` waits to be transcribed.
    pub(crate) fn of<'a>(session: &SessionId, cx: &'a App) -> Option<&'a Self> {
        cx.try_global::<Self>()
            .filter(|waiting| waiting.sessions.contains(session))
    }

    /// What a waiting note says about why.
    pub(crate) fn note(&self) -> &'static str {
        if self.sign_in {
            "Waiting to transcribe. Sign in to start."
        } else if self.offline {
            "Waiting to transcribe. You're offline, so it starts when you're back online."
        } else {
            "Waiting to transcribe"
        }
    }
}

/// Whether a failed pass could not reach the network at all.
/// shortcut: reads the error text, as `sign_in` does; carry a typed transport error through
/// recovery if a wording ever goes missing here.
fn offline(error: &str) -> bool {
    const MARKERS: &[&str] = &[
        "error sending request",
        "dns error",
        "failed to lookup address",
        "connection refused",
        "network is unreachable",
        "not connected to the internet",
    ];
    let error = error.to_lowercase();
    MARKERS.iter().any(|marker| error.contains(marker))
}

/// Offline passes fail at once, so polling this often clears the offline note soon after the
/// network returns. shortcut: polls instead of a reachability signal; listen to one if the app
/// ever gains it.
const OFFLINE_POLL: std::time::Duration = std::time::Duration::from_secs(10);

/// The wait before the next pass: the backoff's, but never longer than a poll while offline.
fn next_wait(backoff: std::time::Duration, offline: bool) -> std::time::Duration {
    if offline {
        backoff.min(OFFLINE_POLL)
    } else {
        backoff
    }
}

struct Retry(mpsc::UnboundedSender<()>);

impl Global for Retry {}

/// Tries again now and starts the backoff over.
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
        loop {
            let (work, vault, activities, resolver) = (
                runtime.clone(),
                services.vault.clone(),
                services.capture.activities.clone(),
                providers.recovery_resolver(),
            );
            let pass = match runtime.service(move |_| async move {
                recovery::retry_pending(&work, vault, activities, resolver).await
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
                    let mut sessions = pass.waiting;
                    sessions.retain(|session| !services.capture.is_active(session));
                    let waiting = Waiting::after(sessions, error.as_ref());
                    let idle = waiting.sessions.is_empty();
                    let offline = waiting.offline;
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
                    (!idle).then(|| next_wait(backoff.after(error.as_ref()), offline))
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
                Some(true) => backoff.reset(),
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
        assert_eq!(
            waiting.note(),
            "Waiting to transcribe. You're offline, so it starts when you're back online."
        );
    }

    #[test]
    fn a_timeout_is_not_offline_and_offline_polls_soon() {
        let error = ServiceError::Failed("operation timed out".into());
        assert!(!Waiting::after(HashSet::new(), Some(&error)).offline);
        let long = std::time::Duration::from_secs(600);
        assert_eq!(next_wait(long, true), OFFLINE_POLL);
        assert_eq!(next_wait(long, false), long);
        let short = std::time::Duration::from_secs(5);
        assert_eq!(next_wait(short, true), short);
    }

    #[test]
    fn a_sign_in_error_is_not_offline() {
        let error = ServiceError::Failed("Sign in to transcribe this recording.".into());
        let waiting = Waiting::after(HashSet::new(), Some(&error));
        assert!(waiting.sign_in && !waiting.offline);
        assert_eq!(waiting.note(), "Waiting to transcribe. Sign in to start.");
        let plain = Waiting::after(HashSet::new(), None);
        assert!(!plain.offline);
        assert_eq!(plain.note(), "Waiting to transcribe");
    }
}
