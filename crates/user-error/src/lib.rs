//! Classification of failures that must not be emitted to error telemetry.
//!
//! This includes the end user's own account state (exhausted credits, expired
//! plans, bad API keys) and issue types that were already archived as solved.

// Keep in sync with packages/user-error/src/index.js.
const USER_ERROR_MARKERS: &[&str] = &[
    "billing_hard_limit_reached",
    "api key is invalid",
    "apikey is invalid",
    "credit balance is too low",
    "exceeded your current quota",
    "incorrect api key",
    "insufficient balance",
    "insufficient credits",
    "insufficient funds",
    "insufficient_quota",
    "invalid api key",
    "invalid apikey",
    "invalid x-api-key",
    "invalid_api_key",
    "not enough credits",
    "no quota",
    "payment required",
    "plans & billing",
    "plans and billing",
    "quota exceeded",
    "upgrade or purchase credits",
];

// Archived issue types. Local error logs stay; error reports should not reopen
// or bill for issues that were already solved.
const IGNORED_ERROR_MARKERS: &[&str] = &[
    "[runbatch]",
    "post-stop transcript repair failed",
    "[audio-retention]",
    "batch transcription failed",
    "connect_async_failed",
    "acquired connection, but time to acquire exceeded",
    "slow statement",
    "samples_dropped",
    "mic_samples_dropped",
    "zoom_mic_usage_check_failed",
    "couldn't find callback id",
    "[sessionpersister]",
    "update_check_failed",
    "failed to check for updates",
    "failed_to_check_for_updates",
    "listen_ws_connect_failed",
    "listener_retry_failed",
    "failed to fetch remote connection ids",
];

pub fn is_user_error_text(text: &str) -> bool {
    contains_marker(text, USER_ERROR_MARKERS)
}

pub fn is_ignored_error_text(text: &str) -> bool {
    contains_marker(text, IGNORED_ERROR_MARKERS)
}

fn contains_marker(text: &str, markers: &[&str]) -> bool {
    let text = text.to_lowercase();
    markers.iter().any(|marker| text.contains(marker))
}

#[cfg(test)]
mod tests {
    use super::*;

    const ANTHROPIC_CREDIT_ERROR: &str = "Your credit balance is too low to access the Anthropic API. Please go to Plans & Billing to upgrade or purchase credits.";

    #[test]
    fn detects_billing_and_credential_failures() {
        assert!(is_user_error_text(ANTHROPIC_CREDIT_ERROR));
        assert!(is_user_error_text(
            "{\"code\":\"insufficient_quota\",\"type\":\"invalid_request_error\"}"
        ));
        assert!(is_user_error_text("API key is invalid"));
        assert!(is_user_error_text("Invalid APIKEY"));
        assert!(!is_user_error_text("failed to open database"));
    }

    #[test]
    fn archived_operational_noise_is_ignored() {
        assert!(is_ignored_error_text(
            "[listener] post-stop transcript repair failed"
        ));
        assert!(is_ignored_error_text("batch transcription failed"));
        assert!(!is_user_error_text("batch transcription failed"));
    }
}
