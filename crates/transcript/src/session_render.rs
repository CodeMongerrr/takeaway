//! A recording's transcript as the app shows it: whose microphone it was, and who is "You".

use std::collections::HashMap;

use serde_json::Value;

use crate::{
    ChannelProfile, ProvisionalSpeakerLabel, RenderTranscriptHuman, RenderTranscriptInput,
    RenderTranscriptRequest, RenderedTranscriptSegment, SpeakerContext, SpeakerResolutionReason,
};

pub const SELF_HUMAN_ID_SETTING_KEY: &str = "self_human_id";
pub const DEFAULT_SELF_LABEL: &str = "You";

pub fn parse_self_human_id(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return None;
    }
    match serde_json::from_str::<Value>(trimmed) {
        Ok(Value::String(id)) => {
            let id = id.trim();
            (!id.is_empty()).then(|| id.to_owned())
        }
        Ok(_) => None,
        Err(_) => Some(trimmed.to_owned()),
    }
}

pub fn parse_speaker_context(metadata_json: Option<&str>) -> Option<SpeakerContext> {
    let metadata = metadata_json.filter(|raw| !raw.trim().is_empty())?;
    let value = serde_json::from_str::<Value>(metadata).ok()?;
    let context = SpeakerContext::from_stored_value(value.get("speaker_context")?);
    (!context.is_empty()).then_some(context)
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum TranscriptSelfOverride {
    /// Inherit the current profile/session `"This is me"` identity.
    #[default]
    Inherit,
    /// Explicitly unnamed microphone speaker (`"You"`), overriding any local `"This is me"`.
    Anonymous,
    /// Explicit per-transcript microphone speaker contact id.
    Human(String),
}

pub fn parse_metadata_self_override(metadata_json: Option<&str>) -> TranscriptSelfOverride {
    let Some(metadata) = metadata_json.filter(|raw| !raw.trim().is_empty()) else {
        return TranscriptSelfOverride::Inherit;
    };
    let Ok(Value::Object(object)) = serde_json::from_str::<Value>(metadata) else {
        return TranscriptSelfOverride::Inherit;
    };
    match object.get(SELF_HUMAN_ID_SETTING_KEY) {
        None => TranscriptSelfOverride::Inherit,
        Some(Value::Null) => TranscriptSelfOverride::Anonymous,
        Some(Value::String(id)) => {
            let trimmed = id.trim();
            if trimmed.is_empty() {
                TranscriptSelfOverride::Anonymous
            } else {
                TranscriptSelfOverride::Human(trimmed.to_owned())
            }
        }
        Some(_) => TranscriptSelfOverride::Inherit,
    }
}

pub fn is_imported_source(source: Option<&str>) -> bool {
    matches!(source, Some("import" | "subtitle_import"))
}

#[derive(Clone, Debug)]
pub struct RenderTranscriptEntry {
    pub input: RenderTranscriptInput,
    /// Per-transcript microphone identity override (e.g., from a canonical import).
    /// `Inherit` resolves using the session/profile default `self_human_id`; `Anonymous` keeps
    /// the speaker unnamed (`"You"`) regardless of the local `"This is me"` setting.
    pub self_human_id: TranscriptSelfOverride,
    /// Whether unassigned `DirectMic` turns in this transcript default to self when capture
    /// `speaker_context` has no intervals (`false` for external subtitle/text imports).
    pub default_direct_mic_self: bool,
}

fn renumber_unknown_speakers(segments: &mut [RenderedTranscriptSegment]) {
    let mut unknown = HashMap::new();
    for segment in segments {
        if segment.key.speaker_human_id.is_none() && segment.provisional_speaker.is_none() {
            let next = unknown.len() + 1;
            let number = unknown
                .entry((segment.key.channel, segment.key.speaker_index))
                .or_insert(next);
            segment.speaker_label = format!("Speaker {number}");
        }
    }
}

fn format_unnamed_explicit_self_assignments(
    segments: &mut [RenderedTranscriptSegment],
    unnamed_self_id: Option<&str>,
) {
    let Some(self_id) = unnamed_self_id else {
        return;
    };
    for segment in segments {
        if segment.key.speaker_human_id.as_deref() == Some(self_id)
            && segment.speaker_label == self_id
        {
            segment.speaker_label = DEFAULT_SELF_LABEL.to_owned();
        }
    }
}

fn render_group_segments(
    mut request: RenderTranscriptRequest,
    default_direct_mic_self: bool,
    explicit_self_human_id: Option<&str>,
) -> (Vec<RenderedTranscriptSegment>, bool) {
    let unnamed_explicit_self_id = explicit_self_human_id
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .filter(|id| {
            request
                .humans
                .iter()
                .find(|human| human.human_id == *id)
                .is_none_or(|human| human.name.trim().is_empty())
        })
        .map(str::to_owned);

    if !default_direct_mic_self {
        request.self_human_id = None;
        let mut segments = crate::render_transcript_segments(request);
        format_unnamed_explicit_self_assignments(
            &mut segments,
            unnamed_explicit_self_id.as_deref(),
        );
        return (segments, false);
    }

    let base_started_at = request
        .transcripts
        .iter()
        .filter_map(|transcript| transcript.started_at)
        .min()
        .unwrap_or(0);
    let speaker_context = request.speaker_context.clone();
    let self_human_id = request
        .self_human_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let self_label = self_human_id
        .as_deref()
        .and_then(|id| {
            request
                .humans
                .iter()
                .find(|human| human.human_id == id)
                .map(|human| human.name.trim())
                .filter(|name| !name.is_empty())
        })
        .unwrap_or(DEFAULT_SELF_LABEL)
        .to_owned();

    let mut segments = crate::render_transcript_segments(request);
    format_unnamed_explicit_self_assignments(&mut segments, unnamed_explicit_self_id.as_deref());

    let has_intervals = speaker_context
        .as_ref()
        .is_some_and(|context| !context.intervals.is_empty());

    if !has_intervals {
        let mut labeled_any = false;
        for segment in &mut segments {
            if segment.key.channel == ChannelProfile::DirectMic
                && segment.key.speaker_human_id.is_none()
                && segment.provisional_speaker.is_none()
            {
                segment.speaker_label = self_label.clone();
                segment.provisional_speaker = Some(ProvisionalSpeakerLabel {
                    name: self_label.clone(),
                    human_id: self_human_id.clone(),
                    reason: SpeakerResolutionReason::PersonalMicrophone,
                });
                labeled_any = true;
            }
        }
        return (segments, labeled_any);
    }

    if self_human_id.is_none()
        && let Some(context) = speaker_context.as_ref()
    {
        return context.label_unnamed_direct_mic(segments, base_started_at, DEFAULT_SELF_LABEL);
    }

    (segments, false)
}

/// Renders transcript segments across a session whose transcripts may carry distinct per-transcript
/// microphone identities (for example, an imported recording followed by a resumed local recording).
pub fn render_session_transcript_segments(
    entries: Vec<RenderTranscriptEntry>,
    speaker_context: Option<SpeakerContext>,
    participant_human_ids: Vec<String>,
    default_self_human_id: Option<String>,
    humans: Vec<RenderTranscriptHuman>,
) -> Vec<RenderedTranscriptSegment> {
    if entries.is_empty() {
        return Vec::new();
    }
    let default_self = default_self_human_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .map(str::to_owned);
    let effective_groups: Vec<(Option<String>, bool)> = entries
        .iter()
        .map(|entry| {
            if !entry.default_direct_mic_self {
                return (None, false);
            }
            let effective_self = match &entry.self_human_id {
                TranscriptSelfOverride::Human(id) => {
                    let trimmed = id.trim();
                    (!trimmed.is_empty()).then(|| trimmed.to_owned())
                }
                TranscriptSelfOverride::Anonymous => None,
                TranscriptSelfOverride::Inherit => default_self.clone(),
            };
            (effective_self, true)
        })
        .collect();

    let mut distinct_groups: Vec<(Option<String>, bool)> = Vec::new();
    for group in &effective_groups {
        if !distinct_groups.contains(group) {
            distinct_groups.push(group.clone());
        }
    }

    if distinct_groups.len() == 1 {
        let (group_self, default_direct_mic_self) = distinct_groups.into_iter().next().unwrap();
        let transcripts = entries.into_iter().map(|entry| entry.input).collect();
        let (mut segments, labeled_any) = render_group_segments(
            RenderTranscriptRequest {
                speaker_context,
                preview: None,
                transcripts,
                participant_human_ids,
                self_human_id: group_self,
                humans,
            },
            default_direct_mic_self,
            default_self.as_deref(),
        );
        if labeled_any {
            renumber_unknown_speakers(&mut segments);
        }
        return segments;
    }

    let mut combined = Vec::new();
    for group in distinct_groups {
        let mut group_transcripts = Vec::with_capacity(entries.len());
        for (entry, effective) in entries.iter().zip(&effective_groups) {
            if *effective == group {
                group_transcripts.push(entry.input.clone());
            } else {
                // Keep empty timestamp anchors so `base_started_at` and `transcript_starts`
                // match the full session across groups.
                group_transcripts.push(RenderTranscriptInput {
                    started_at: entry.input.started_at,
                    words: Vec::new(),
                    assignments: Vec::new(),
                });
            }
        }
        let (group_self, default_direct_mic_self) = group;
        let (segments, _) = render_group_segments(
            RenderTranscriptRequest {
                speaker_context: speaker_context.clone(),
                preview: None,
                transcripts: group_transcripts,
                participant_human_ids: participant_human_ids.clone(),
                self_human_id: group_self,
                humans: humans.clone(),
            },
            default_direct_mic_self,
            default_self.as_deref(),
        );
        combined.extend(segments);
    }

    let all_transcripts: Vec<RenderTranscriptInput> =
        entries.into_iter().map(|entry| entry.input).collect();
    crate::sort_rendered_transcript_segments(&all_transcripts, &mut combined);
    renumber_unknown_speakers(&mut combined);
    combined
}

/// Renders one transcript as the app shows and exports it.
///
/// Desktop recordings split the user's own microphone (`DirectMic`) from remote audio, so
/// unassigned `DirectMic` turns default to the chosen "This is me" contact (or `"You"`)
/// unless capture `speaker_context` explicitly marks a shared microphone or the transcript
/// came from an external import.
pub fn render_meeting_transcript_segments(
    request: RenderTranscriptRequest,
    default_direct_mic_self: bool,
) -> Vec<RenderedTranscriptSegment> {
    let explicit_self_human_id = request.self_human_id.clone();
    let (mut segments, labeled_any) = render_group_segments(
        request,
        default_direct_mic_self,
        explicit_self_human_id.as_deref(),
    );
    if labeled_any {
        renumber_unknown_speakers(&mut segments);
    }
    segments
}

#[cfg(test)]
mod tests {
    use crate::{
        IdentityAssignment, IdentityScope, RenderTranscriptInput, RenderTranscriptWordInput,
        SpeakerContextInterval,
    };

    use super::*;

    fn word(id: &str, text: &str, start_ms: i64, channel: i32) -> RenderTranscriptWordInput {
        RenderTranscriptWordInput {
            id: id.into(),
            text: text.into(),
            start_ms,
            end_ms: start_ms + 100,
            channel,
            speaker_index: None,
            synthetic_timing: None,
        }
    }

    #[test]
    fn direct_mic_uses_self_name_falls_back_to_you_on_blank_and_renumbers_remote() {
        let make = |self_human_id: Option<&str>, name: &str| {
            render_meeting_transcript_segments(
                RenderTranscriptRequest {
                    speaker_context: None,
                    preview: None,
                    transcripts: vec![RenderTranscriptInput {
                        started_at: Some(0),
                        words: vec![word("w1", "Hello", 0, 0), word("w2", "Hi back", 200, 1)],
                        assignments: vec![],
                    }],
                    participant_human_ids: vec![],
                    self_human_id: self_human_id.map(str::to_owned),
                    humans: self_human_id
                        .map(|id| {
                            vec![RenderTranscriptHuman {
                                human_id: id.into(),
                                name: name.into(),
                            }]
                        })
                        .unwrap_or_default(),
                },
                true,
            )
        };

        let named = make(Some("h-me"), "  Jane Doe  ");
        assert_eq!(named[0].speaker_label, "Jane Doe");
        assert_eq!(named[1].speaker_label, "Speaker 1");

        let blank = make(Some("h-me"), "   \t ");
        assert_eq!(blank[0].speaker_label, "You");
        assert_eq!(blank[1].speaker_label, "Speaker 1");

        let unset = make(None, "");
        assert_eq!(unset[0].speaker_label, "You");
        assert_eq!(unset[1].speaker_label, "Speaker 1");
    }

    #[test]
    fn event_session_without_stored_context_names_sole_remote_participant() {
        let person = |id: &str, name: &str| RenderTranscriptHuman {
            human_id: id.into(),
            name: name.into(),
        };
        let make = |guests: &[(&str, &str)]| {
            let mut participants = vec![person("h-me", "Jane")];
            participants.extend(guests.iter().map(|(id, name)| person(id, name)));
            render_meeting_transcript_segments(
                RenderTranscriptRequest {
                    speaker_context: SpeakerContext::calendar_call(participants),
                    preview: None,
                    transcripts: vec![RenderTranscriptInput {
                        started_at: Some(1_765_000_000_000),
                        words: vec![word("w1", "Hello", 0, 0), word("w2", "Hi back", 200, 1)],
                        assignments: vec![],
                    }],
                    participant_human_ids: vec![],
                    self_human_id: Some("h-me".into()),
                    humans: vec![person("h-me", "Jane")],
                },
                true,
            )
        };

        let one_on_one = make(&[("h-guest", "Priya")]);
        assert_eq!(one_on_one[0].speaker_label, "Jane");
        assert_eq!(one_on_one[1].speaker_label, "Priya");

        let standup = make(&[("h-a", "Ana"), ("h-b", "Ben"), ("h-c", "Cy")]);
        assert_eq!(standup[0].speaker_label, "Jane");
        assert_eq!(standup[1].speaker_label, "Speaker 1");

        assert!(SpeakerContext::calendar_call(Vec::new()).is_none());
    }

    #[test]
    fn shared_microphone_context_and_imports_do_not_force_self_label() {
        let shared_context = SpeakerContext {
            intervals: vec![SpeakerContextInterval {
                start_ms: 0,
                end_ms: 1_000,
                active_call: false,
                calendar_call: false,
                mic_isolated: Some(false),
                shared_microphone: true,
                title: String::new(),
                self_names: vec![],
                participants: vec![],
            }],
            meetings: vec![],
        };
        let shared = render_meeting_transcript_segments(
            RenderTranscriptRequest {
                speaker_context: Some(shared_context),
                preview: None,
                transcripts: vec![RenderTranscriptInput {
                    started_at: Some(0),
                    words: vec![word("w1", "Room", 10, 0)],
                    assignments: vec![],
                }],
                participant_human_ids: vec![],
                self_human_id: Some("h-me".into()),
                humans: vec![RenderTranscriptHuman {
                    human_id: "h-me".into(),
                    name: "Jane".into(),
                }],
            },
            true,
        );
        assert_eq!(shared[0].speaker_label, "Speaker 1");

        let imported = render_meeting_transcript_segments(
            RenderTranscriptRequest {
                speaker_context: None,
                preview: None,
                transcripts: vec![RenderTranscriptInput {
                    started_at: Some(0),
                    words: vec![word("w1", "Imported", 10, 0)],
                    assignments: vec![],
                }],
                participant_human_ids: vec![],
                self_human_id: Some("h-me".into()),
                humans: vec![RenderTranscriptHuman {
                    human_id: "h-me".into(),
                    name: "Jane".into(),
                }],
            },
            false,
        );
        assert_eq!(imported[0].speaker_label, "Speaker 1");
    }

    #[test]
    fn explicit_assignment_overrides_default_self_label() {
        let segments = render_meeting_transcript_segments(
            RenderTranscriptRequest {
                speaker_context: None,
                preview: None,
                transcripts: vec![RenderTranscriptInput {
                    started_at: Some(0),
                    words: vec![word("w1", "Hello", 0, 0)],
                    assignments: vec![IdentityAssignment {
                        human_id: "h-bob".into(),
                        scope: IdentityScope::Words {
                            word_ids: vec!["w1".into()],
                        },
                    }],
                }],
                participant_human_ids: vec![],
                self_human_id: Some("h-me".into()),
                humans: vec![
                    RenderTranscriptHuman {
                        human_id: "h-me".into(),
                        name: "Jane".into(),
                    },
                    RenderTranscriptHuman {
                        human_id: "h-bob".into(),
                        name: "Bob".into(),
                    },
                ],
            },
            true,
        );
        assert_eq!(segments[0].speaker_label, "Bob");
    }

    #[test]
    fn parse_self_human_id_handles_json_strings_null_and_blank_values() {
        assert_eq!(parse_self_human_id(r#""h-123""#).as_deref(), Some("h-123"));
        assert_eq!(
            parse_self_human_id(r#""  h-123  ""#).as_deref(),
            Some("h-123")
        );
        assert_eq!(parse_self_human_id(r#""""#), None);
        assert_eq!(parse_self_human_id("null"), None);
        assert_eq!(parse_self_human_id("   "), None);
        assert_eq!(parse_self_human_id("plain-id").as_deref(), Some("plain-id"));
    }

    #[test]
    fn per_transcript_self_identity_keeps_imported_and_resumed_mic_speakers_distinct() {
        let entries = || {
            vec![
                RenderTranscriptEntry {
                    input: RenderTranscriptInput {
                        started_at: Some(1_000),
                        words: vec![
                            word("w1", "Imported mic.", 0, 0),
                            word("w2", "Imported remote.", 200, 1),
                        ],
                        assignments: vec![],
                    },
                    self_human_id: TranscriptSelfOverride::Human("h-jane".into()),
                    default_direct_mic_self: true,
                },
                RenderTranscriptEntry {
                    input: RenderTranscriptInput {
                        started_at: Some(3_000),
                        words: vec![word("w-anon", "Unnamed imported mic.", 0, 0)],
                        assignments: vec![],
                    },
                    self_human_id: TranscriptSelfOverride::Anonymous,
                    default_direct_mic_self: true,
                },
                RenderTranscriptEntry {
                    input: RenderTranscriptInput {
                        started_at: Some(5_000),
                        words: vec![
                            word("w3", "Resumed mic.", 0, 0),
                            word("w4", "Resumed remote.", 200, 1),
                        ],
                        assignments: vec![],
                    },
                    self_human_id: TranscriptSelfOverride::Inherit,
                    default_direct_mic_self: true,
                },
            ]
        };
        let humans = vec![
            RenderTranscriptHuman {
                human_id: "h-jane".into(),
                name: "Jane Doe".into(),
            },
            RenderTranscriptHuman {
                human_id: "h-bob".into(),
                name: "Bob Smith".into(),
            },
        ];

        let named = render_session_transcript_segments(
            entries(),
            None,
            vec![],
            Some("h-bob".into()),
            humans.clone(),
        );
        let named_labels: Vec<&str> = named.iter().map(|s| s.speaker_label.as_str()).collect();
        let named_starts: Vec<i64> = named.iter().map(|s| s.start_ms).collect();
        assert_eq!(
            named_labels,
            ["Jane Doe", "Speaker 1", "You", "Bob Smith", "Speaker 1"]
        );
        assert_eq!(named_starts, [0, 200, 2_000, 4_000, 4_200]);

        let unnamed = render_session_transcript_segments(entries(), None, vec![], None, humans);
        let unnamed_labels: Vec<&str> = unnamed.iter().map(|s| s.speaker_label.as_str()).collect();
        assert_eq!(
            unnamed_labels,
            ["Jane Doe", "Speaker 1", "You", "You", "Speaker 1"]
        );
    }

    #[test]
    fn mixed_identity_session_preserves_synthetic_speech_order() {
        let synthetic_word =
            |id: &str, text: &str, start_ms: i64, channel: i32, chunk: Option<f64>| {
                RenderTranscriptWordInput {
                    id: id.into(),
                    text: text.into(),
                    start_ms,
                    end_ms: start_ms + 200,
                    channel,
                    speaker_index: None,
                    synthetic_timing: Some(crate::SyntheticTiming {
                        chunk_start_ms: chunk,
                    }),
                }
            };

        let chunked_imported = RenderTranscriptInput {
            started_at: Some(1_000),
            words: vec![
                synthetic_word("r1", "Remote first.", 0, 1, Some(0.0)),
                synthetic_word("m1", "Mic second.", 400, 0, Some(0.0)),
                synthetic_word("r2", "Remote chunk 2.", 10_000, 1, Some(10_000.0)),
                synthetic_word("m2", "Mic chunk 2.", 10_400, 0, Some(10_000.0)),
            ],
            assignments: vec![],
        };
        let resumed = RenderTranscriptInput {
            started_at: Some(20_000),
            words: vec![word("m3", "Resumed mic.", 0, 0)],
            assignments: vec![],
        };

        let expected_order: Vec<Vec<Option<String>>> =
            crate::render_transcript_segments(RenderTranscriptRequest {
                speaker_context: None,
                preview: None,
                transcripts: vec![chunked_imported.clone(), resumed.clone()],
                participant_human_ids: vec![],
                self_human_id: None,
                humans: vec![],
            })
            .into_iter()
            .map(|seg| seg.words.into_iter().map(|w| w.id).collect())
            .collect();

        let rendered = render_session_transcript_segments(
            vec![
                RenderTranscriptEntry {
                    input: chunked_imported,
                    self_human_id: TranscriptSelfOverride::Human("h-jane".into()),
                    default_direct_mic_self: true,
                },
                RenderTranscriptEntry {
                    input: resumed,
                    self_human_id: TranscriptSelfOverride::Inherit,
                    default_direct_mic_self: true,
                },
            ],
            None,
            vec![],
            Some("h-bob".into()),
            vec![
                RenderTranscriptHuman {
                    human_id: "h-jane".into(),
                    name: "Jane Doe".into(),
                },
                RenderTranscriptHuman {
                    human_id: "h-bob".into(),
                    name: "Bob Smith".into(),
                },
            ],
        );

        let actual_order: Vec<Vec<Option<String>>> = rendered
            .iter()
            .map(|seg| seg.words.iter().map(|w| w.id.clone()).collect())
            .collect();
        assert_eq!(actual_order, expected_order);
        let labels: Vec<&str> = rendered.iter().map(|s| s.speaker_label.as_str()).collect();
        assert_eq!(
            labels,
            [
                "Jane Doe",
                "Speaker 1",
                "Jane Doe",
                "Speaker 1",
                "Bob Smith"
            ]
        );

        // Unanchored synthetic (no chunk_start_ms) across mixed identities must also keep mic before
        // remote in the unanchored run instead of re-sorting by raw synthetic word timestamps.
        let unanchored_imported = RenderTranscriptInput {
            started_at: Some(1_000),
            words: vec![
                synthetic_word("lr1", "Unanchored remote.", 0, 1, None),
                synthetic_word("lm1", "Unanchored mic.", 400, 0, None),
            ],
            assignments: vec![],
        };
        let unanchored_resumed = RenderTranscriptInput {
            started_at: Some(5_000),
            words: vec![word("lm2", "Resumed mic.", 0, 0)],
            assignments: vec![],
        };
        let unanchored_rendered = render_session_transcript_segments(
            vec![
                RenderTranscriptEntry {
                    input: unanchored_imported,
                    self_human_id: TranscriptSelfOverride::Human("h-jane".into()),
                    default_direct_mic_self: true,
                },
                RenderTranscriptEntry {
                    input: unanchored_resumed,
                    self_human_id: TranscriptSelfOverride::Anonymous,
                    default_direct_mic_self: true,
                },
            ],
            None,
            vec![],
            Some("h-bob".into()),
            vec![RenderTranscriptHuman {
                human_id: "h-jane".into(),
                name: "Jane Doe".into(),
            }],
        );
        let unanchored_word_ids: Vec<&str> = unanchored_rendered
            .iter()
            .map(|seg| seg.words[0].id.as_deref().unwrap())
            .collect();
        assert_eq!(unanchored_word_ids, ["lm1", "lr1", "lm2"]);
        let unanchored_labels: Vec<&str> = unanchored_rendered
            .iter()
            .map(|seg| seg.speaker_label.as_str())
            .collect();
        assert_eq!(unanchored_labels, ["Jane Doe", "Speaker 1", "You"]);
    }

    #[test]
    fn cleared_self_identity_keeps_non_dominant_guest_mic_voices_anonymous() {
        let context = SpeakerContext {
            intervals: vec![SpeakerContextInterval {
                start_ms: 0,
                end_ms: 10_000,
                active_call: true,
                calendar_call: false,
                mic_isolated: Some(false),
                shared_microphone: false,
                title: String::new(),
                self_names: vec![],
                participants: vec![],
            }],
            meetings: vec![],
        };
        let mut words: Vec<RenderTranscriptWordInput> = (0..9)
            .map(|i| RenderTranscriptWordInput {
                id: format!("o{i}"),
                text: format!("owner{i}"),
                start_ms: i * 100,
                end_ms: i * 100 + 80,
                channel: 0,
                speaker_index: Some(0),
                synthetic_timing: None,
            })
            .collect();
        words.push(RenderTranscriptWordInput {
            id: "g0".into(),
            text: "guest".into(),
            start_ms: 2_000,
            end_ms: 2_100,
            channel: 0,
            speaker_index: Some(1),
            synthetic_timing: None,
        });

        let make_segments = |self_human_id: Option<String>| {
            render_meeting_transcript_segments(
                RenderTranscriptRequest {
                    speaker_context: Some(context.clone()),
                    preview: None,
                    transcripts: vec![RenderTranscriptInput {
                        started_at: Some(0),
                        words: words.clone(),
                        assignments: vec![],
                    }],
                    participant_human_ids: vec![],
                    self_human_id,
                    humans: vec![RenderTranscriptHuman {
                        human_id: "h-me".into(),
                        name: "Jane Doe".into(),
                    }],
                },
                true,
            )
        };

        let named = make_segments(Some("h-me".into()));
        assert_eq!(
            named
                .iter()
                .map(|seg| seg.speaker_label.as_str())
                .collect::<Vec<_>>(),
            ["Jane Doe", "Speaker 1"]
        );

        let cleared = make_segments(None);
        assert_eq!(
            cleared
                .iter()
                .map(|seg| seg.speaker_label.as_str())
                .collect::<Vec<_>>(),
            ["You", "Speaker 1"]
        );
        assert!(cleared[1].provisional_speaker.is_none());
    }

    #[test]
    fn external_imports_never_inherit_profile_mic_identity_inside_active_call_context() {
        let context = SpeakerContext {
            intervals: vec![SpeakerContextInterval {
                start_ms: 0,
                end_ms: 10_000,
                active_call: true,
                calendar_call: false,
                mic_isolated: Some(true),
                shared_microphone: false,
                title: String::new(),
                self_names: vec![],
                participants: vec![],
            }],
            meetings: vec![],
        };
        let humans = vec![
            RenderTranscriptHuman {
                human_id: "h-me".into(),
                name: "Jane Doe".into(),
            },
            RenderTranscriptHuman {
                human_id: "h-bob".into(),
                name: "Bob Smith".into(),
            },
        ];

        // Imported transcript alone with active-call context must stay anonymous on unassigned
        // words while preserving explicit assignments.
        let import_only = render_session_transcript_segments(
            vec![RenderTranscriptEntry {
                input: RenderTranscriptInput {
                    started_at: Some(0),
                    words: vec![
                        word("i1", "Unassigned import.", 100, 0),
                        word("i2", "Assigned import.", 500, 0),
                    ],
                    assignments: vec![IdentityAssignment {
                        human_id: "h-bob".into(),
                        scope: IdentityScope::Words {
                            word_ids: vec!["i2".into()],
                        },
                    }],
                },
                self_human_id: TranscriptSelfOverride::Inherit,
                default_direct_mic_self: false,
            }],
            Some(context.clone()),
            vec![],
            Some("h-me".into()),
            humans.clone(),
        );
        assert_eq!(
            import_only
                .iter()
                .map(|seg| seg.speaker_label.as_str())
                .collect::<Vec<_>>(),
            ["Speaker 1", "Bob Smith"]
        );

        // Mixed session with both an external import and a local recording inside the same
        // active-call interval must keep the import anonymous while naming the local recording.
        let mixed = render_session_transcript_segments(
            vec![
                RenderTranscriptEntry {
                    input: RenderTranscriptInput {
                        started_at: Some(0),
                        words: vec![
                            word("i1", "Subtitle line.", 100, 0),
                            word("i2", "Assigned subtitle.", 500, 0),
                        ],
                        assignments: vec![IdentityAssignment {
                            human_id: "h-bob".into(),
                            scope: IdentityScope::Words {
                                word_ids: vec!["i2".into()],
                            },
                        }],
                    },
                    self_human_id: TranscriptSelfOverride::Inherit,
                    default_direct_mic_self: false,
                },
                RenderTranscriptEntry {
                    input: RenderTranscriptInput {
                        started_at: Some(1_000),
                        words: vec![word("l1", "Local mic.", 100, 0)],
                        assignments: vec![],
                    },
                    self_human_id: TranscriptSelfOverride::Inherit,
                    default_direct_mic_self: true,
                },
            ],
            Some(context),
            vec![],
            Some("h-me".into()),
            humans,
        );
        assert_eq!(
            mixed
                .iter()
                .map(|seg| seg.speaker_label.as_str())
                .collect::<Vec<_>>(),
            ["Speaker 1", "Bob Smith", "Jane Doe"]
        );
    }

    #[test]
    fn explicit_assignment_to_unnamed_profile_contact_renders_you_without_enabling_import_mic_inference()
     {
        let context = SpeakerContext {
            intervals: vec![SpeakerContextInterval {
                start_ms: 0,
                end_ms: 10_000,
                active_call: true,
                calendar_call: false,
                mic_isolated: Some(true),
                shared_microphone: false,
                title: String::new(),
                self_names: vec![],
                participants: vec![],
            }],
            meetings: vec![],
        };
        let humans = vec![
            RenderTranscriptHuman {
                human_id: "h-me".into(),
                name: "   ".into(),
            },
            RenderTranscriptHuman {
                human_id: "h-other".into(),
                name: "".into(),
            },
        ];

        // External import: unassigned DirectMic stays anonymous, explicit assignment to unnamed
        // profile contact renders "You" instead of raw UUID, while other unnamed contact does not.
        let imported = render_session_transcript_segments(
            vec![RenderTranscriptEntry {
                input: RenderTranscriptInput {
                    started_at: Some(0),
                    words: vec![
                        word("i1", "Unassigned import.", 100, 0),
                        word("i2", "Assigned to unnamed me.", 500, 0),
                        word("i3", "Assigned to other unnamed.", 900, 0),
                    ],
                    assignments: vec![
                        IdentityAssignment {
                            human_id: "h-me".into(),
                            scope: IdentityScope::Words {
                                word_ids: vec!["i2".into()],
                            },
                        },
                        IdentityAssignment {
                            human_id: "h-other".into(),
                            scope: IdentityScope::Words {
                                word_ids: vec!["i3".into()],
                            },
                        },
                    ],
                },
                self_human_id: TranscriptSelfOverride::Inherit,
                default_direct_mic_self: false,
            }],
            Some(context.clone()),
            vec![],
            Some("h-me".into()),
            humans.clone(),
        );
        assert_eq!(
            imported
                .iter()
                .map(|seg| seg.speaker_label.as_str())
                .collect::<Vec<_>>(),
            ["Speaker 1", "You", "h-other"]
        );

        // Single-transcript helper preserves the same split between mic inference and explicit self.
        let single = render_meeting_transcript_segments(
            RenderTranscriptRequest {
                speaker_context: Some(context),
                preview: None,
                transcripts: vec![RenderTranscriptInput {
                    started_at: Some(0),
                    words: vec![
                        word("s1", "Unassigned import.", 100, 0),
                        word("s2", "Assigned to unnamed me.", 500, 0),
                    ],
                    assignments: vec![IdentityAssignment {
                        human_id: "h-me".into(),
                        scope: IdentityScope::Words {
                            word_ids: vec!["s2".into()],
                        },
                    }],
                }],
                participant_human_ids: vec![],
                self_human_id: Some("h-me".into()),
                humans,
            },
            false,
        );
        assert_eq!(
            single
                .iter()
                .map(|seg| seg.speaker_label.as_str())
                .collect::<Vec<_>>(),
            ["Speaker 1", "You"]
        );
    }
}
