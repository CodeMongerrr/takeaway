//! The app's end of hosted transcription. The whole path, top to bottom, is in
//! `listener2-core/src/batch/simple/hosted.rs`; this module turns what comes back into the app's
//! own typed error, which recovery and `application::retry` decide by, never by its words.

use desktop_runtime::ServiceError;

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
        Wire::BadRequest | Wire::Other => Kind::Other,
    };
    ServiceError::Transcription {
        kind,
        message: error.to_string().into(),
    }
}

#[cfg(test)]
mod tests {
    use desktop_runtime::TranscriptionErrorKind as Kind;

    use super::*;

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
}
