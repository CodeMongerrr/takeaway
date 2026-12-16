use desktop_runtime::Result;
use serde_json::Value;
use takeaway_transcript::{
    ChannelProfile, IdentityAssignment, IdentityScope, RenderTranscriptHuman,
    RenderTranscriptInput, RenderTranscriptWordInput,
};

use super::{data::CanonicalMeeting, failure};

pub fn render(meeting: &CanonicalMeeting) -> Result<Vec<takeaway_export_core::TranscriptItem>> {
    let mut humans = meeting
        .humans
        .iter()
        .filter_map(|human| {
            Some(RenderTranscriptHuman {
                human_id: human["id"].as_str()?.into(),
                name: human["name"].as_str()?.into(),
            })
        })
        .collect::<Vec<_>>();
    let mut transcripts = Vec::new();
    for transcript in &meeting.transcripts {
        let source: Vec<Value> = serde_json::from_str(
            transcript["words_json"]
                .as_str()
                .ok_or_else(|| failure("Transcript lacks words"))?,
        )
        .map_err(failure)?;
        let mut words = Vec::new();
        let mut assignments = Vec::new();
        for word in source {
            let id = word["id"]
                .as_str()
                .ok_or_else(|| failure("Transcript word lacks id; use canonical JSON"))?
                .to_owned();
            words.push(RenderTranscriptWordInput {
                id: id.clone(),
                text: word["text"]
                    .as_str()
                    .ok_or_else(|| failure("Transcript word lacks text"))?
                    .into(),
                start_ms: word["start_ms"]
                    .as_i64()
                    .ok_or_else(|| failure("Transcript word lacks start"))?,
                end_ms: word["end_ms"]
                    .as_i64()
                    .ok_or_else(|| failure("Transcript word lacks end"))?,
                channel: word["channel"]
                    .as_i64()
                    .unwrap_or(0)
                    .try_into()
                    .map_err(failure)?,
                speaker_index: word["speaker_index"]
                    .as_i64()
                    .map(i32::try_from)
                    .transpose()
                    .map_err(failure)?,
                synthetic_timing: takeaway_transcript::synthetic_timing_from_metadata(
                    word.get("metadata"),
                ),
            });
            if let Some(name) = word["speaker"].as_str().filter(|name| !name.is_empty()) {
                let human_id = format!("import-speaker:{name}");
                if !humans.iter().any(|human| human.human_id == human_id) {
                    humans.push(RenderTranscriptHuman {
                        human_id: human_id.clone(),
                        name: name.into(),
                    });
                }
                assignments.push(IdentityAssignment {
                    human_id,
                    scope: IdentityScope::Words { word_ids: vec![id] },
                });
            }
        }
        let hints: Vec<Value> =
            serde_json::from_str(transcript["speaker_hints_json"].as_str().unwrap_or("[]"))
                .map_err(failure)?;
        for kind in [
            "provider_speaker_index",
            "automatic_speaker_assignment",
            "user_speaker_assignment",
        ] {
            for hint in hints.iter().filter(|hint| hint["type"] == kind) {
                let value = match &hint["value"] {
                    Value::String(text) => serde_json::from_str::<Value>(text).map_err(failure)?,
                    value => value.clone(),
                };
                let word = words
                    .iter_mut()
                    .find(|word| hint["word_id"].as_str() == Some(&word.id));
                if kind == "provider_speaker_index" {
                    let word = word.ok_or_else(|| {
                        failure("Speaker hint refers to missing word; use canonical JSON")
                    })?;
                    word.speaker_index = value["speaker_index"]
                        .as_i64()
                        .map(i32::try_from)
                        .transpose()
                        .map_err(failure)?;
                    if let Some(channel) = value["channel"].as_i64() {
                        word.channel = channel.try_into().map_err(failure)?;
                    }
                    continue;
                }
                let human_id = value["human_id"]
                    .as_str()
                    .ok_or_else(|| failure("Speaker assignment lacks human id"))?
                    .to_owned();
                let scope = if value["scope"] == "segment" {
                    IdentityScope::Words {
                        word_ids: serde_json::from_value(value["word_ids"].clone())
                            .map_err(failure)?,
                    }
                } else if let Some(scope) = value.get("scope").filter(|scope| scope.is_object()) {
                    serde_json::from_value(scope.clone()).map_err(failure)?
                } else if let Some(channel) = value["channel"].as_i64() {
                    let channel = ChannelProfile::from(i32::try_from(channel).map_err(failure)?);
                    match value["speaker_index"].as_i64() {
                        Some(index) => IdentityScope::ChannelSpeaker {
                            channel,
                            speaker_index: index.try_into().map_err(failure)?,
                        },
                        None => IdentityScope::Channel { channel },
                    }
                } else {
                    let word =
                        word.ok_or_else(|| failure("Speaker assignment refers to missing word"))?;
                    let channel = ChannelProfile::from(word.channel);
                    match word.speaker_index {
                        Some(speaker_index) => IdentityScope::ChannelSpeaker {
                            channel,
                            speaker_index,
                        },
                        None => IdentityScope::Channel { channel },
                    }
                };
                assignments.push(IdentityAssignment { human_id, scope });
            }
        }
        if hints.iter().any(|hint| {
            ![
                "provider_speaker_index",
                "automatic_speaker_assignment",
                "user_speaker_assignment",
            ]
            .contains(&hint["type"].as_str().unwrap_or(""))
        }) {
            return Err(failure(
                "Unknown speaker hint; use canonical JSON to preserve it",
            ));
        }
        transcripts.push(crate::meeting::speaker::RenderTranscriptEntry {
            input: RenderTranscriptInput {
                started_at: transcript["started_at_ms"].as_i64(),
                words,
                assignments,
            },
            self_human_id: crate::meeting::speaker::parse_metadata_self_override(
                transcript["metadata_json"].as_str(),
            ),
            default_direct_mic_self: !crate::meeting::speaker::is_imported_source(
                transcript["source"].as_str(),
            ),
        });
    }
    let has_event = meeting.session["event_id"]
        .as_str()
        .is_some_and(|id| !id.is_empty());
    let speaker_context =
        crate::meeting::speaker::parse_speaker_context(meeting.session["metadata_json"].as_str())
            .or_else(|| {
                // Same fallback as the in-app view, so exports name a one-on-one's guest too.
                let mut invitees: Vec<RenderTranscriptHuman> = Vec::new();
                for participant in &meeting.participants {
                    let Some(id) = participant["human_id"].as_str().filter(|id| !id.is_empty())
                    else {
                        continue;
                    };
                    if participant["source"] == "excluded"
                        || invitees.iter().any(|human| human.human_id == id)
                    {
                        continue;
                    }
                    let name = humans
                        .iter()
                        .find(|human| human.human_id == id && !human.name.is_empty())
                        .map(|human| human.name.clone())
                        .or_else(|| participant["display_name"].as_str().map(str::to_owned))
                        .unwrap_or_default();
                    invitees.push(RenderTranscriptHuman {
                        human_id: id.into(),
                        name,
                    });
                }
                has_event
                    .then(|| takeaway_transcript::SpeakerContext::calendar_call(invitees))
                    .flatten()
            });
    let participant_human_ids = meeting
        .participants
        .iter()
        .filter_map(|participant| {
            participant["human_id"]
                .as_str()
                .filter(|id| !id.is_empty())
                .map(str::to_owned)
        })
        .collect();
    Ok(crate::meeting::speaker::render_session_transcript_segments(
        transcripts,
        speaker_context,
        participant_human_ids,
        meeting.self_human_id.clone(),
        humans,
    )
    .into_iter()
    .map(|segment| takeaway_export_core::TranscriptItem {
        speaker: Some(segment.speaker_label),
        text: segment.text,
    })
    .collect())
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn export_names_a_calendar_one_on_one_guest_without_stored_context() {
        let words = json!([
            {"id": "w1", "text": "Hello", "start_ms": 0, "end_ms": 100, "channel": 0},
            {"id": "w2", "text": "Hi back", "start_ms": 200, "end_ms": 300, "channel": 1},
        ]);
        let meeting = |event_id: &str| CanonicalMeeting {
            version: 1,
            session: json!({"event_id": event_id, "metadata_json": null}),
            documents: vec![],
            transcripts: vec![json!({
                "words_json": words.to_string(),
                "speaker_hints_json": "[]",
                "started_at_ms": 1_765_000_000_000_i64,
                "source": "batch_transcription",
            })],
            participants: vec![
                json!({"human_id": "h-me", "display_name": "Jane", "source": "calendar"}),
                json!({"human_id": "h-guest", "display_name": "Priya", "source": "calendar"}),
            ],
            humans: vec![
                json!({"id": "h-me", "name": "Jane"}),
                json!({"id": "h-guest", "name": "Priya"}),
            ],
            self_human_id: Some("h-me".into()),
        };
        let labels = |meeting: &CanonicalMeeting| {
            render(meeting)
                .unwrap()
                .into_iter()
                .map(|item| item.speaker.unwrap())
                .collect::<Vec<_>>()
        };
        assert_eq!(labels(&meeting("evt-1")), ["Jane", "Priya"]);
        assert_ne!(labels(&meeting(""))[1], "Priya");
    }
}
