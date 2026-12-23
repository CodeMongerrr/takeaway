//! What Stop waits for before it calls the recording saved.

use super::*;

/// How long Stop spends on leftover chunks: the next recording waits behind it, and the retry
/// loop finishes what is left.
// shortcut: a request in flight at the limit is sent again by the retry, so an own key can pay
// for it twice; letting it finish under the note's lease would avoid that.
const FINAL_PASS_LIMIT: Duration = Duration::from_secs(10);

/// `false` when the limit hit: the recording is saved and the rest follows.
pub(super) async fn final_pass(
    runtime: &RuntimeHandle,
    shared: &Arc<Mutex<State>>,
) -> Result<bool> {
    let mut waiting = lock(shared).starts_waiting.subscribe();
    let pass = tokio::time::timeout(
        FINAL_PASS_LIMIT,
        repair_current_once(runtime, shared, RepairPass::Finalizing),
    );
    // Recording comes first: a waiting press ends the pass, and the retry loop does the rest.
    tokio::select! {
        biased;
        result = pass => match result {
            Ok(result) => result.map(|()| true),
            Err(_) => Ok(false),
        },
        _ = waiting.wait_for(|starts| *starts > 0) => Ok(false),
    }
}

pub(super) async fn inherited_chunks_remain(
    repair: &RepairContext,
    transcript: &Arc<str>,
) -> Result<bool> {
    if repair.inherited.is_empty() {
        return Ok(false);
    }
    let primary = CaptureTarget {
        transcript: transcript.clone(),
        started: repair.started as i64,
        provider: String::new(),
        model: String::new(),
        memo: String::new(),
        created_at: None,
        owner_user_id: String::new(),
        account_id: String::new(),
        retained: true,
        exact_chunk_stamp: true,
        allow_pre_start: false,
    };
    has_inherited_recovery_audio(
        &repair.directory,
        repair.earliest,
        &primary,
        &repair.inherited,
    )
    .await
}

/// The final pass of a Stop: `true` when it was left to finish later.
pub(super) async fn stop_pass(
    runtime: &RuntimeHandle,
    shared: &Arc<Mutex<State>>,
    snapshot: &FinishSnapshot,
    transcription_requested: bool,
) -> Result<bool> {
    match final_pass(runtime, shared).await {
        Ok(finished) => Ok(!finished),
        Err(error) => {
            if !matches!(error, ServiceError::Cancelled) {
                let stage = if snapshot.batch {
                    "provider"
                } else {
                    "batch_repair"
                };
                emit_capture_finish_events(
                    snapshot.duration_seconds,
                    transcription_requested,
                    snapshot.provider.as_ref(),
                    snapshot.batch,
                    Some((stage, &error.to_string())),
                );
            }
            Err(error)
        }
    }
}

fn lock(shared: &Arc<Mutex<State>>) -> std::sync::MutexGuard<'_, State> {
    shared.lock().unwrap_or_else(|poison| poison.into_inner())
}

impl CaptureService {
    /// Queues a start, counted first so the pass ahead of it in the queue gives way.
    pub(super) fn queue_start(&self, start: Command) -> Result<()> {
        lock(&self.state)
            .starts_waiting
            .send_modify(|starts| *starts += 1);
        self.sender.try_send(start).map_err(|_| {
            took_start(&self.state);
            ServiceError::Busy
        })
    }
}

fn took_start(shared: &Arc<Mutex<State>>) {
    lock(shared)
        .starts_waiting
        .send_modify(|starts| *starts = starts.saturating_sub(1));
}

/// Readies the worker for a queued start: a Stop still finalizing is finished first, not
/// answered as busy.
pub(super) async fn accept_start(
    runtime: &RuntimeHandle,
    shared: &Arc<Mutex<State>>,
    meeting_router: &Arc<MeetingAudioRouter>,
    storage: &Arc<dyn StorageRuntime>,
    lifecycle: &mut mpsc::Receiver<(SessionLifecycleEvent, Option<String>)>,
) {
    while lock(shared).lifecycle.phase() == Phase::Finalizing {
        let Ok(Some((event, capture_id))) =
            tokio::time::timeout(Duration::from_secs(30), lifecycle.recv()).await
        else {
            break;
        };
        // A failed finish shows in the state; it doesn't stop the next recording.
        let _ = handle_lifecycle(runtime, shared, meeting_router, storage, event, capture_id).await;
    }
    took_start(shared);
}

#[cfg(test)]
mod tests {
    use super::super::callback_tests::prepare_listening_state;
    use super::*;

    #[tokio::test]
    async fn a_hung_provider_does_not_hold_up_stop() {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let base_url = format!("http://{}", listener.local_addr().unwrap());
        // Accepts and never answers.
        tokio::spawn(async move {
            let mut held = Vec::new();
            while let Ok((stream, _)) = listener.accept().await {
                held.push(stream);
            }
        });
        let directory = tempfile::tempdir().unwrap();
        let (runtime, ready) = RuntimeHandle::start(desktop_runtime::Profile {
            database: directory.path().join("hung.sqlite"),
        })
        .unwrap();
        ready.receive().await.unwrap();
        let session = SessionId(format!("s-hung-{}", uuid::Uuid::new_v4()).into());
        let session_dir = directory.path().join("sessions").join(&*session.0);
        let chunks_dir = session_dir.join("audio-recovery");
        std::fs::create_dir_all(&chunks_dir).unwrap();
        let activities = Activities::default();
        let state = prepare_listening_state(
            &runtime,
            &session,
            session_dir.clone(),
            "cap-hung",
            &activities,
            false,
            0,
        )
        .await;
        let resolver: RecoveryResolver = Arc::new(move |session, path| {
            let base_url = base_url.clone();
            Box::pin(async move {
                Ok(takeaway_listener2_core::BatchParams {
                    session_id: session.0.to_string(),
                    provider: takeaway_listener2_core::BatchProvider::Deepgram,
                    file_path: path.to_string_lossy().into_owned(),
                    model: Some("nova-3".into()),
                    base_url,
                    api_key: "fixture-key".into(),
                    languages: Vec::new(),
                    keywords: Vec::new(),
                    num_speakers: None,
                    min_speakers: None,
                    max_speakers: None,
                    known_speakers: Vec::new(),
                    trim_pauses: false,
                })
            })
        });
        let started = {
            let mut guard = state.lock().unwrap();
            let active = guard.lifecycle.active_mut().unwrap();
            active.repair.resolver = Some(resolver);
            active
                .repair_progress
                .record_incident(1_000, IncidentKind::Transcription);
            active.repair.started
        };
        let chunk = chunks_dir.join(format!("{started}-0-1000-0.mp3"));
        let mut writer = hound::WavWriter::create(
            &chunk,
            hound::WavSpec {
                channels: 2,
                sample_rate: 16_000,
                bits_per_sample: 16,
                sample_format: hound::SampleFormat::Int,
            },
        )
        .unwrap();
        for _ in 0..3_200 {
            writer.write_sample(0_i16).unwrap();
        }
        writer.finalize().unwrap();

        let finished = tokio::time::timeout(Duration::from_secs(60), final_pass(&runtime, &state))
            .await
            .expect("the final pass gives up on a hung provider");

        assert!(!finished.unwrap(), "saved now, finished later");
        assert!(chunk.exists(), "left for the retry loop");
        runtime.shutdown().await.unwrap();
    }
}
