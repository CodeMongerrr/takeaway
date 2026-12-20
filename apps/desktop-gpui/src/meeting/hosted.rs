//! The app's end of hosted transcription. The whole path, top to bottom, is in
//! `listener2-core/src/batch/simple/hosted.rs`; this module turns what comes back into the app's
//! own typed error, which recovery and `application::retry` decide by, never by its words.

use desktop_runtime::ServiceError;

/// Where a hosted run gets a fresh access token: the selected provider's connection, asked again.
/// Tokens live minutes; a long run's segments and checks ask this rather than reuse the first.
pub(crate) fn fresh_tokens(
    services: super::config::ProviderServices,
) -> takeaway_listener2_core::TokenSource {
    std::sync::Arc::new(move |refused: Option<String>| {
        let services = services.clone();
        refuse(refused);
        Box::pin(async move {
            let request = crate::dictation::transcribe::Request {
                preferences: super::config::preferences(&services.runtime).await.ok()?,
            };
            crate::dictation::transcribe::target(&services, &request)
                .await
                .ok()
                // Never a key the person chose for another provider: that one goes only there.
                .and_then(|target| takeaway_token(&target.provider, target.api_key))
        })
    })
}

/// The access token the hosted server just refused. The app's cloud resolver takes it on its next
/// ask and has the account renew the session for it, instead of handing back a cached token that
/// is still in date (a key-list stall or clock skew on the server).
// shortcut: one cell for the process, since the token sources reach the account only through the
// cloud resolver; carry it through CloudResolver if more than one account is ever signed in.
static REFUSED: std::sync::Mutex<Option<String>> = std::sync::Mutex::new(None);

pub(crate) fn refuse(token: Option<String>) {
    if let Some(token) = token
        && let Ok(mut refused) = REFUSED.lock()
    {
        *refused = Some(token);
    }
}

/// The token to renew past, once.
pub(crate) fn take_refused() -> Option<String> {
    REFUSED.lock().ok().and_then(|mut refused| refused.take())
}

/// A transcription failure, typed by the hosted contract's kind, so what happens next never
/// depends on the words a person reads.
pub(crate) fn transcription_failure(error: takeaway_listener2_core::Error) -> ServiceError {
    use desktop_runtime::TranscriptionErrorKind as Kind;
    use speech_client::TranscriptionErrorKind as Wire;
    let kind = match error.transcription_kind() {
        Wire::SignedOut => Kind::SignedOut,
        Wire::OutOfHours => Kind::OutOfHours,
        Wire::Paused => Kind::Paused,
        Wire::Offline => Kind::Offline,
        Wire::RejectedFormat => Kind::RejectedFormat,
        Wire::TooLong => Kind::TooLong,
        Wire::ProviderDown => Kind::ProviderDown,
        Wire::RateLimited => Kind::RateLimited,
        Wire::NoRoute => Kind::NoRoute,
        Wire::BadRequest => Kind::BadRequest,
        Wire::Other => Kind::Other,
    };
    ServiceError::Transcription {
        kind,
        message: error.to_string().into(),
    }
}

/// The token a hosted segment may ask again for: only Takeaway's own. If the person switched to
/// their own provider mid-run, its key must never go to Takeaway's servers; the run keeps the
/// token it started with instead.
pub(crate) fn takeaway_token(
    provider: &takeaway_listener2_core::BatchProvider,
    api_key: String,
) -> Option<String> {
    matches!(provider, takeaway_listener2_core::BatchProvider::Takeaway).then_some(api_key)
}

#[cfg(test)]
mod tests {
    use desktop_runtime::TranscriptionErrorKind as Kind;

    use super::*;

    #[test]
    fn only_a_takeaway_token_is_handed_to_a_hosted_run() {
        use takeaway_listener2_core::BatchProvider;
        assert_eq!(
            takeaway_token(&BatchProvider::Takeaway, "tk".into()).as_deref(),
            Some("tk")
        );
        // Switched to their own key mid-run: that key never reaches Takeaway.
        assert_eq!(
            takeaway_token(&BatchProvider::Deepgram, "dg-secret".into()),
            None
        );
    }

    #[test]
    fn a_refused_piece_keeps_its_kind_and_its_words() {
        let refused =
            takeaway_listener2_core::Error::from(takeaway_listener2_core::BatchFailure::Rejected {
                provider: "takeaway".into(),
                message: "No hours left.".into(),
                kind: speech_client::TranscriptionErrorKind::OutOfHours,
            });
        let error = transcription_failure(refused);
        assert_eq!(error.transcription_kind(), Some(Kind::OutOfHours));
        assert_eq!(error.to_string(), "No hours left.");
    }

    #[test]
    fn a_provider_outage_reaches_the_app_as_busy_never_a_failed_try() {
        for wire in [
            speech_client::TranscriptionErrorKind::ProviderDown,
            speech_client::TranscriptionErrorKind::RateLimited,
        ] {
            let down = takeaway_listener2_core::Error::from(
                takeaway_listener2_core::BatchFailure::Rejected {
                    provider: "takeaway".into(),
                    message: "busy, try again shortly".into(),
                    kind: wire,
                },
            );
            let kind = transcription_failure(down).transcription_kind();
            // The two kinds application::retry waits out by time (BUSY_FOR), not by tries.
            assert!(
                matches!(kind, Some(Kind::ProviderDown | Kind::RateLimited)),
                "{wire:?} became {kind:?}"
            );
        }
    }
}
