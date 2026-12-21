//! The usage events Takeaway may send, and the properties each may carry. Anything not listed
//! is dropped before it leaves the device: an unknown event is not sent, an unknown property is
//! removed. Values still pass the content checks in `lib.rs`.
//!
//! Changing this list changes what users share, so it is pinned by a test and reviewed with the
//! owner's event list (notes: telemetry-event-list-2026-12-18.md).

/// Approved anonymous context the app carries on every event itself instead of on a PostHog
/// person profile. No account id, email or account dates.
pub const PERSON_FIELDS: &[&str] = &[
    "app_version",
    "app_shell",
    "platform",
    "os_version",
    "current_llm_model",
    "current_llm_provider",
    "current_stt_model",
    "current_stt_provider",
    "spoken_languages",
    "has_configured_ai",
    "is_signed_up",
    "plan",
    "trial",
];

/// Properties every event carries: build facts, the rotating session id, and the approved
/// anonymous person fields.
pub(crate) const COMMON: &[&str] = &[
    "$session_id",
    "surface",
    "analytics_schema_version",
    "app_identifier",
    "bundle_id",
    "git_hash",
    "os",
    "arch",
    "app_version",
    "app_shell",
    "platform",
    "os_version",
    "current_llm_model",
    "current_llm_provider",
    "current_stt_model",
    "current_stt_provider",
    "spoken_languages",
    "has_configured_ai",
    "is_signed_up",
    "plan",
    "trial",
];

/// Every event, with the properties beyond `COMMON` it may carry.
pub const EVENTS: &[(&str, &[&str])] = &[
    ("ai_provider_configured", &["provider", "type"]),
    ("app_crash", &["location"]),
    ("app_exit_requested", &[]),
    ("app_first_opened", &["first_open_marker"]),
    ("app_opened", &[]),
    ("app_started", &[]),
    ("auth_failed", &["entry_point", "failure_stage", "method"]),
    ("auth_started", &["entry_point", "method"]),
    ("chat_response_failed", &["failure_stage"]),
    (
        "cli_command_completed",
        &["command", "outcome", "duration_ms"],
    ),
    ("collapsed_confirm", &[]),
    ("collapsed_timeout", &[]),
    ("contact_created", &["entry_point", "has_email"]),
    (
        "dictation_completed",
        &[
            "delivery",
            "insert_ms",
            "refine_ms",
            "refined",
            "source",
            "stop_to_text_ms",
            "surface",
            "transcript_ms",
        ],
    ),
    (
        "dictionary_updated",
        &[
            "added_count",
            "edited_count",
            "operation",
            "removed_count",
            "term_count",
        ],
    ),
    ("dismiss", &[]),
    (
        "enhancement_failed",
        &["failure_stage", "is_auto", "llm_provider"],
    ),
    ("expanded_accept", &[]),
    ("file_uploaded", &["file_type", "token_count"]),
    ("footer_action", &[]),
    ("message_sent", &[]),
    ("note_created", &["has_event_id"]),
    ("note_edited", &["has_content"]),
    (
        "note_enhanced",
        &["is_auto", "llm_model", "llm_provider", "used_template"],
    ),
    (
        "notification_actioned",
        &["action", "option_index", "source_type"],
    ),
    ("notification_dismissed", &["source_type"]),
    (
        "notification_shown",
        &["has_options", "is_persistent", "source_type"],
    ),
    ("notification_timed_out", &["source_type"]),
    ("onboarding_completed", &[]),
    ("onboarding_login_skipped", &[]),
    ("onboarding_step_completed", &["step", "platform"]),
    ("onboarding_step_skipped", &["step", "platform"]),
    ("onboarding_step_viewed", &["step", "platform"]),
    (
        "operational_error",
        &["operation", "stage", "provider", "status_code"],
    ),
    ("option_selected", &[]),
    ("participant_assigned", &["assignment_scope", "word_count"]),
    ("paywall_viewed", &["entry_point", "feature"]),
    (
        "permission_requested",
        &["action", "entry_point", "permission", "previous_status"],
    ),
    (
        "permission_resolved",
        &["entry_point", "permission", "status"],
    ),
    ("recording_completed", &[]),
    ("recording_failed", &[]),
    ("recording_started", &["provider"]),
    (
        "search_performed",
        &[
            "entity_types",
            "entry_point",
            "filter_count",
            "latency_ms",
            "outcome",
            "result_count",
        ],
    ),
    (
        "search_result_opened",
        &["entry_point", "had_query", "result_type"],
    ),
    (
        "session_completed",
        &[
            "completion_reason",
            "duration_seconds",
            "transcription_requested",
        ],
    ),
    ("session_deleted", &["includes_recording"]),
    (
        "session_exported",
        &["format", "include_summary", "include_transcript"],
    ),
    ("session_start_failed", &["failure_stage"]),
    (
        "session_started",
        &["has_calendar_event", "stt_model", "stt_provider"],
    ),
    (
        "settings_changed",
        &[
            "autostart",
            "automatic_updates",
            "auto_join_scheduled_meetings",
            "auto_start_scheduled_meetings",
            "auto_stop_meetings",
            "floating_bar_enabled",
            "show_app_in_dock",
            "show_tray_icon",
            "notification_detect",
            "consent_auto_send_chat",
            "capture_meeting_chat",
            "capture_shared_screens",
        ],
    ),
    ("show_main_window", &[]),
    ("tab_opened", &["view"]),
    ("template_applied", &["entry_point"]),
    (
        "template_created",
        &["entry_point", "section_count", "target_count"],
    ),
    ("template_deleted", &["entry_point"]),
    ("transcription_completed", &["mode", "provider"]),
    (
        "transcription_failed",
        &["error_code", "failure_stage", "mode", "provider"],
    ),
    (
        "trial_payment_method_clicked",
        &["days_remaining", "reminder_threshold"],
    ),
    (
        "trial_payment_reminder_shown",
        &["days_remaining", "reminder_threshold"],
    ),
    ("upgrade_clicked", &["source"]),
    ("user_signed_out", &[]),
];

/// The properties `event` may carry, or `None` when the event is not on the list.
pub(crate) fn allowed(event: &str) -> Option<&'static [&'static str]> {
    EVENTS
        .iter()
        .find(|(name, _)| *name == event)
        .map(|(_, keys)| *keys)
}
