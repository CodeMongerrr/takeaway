use crate::BatchErrorCode;

use serde::{Serialize, ser::Serializer};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, Clone, thiserror::Error)]
pub enum BatchFailure {
    #[error("Failed to start transcription (internal task error).")]
    AudioMetadataJoinFailed,
    #[error("{message}")]
    AudioMetadataReadFailed { message: String },
    #[error("{provider} does not support batch transcription")]
    BatchCapabilityUnsupported { provider: String },
    #[error("{provider} requires progressive batch mode")]
    DirectBatchUnsupported { provider: String },
    #[error("{provider} does not support progressive batch mode")]
    ProgressiveBatchUnsupported { provider: String },
    #[error("{message}")]
    DirectRequestFailed { provider: String, message: String },
    /// The provider answered with an error, of the kind the hosted contract gives it.
    #[error("{message}")]
    Rejected {
        provider: String,
        message: String,
        kind: speech_client::TranscriptionErrorKind,
    },
    #[error("{provider} transcription timed out after {timeout_seconds} seconds.")]
    DirectRequestTimedOut {
        provider: String,
        timeout_seconds: u64,
    },
    #[error("{message}")]
    ProgressiveActorSpawnFailed { provider: String, message: String },
    #[error("Progressive batch stream start cancelled unexpectedly.")]
    ProgressiveStartCancelled,
    #[error("Progressive batch stream stopped without reporting completion.")]
    ProgressiveStoppedWithoutCompletionSignal,
    #[error("Progressive batch stream finished without reporting status.")]
    ProgressiveFinishedWithoutStatus,
    #[error("{message}")]
    ProgressiveStartFailed { provider: String, message: String },
    #[error("{message}")]
    ProgressiveStreamError { provider: String, message: String },
    #[error("Timed out waiting for progressive batch stream response.")]
    ProgressiveStreamTimeout,
}

impl BatchFailure {
    pub fn code(&self) -> BatchErrorCode {
        match self {
            Self::AudioMetadataJoinFailed => BatchErrorCode::AudioMetadataJoinFailed,
            Self::AudioMetadataReadFailed { .. } => BatchErrorCode::AudioMetadataReadFailed,
            Self::BatchCapabilityUnsupported { .. } => BatchErrorCode::BatchCapabilityUnsupported,
            Self::DirectBatchUnsupported { .. } => BatchErrorCode::DirectBatchUnsupported,
            Self::ProgressiveBatchUnsupported { .. } => BatchErrorCode::ProgressiveBatchUnsupported,
            Self::DirectRequestFailed { .. } | Self::Rejected { .. } => {
                BatchErrorCode::DirectRequestFailed
            }
            Self::DirectRequestTimedOut { .. } => BatchErrorCode::TimedOut,
            Self::ProgressiveActorSpawnFailed { .. } => BatchErrorCode::ProgressiveActorSpawnFailed,
            Self::ProgressiveStartCancelled => BatchErrorCode::ProgressiveStartCancelled,
            Self::ProgressiveStoppedWithoutCompletionSignal => {
                BatchErrorCode::ProgressiveStoppedWithoutCompletionSignal
            }
            Self::ProgressiveFinishedWithoutStatus => {
                BatchErrorCode::ProgressiveFinishedWithoutStatus
            }
            Self::ProgressiveStartFailed { .. } => BatchErrorCode::ProgressiveStartFailed,
            Self::ProgressiveStreamError { .. } => BatchErrorCode::ProgressiveStreamError,
            Self::ProgressiveStreamTimeout => BatchErrorCode::ProgressiveStreamTimeout,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(transparent)]
    IoError(#[from] std::io::Error),
    #[error(transparent)]
    Batch(#[from] speech_client::Error),
    #[error(transparent)]
    SpawnError(#[from] ractor::SpawnErr),
    #[error("batch start failed: {0}")]
    BatchStartFailed(String),
    #[error("batch error: {0}")]
    BatchError(String),
    #[error(transparent)]
    BatchFailed(#[from] BatchFailure),
}

impl Error {
    /// What went wrong, for deciding whether to retry: the provider's answer as the hosted
    /// contract reads it, or `Other` for failures on this side.
    pub fn transcription_kind(&self) -> speech_client::TranscriptionErrorKind {
        match self {
            Self::BatchFailed(BatchFailure::Rejected { kind, .. }) => *kind,
            Self::Batch(error) => error.transcription_kind(),
            _ => speech_client::TranscriptionErrorKind::Other,
        }
    }
}

impl Serialize for Error {
    fn serialize<S>(&self, serializer: S) -> std::result::Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        serializer.serialize_str(self.to_string().as_ref())
    }
}

#[cfg(test)]
mod tests {
    use speech_client::TranscriptionErrorKind as Kind;

    use super::*;

    #[test]
    fn a_failed_request_keeps_the_kind_its_status_and_body_say() {
        let refused = speech_client::Error::UnexpectedStatus {
            status: reqwest_middleware::reqwest::StatusCode::PAYMENT_REQUIRED,
            body: r#"{"kind":"out_of_hours","message":"any words"}"#.into(),
        };
        assert_eq!(Error::Batch(refused).transcription_kind(), Kind::OutOfHours);
        let rejected = BatchFailure::Rejected {
            provider: "takeaway".into(),
            message: "words a person reads".into(),
            kind: Kind::RejectedFormat,
        };
        assert_eq!(rejected.to_string(), "words a person reads");
        assert_eq!(
            Error::from(rejected).transcription_kind(),
            Kind::RejectedFormat
        );
        assert_eq!(
            Error::BatchError("local".into()).transcription_kind(),
            Kind::Other
        );
    }
}
