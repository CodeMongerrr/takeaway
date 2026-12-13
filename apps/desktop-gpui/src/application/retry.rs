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

/// Notes whose recording waits to be transcribed, and whether signing in would let it go on.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Waiting {
    pub sessions: HashSet<SessionId>,
    pub sign_in: bool,
}

impl Global for Waiting {}

impl Waiting {
    /// `Some(sign_in)` while `session` waits to be transcribed.
    pub(crate) fn of(session: &SessionId, cx: &App) -> Option<bool> {
        cx.try_global::<Self>()
            .filter(|waiting| waiting.sessions.contains(session))
            .map(|waiting| waiting.sign_in)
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
                    let waiting = Waiting {
                        sign_in: error
                            .as_ref()
                            .is_some_and(|error| error.to_string().starts_with("Sign in")),
                        sessions,
                    };
                    let idle = waiting.sessions.is_empty();
                    cx.update(|cx| {
                        for report in pass.reports.iter().filter(|report| report.result.is_ok()) {
                            super::toasts::dismiss(&super::recovery_toast_id(&report.session), cx);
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
                Some(true) => backoff.reset(),
                Some(false) => {}
            }
            while kicks.try_recv().is_ok() {}
        }
    })
    .detach();
}
