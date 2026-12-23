//! A four hour meeting against a service that is busy, then allows 10 pieces a minute.

use std::collections::{HashMap, HashSet};
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicU64, Ordering},
};
use std::time::{Duration, Instant};

use serde_json::json;
use wiremock::matchers::method;
use wiremock::{Mock, MockServer, Request, ResponseTemplate};

use super::*;
use crate::application::retry::{Tries, next_wait};

const PIECES: usize = 240;

#[derive(Default)]
struct Service {
    /// Seconds on the test's own clock, moved on by each wait the app takes.
    clock: Arc<AtomicU64>,
    state: Arc<Mutex<State>>,
}

#[derive(Default)]
struct State {
    posts: usize,
    minute: (u64, usize),
    /// How often each piece was answered with its words, which is when it's billed.
    billed: HashMap<String, usize>,
}

impl wiremock::Respond for Service {
    fn respond(&self, request: &Request) -> ResponseTemplate {
        let refuse = |status: u16, kind: &str| {
            ResponseTemplate::new(status).set_body_json(json!({"kind": kind, "message": "busy"}))
        };
        let mut state = self.state.lock().unwrap();
        state.posts += 1;
        if state.posts <= 5 {
            return refuse(503, "provider_down");
        }
        let minute = self.clock.load(Ordering::SeqCst) / 60;
        if state.minute.0 != minute {
            state.minute = (minute, 0);
        }
        if state.minute.1 == 10 {
            return refuse(429, "rate_limited");
        }
        state.minute.1 += 1;
        let name = request.headers["x-takeaway-chunk"].to_str().unwrap();
        *state.billed.entry(name.to_owned()).or_default() += 1;
        ResponseTemplate::new(200).set_body_json(json!({
            "metadata": {"duration": 1},
            "results": {"channels": [{"alternatives": [{
                "transcript": "piece", "confidence": 1.0,
                "words": [{"word": "piece", "start": 0.0, "end": 0.5, "confidence": 1.0}],
            }]}]},
        }))
    }
}

/// A second of sound, different for every piece so each has its own name.
fn piece(path: &std::path::Path, index: usize) {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    let loud = 8_000 + index as i16 * 20;
    for sample in 0..16_000 {
        writer
            .write_sample(if sample / 40 % 2 == 0 { loud } else { -loud })
            .unwrap();
    }
    writer.finalize().unwrap();
}

#[tokio::test]
async fn a_four_hour_meeting_finishes_through_a_busy_and_limited_service() {
    let _lock = super::super::capture::CAPTURE_TEST_LOCK.lock().await;
    let fixture = Fixture::new().await;
    let server = MockServer::start().await;
    let service = Service::default();
    let (clock, state) = (service.clock.clone(), service.state.clone());
    Mock::given(method("POST"))
        .respond_with(service)
        .mount(&server)
        .await;
    fixture
        .setting("current_stt_provider", json!("takeaway"))
        .await;
    fixture.setting("current_stt_model", json!("cloud")).await;
    fixture.setting("spoken_languages", json!("[\"en\"]")).await;
    let chunks = super::super::retention::session_directory(&fixture.directory, &fixture.session)
        .unwrap()
        .join("audio-recovery");
    std::fs::create_dir_all(&chunks).unwrap();
    let started: i64 = 1_764_149_200_000;
    for index in 0..PIECES {
        let start = index * 1_000;
        let name = format!("{started}-{start}-{}-0.mp3", start + 1_000);
        piece(&chunks.join(name), index);
    }
    fixture
        .setting(
            &format!("capture_lifecycle_pending:{}", fixture.session.0),
            json!({
                "version": 1,
                "sessionId": fixture.session,
                "transcriptId": fixture.transcript,
                "retainAudio": true,
                "startedAt": started,
            }),
        )
        .await;
    let services = fixture.providers(&server.uri());

    // The retry loop's own steps, with its waits added to a clock instead of slept.
    let mut backoff = super::super::recovery::Backoff::default();
    let mut tries = Tries::default();
    let began = Instant::now();
    let mut waited = Duration::ZERO;
    loop {
        let pass = super::super::recovery::retry_pending(
            &fixture.runtime,
            fixture.directory.clone(),
            Activities::default(),
            services.recovery_resolver(),
            HashSet::new(),
        )
        .await
        .unwrap();
        if !pass.progressed.is_empty() {
            backoff.reset();
            tries.progressed(&pass.progressed);
        }
        tries.record(&pass.reports, began + waited);
        assert!(
            tries.gave_up(began + waited).is_empty(),
            "gave up after {waited:?}"
        );
        if pass.waiting.is_empty() {
            break;
        }
        let error = pass
            .reports
            .iter()
            .find_map(|report| report.result.as_ref().err());
        let wait = next_wait(&mut backoff, error);
        assert!(wait <= Duration::from_secs(60), "waits {wait:?}");
        waited += wait;
        clock.fetch_add(wait.as_secs(), Ordering::SeqCst);
        assert!(waited < Duration::from_secs(2 * 3600), "still not finished");
    }

    let state = state.lock().unwrap();
    assert_eq!(state.billed.len(), PIECES);
    assert!(state.billed.values().all(|times| *times == 1));
    // Every post past the billed ones was a refusal: one for each wait.
    assert!(state.posts <= PIECES + 5 + 30, "{} posts", state.posts);
    let saved = fixture
        .sql(
            "SELECT words_json FROM transcripts WHERE id = ?",
            vec![json!(fixture.transcript)],
        )
        .await;
    let words: Vec<serde_json::Value> =
        serde_json::from_str(saved[0]["words_json"].as_str().unwrap()).unwrap();
    assert_eq!(words.len(), PIECES);
    assert_eq!(std::fs::read_dir(&chunks).unwrap().count(), 0);
    drop(state);
    fixture.close().await;
}
