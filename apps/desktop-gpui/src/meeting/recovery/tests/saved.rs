//! The helpers these tests share, and the confirm that follows a saved transcript.

use super::*;

/// A transcription service that answers one word, and bumps the recording's incident counter
/// while it does, as a headset dropping out mid-upload would.
pub(super) struct Glitching(pub(super) Recovery);

impl wiremock::Respond for Glitching {
    fn respond(&self, _: &wiremock::Request) -> wiremock::ResponseTemplate {
        self.0.incident();
        wiremock::ResponseTemplate::new(200).set_body_json(json!({
            "metadata": {},
            "results": { "channels": [{ "alternatives": [{
                "transcript": "recovered",
                "confidence": 1.0,
                "words": [{
                    "word": "recovered", "start": 0.0, "end": 0.2,
                    "confidence": 1.0, "speaker": 0
                }]
            }] }] }
        }))
    }
}

/// Answers like `Glitching`, but as the run that asked is stopped.
struct Closing(Recovery);

impl wiremock::Respond for Closing {
    fn respond(&self, request: &wiremock::Request) -> wiremock::ResponseTemplate {
        self.0.cancellation.cancel();
        Glitching(Recovery::default()).respond(request)
    }
}

/// A note with one transcript and one second of speech-like recovery audio.
pub(super) async fn one_chunk(
    dir: &Path,
) -> (TranscriptStore, SessionId, Arc<str>, RecoveryAudioChunk) {
    let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
        database: dir.join("db.sqlite"),
    })
    .unwrap();
    ready.receive().await.unwrap();
    let session = runtime
        .create_note("Meeting".into())
        .unwrap()
        .receive()
        .await
        .unwrap()
        .summary
        .id;
    let transcript: Arc<str> = "transcript-switch".into();
    let (row, owner) = (transcript.clone(), session.clone());
    runtime
        .submit(move |services| async move {
            services
                .executor
                .execute(
                    "INSERT INTO transcripts (id, session_id, started_at_ms) VALUES (?, ?, 1000)"
                        .into(),
                    vec![json!(row), json!(owner)],
                )
                .await
                .map_err(failure)?;
            Ok(())
        })
        .unwrap()
        .receive()
        .await
        .unwrap();
    let session_dir = dir.join("session");
    std::fs::create_dir_all(session_dir.join("audio-recovery")).unwrap();
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let path = session_dir.join("audio-recovery").join("1000-0-1000-0.mp3");
    let mut writer = hound::WavWriter::create(&path, spec).unwrap();
    for i in 0..16_000 {
        let t = i as f32 / 16_000.0;
        writer
            .write_sample((8000.0 * (t * 220.0 * std::f32::consts::TAU).sin()) as i16)
            .unwrap();
    }
    writer.finalize().unwrap();
    let chunk = list_recovery_chunks_after(&session_dir, None)
        .unwrap()
        .remove(0);
    (TranscriptStore(runtime), session, transcript, chunk)
}

pub(super) fn params(
    session: SessionId,
    path: PathBuf,
    provider: takeaway_listener2_core::BatchProvider,
    base_url: String,
    api_key: String,
) -> BatchParams {
    BatchParams {
        trim_pauses: false,
        session_id: session.0.to_string(),
        provider,
        file_path: path.to_string_lossy().into_owned(),
        model: Some("nova-3".into()),
        base_url,
        api_key,
        languages: Vec::new(),
        keywords: Vec::new(),
        num_speakers: None,
        min_speakers: None,
        max_speakers: None,
        known_speakers: Vec::new(),
    }
}

/// Every Authorization header a server was sent.
pub(super) async fn auths(server: &wiremock::MockServer) -> Vec<String> {
    server
        .received_requests()
        .await
        .unwrap()
        .iter()
        .filter_map(|r| {
            r.headers
                .get("authorization")?
                .to_str()
                .ok()
                .map(str::to_owned)
        })
        .collect()
}

#[tokio::test]
async fn a_transcript_is_confirmed_only_once_saved_and_a_closed_app_saves_it_once() {
    use wiremock::matchers::{method, path_regex};
    let dir = tempfile::tempdir().unwrap();
    let (store, session, transcript, chunk) = one_chunk(dir.path()).await;
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(method("POST"))
        .respond_with(
            wiremock::ResponseTemplate::new(202).set_body_json(json!({ "id": "chunk_x" })),
        )
        .mount(&server)
        .await;
    // The first answer arrives as the app is closing, so it is never written.
    let first = Recovery::default();
    wiremock::Mock::given(method("GET"))
        .and(path_regex("^/stt/jobs/.+"))
        .respond_with(Closing(first.clone()))
        .up_to_n_times(1)
        .mount(&server)
        .await;
    wiremock::Mock::given(method("GET"))
        .and(path_regex("^/stt/jobs/.+"))
        .respond_with(Glitching(Recovery::default()))
        .mount(&server)
        .await;
    let base = format!("{}/stt", server.uri());
    let resolver: RecoveryResolver = Arc::new(move |session, path| {
        let base = base.clone();
        Box::pin(async move {
            Ok(params(
                session,
                path,
                takeaway_listener2_core::BatchProvider::Takeaway,
                base,
                "account-token".into(),
            ))
        })
    });
    let confirmed = || async {
        let requests = server.received_requests().await.unwrap();
        requests
            .iter()
            .filter(|request| request.method.as_str() == "DELETE")
            .count()
    };
    let span = vec![Interval {
        start: 0,
        end: 1000,
    }];
    let closed = first
        .repair(
            &store,
            session.clone(),
            transcript.clone(),
            chunk.clone(),
            span.clone(),
            &resolver,
        )
        .await;
    assert!(closed.is_err());
    assert_eq!(confirmed().await, 0);

    // The next start asks for the same piece again.
    Recovery::default()
        .repair(&store, session, transcript.clone(), chunk, span, &resolver)
        .await
        .unwrap();
    let words = store.snapshot(transcript).unwrap().receive().await.unwrap();
    assert_eq!(words.words.len(), 1);
    for _ in 0..500 {
        if confirmed().await == 1 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert_eq!(confirmed().await, 1);
}

/// After a restart the voice book is empty and a new recording is a new transcript: its numbers
/// must still start above every one the meeting has saved, or two people share a label.
#[tokio::test]
async fn a_new_recording_reuses_no_speaker_number_of_the_meeting() {
    let dir = tempfile::tempdir().unwrap();
    let (store, session, transcript, chunk) = one_chunk(dir.path()).await;
    let owner = session.clone();
    store
        .0
        .submit(move |services| async move {
            let hints = json!([{ "id": "old:provider_speaker_index", "word_id": "old",
                "type": "provider_speaker_index",
                "value": json!({ "channel": 1, "speaker_index": 4 }).to_string() }]);
            services
                .executor
                .execute(
                    "INSERT INTO transcripts (id, session_id, started_at_ms, speaker_hints_json) VALUES ('earlier', ?, 0, ?)".into(),
                    vec![json!(owner), json!(hints.to_string())],
                )
                .await
                .map_err(failure)?;
            Ok(())
        })
        .unwrap()
        .receive()
        .await
        .unwrap();
    let server = wiremock::MockServer::start().await;
    wiremock::Mock::given(wiremock::matchers::method("POST"))
        .respond_with(wiremock::ResponseTemplate::new(200).set_body_json(json!({
            "metadata": {},
            // The second channel is the far side.
            "results": { "channels": [
                { "alternatives": [{ "transcript": "", "confidence": 1.0, "words": [] }] },
                { "alternatives": [{ "transcript": "hello", "confidence": 1.0,
                    "words": [{ "word": "hello", "start": 0.0, "end": 0.2,
                        "confidence": 1.0, "speaker": 0 }] }] }
            ] }
        })))
        .mount(&server)
        .await;
    let base = server.uri();
    let resolver: RecoveryResolver = Arc::new(move |session, path| {
        let base = base.clone();
        Box::pin(async move {
            Ok(params(
                session,
                path,
                takeaway_listener2_core::BatchProvider::Deepgram,
                base,
                "own-key".into(),
            ))
        })
    });
    Recovery::default()
        .repair(
            &store,
            session,
            transcript.clone(),
            chunk,
            vec![Interval {
                start: 0,
                end: 1000,
            }],
            &resolver,
        )
        .await
        .unwrap();
    let saved = store.snapshot(transcript).unwrap().receive().await.unwrap();
    let value: serde_json::Value =
        serde_json::from_str(saved.hints[0]["value"].as_str().unwrap()).unwrap();
    assert_eq!(value, json!({ "channel": 1, "speaker_index": 5 }));
}
