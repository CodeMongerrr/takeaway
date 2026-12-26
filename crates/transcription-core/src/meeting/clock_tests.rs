//! A restarted helper counts from zero. Its audio must still land at the time it was heard.

use std::sync::Mutex as StdMutex;
use std::sync::atomic::{AtomicUsize, Ordering};

use futures_util::{FutureExt, stream};
use takeaway_audio::meeting::*;
use takeaway_audio::{
    AudioProvider, CaptureChannel, CaptureConfig, CaptureEvent, CaptureFrame, CaptureStream, Error,
};

use super::*;

const RATE: u32 = 16_000;
const CHUNK: usize = 1_600;

#[derive(Default)]
struct Control {
    paused: AtomicUsize,
}

impl MeetingCaptureControl for Control {
    fn pause(&self) -> futures_util::future::BoxFuture<'static, Result<(), Error>> {
        self.paused.fetch_add(1, Ordering::SeqCst);
        async { Ok(()) }.boxed()
    }
    fn resume(&self) -> futures_util::future::BoxFuture<'static, Result<(), Error>> {
        async { Ok(()) }.boxed()
    }
    fn stop(&self) -> futures_util::future::BoxFuture<'static, Result<(), Error>> {
        async { Ok(()) }.boxed()
    }
    fn release_staging(&self) -> Result<(), Error> {
        Ok(())
    }
}

/// Each open takes the next `(clock origin, chunks of audio before it stops)`.
#[derive(Default)]
struct Helpers {
    runs: StdMutex<Vec<(f64, usize)>>,
    controls: StdMutex<Vec<Arc<Control>>>,
}

impl MeetingCaptureEngine for Helpers {
    fn availability(&self) -> EngineAvailability {
        EngineAvailability::Available {
            selects_microphone: false,
        }
    }

    fn calls_in_progress(&self) -> Result<Vec<CallApp>, Error> {
        Ok(vec![])
    }

    fn open(&self, request: MeetingCaptureRequest) -> Result<MeetingCapture, Error> {
        let (origin, chunks) = self.runs.lock().unwrap().remove(0);
        let control = Arc::new(Control::default());
        self.controls.lock().unwrap().push(control.clone());
        let ready = CaptureEvent::ChannelReady {
            channel: CaptureChannel::Mic,
            device: None,
        };
        let audio = CaptureFrame {
            raw_mic: Arc::from(vec![0.5; request.config.chunk_size]),
            raw_speaker: Arc::from(vec![0.5; request.config.chunk_size]),
            aec_mic: None,
        };
        let events = std::iter::once(ready)
            .chain(std::iter::repeat_with(move || CaptureEvent::Frame(audio.clone())).take(chunks))
            .map(Ok);
        Ok(MeetingCapture {
            stream: CaptureStream::with_events(stream::iter(events.collect::<Vec<_>>())),
            scope: CaptureScope::System,
            provenance: CaptureProvenance {
                engine: CaptureEngine::Helper,
                source_sample_rate: NATIVE_SAMPLE_RATE,
                mic: MicProcessing::VoiceProcessed,
            },
            events: Box::pin(stream::empty()),
            control,
            clock_origin: Some(origin),
        })
    }
}

struct Audio(Arc<Helpers>);

impl AudioProvider for Audio {
    fn open_capture(&self, _: CaptureConfig) -> Result<CaptureStream, Error> {
        panic!("in-process")
    }
    fn open_speaker_capture(&self, _: u32, _: usize) -> Result<CaptureStream, Error> {
        panic!("in-process")
    }
    fn open_mic_capture(
        &self,
        _: Option<String>,
        _: u32,
        _: usize,
    ) -> Result<CaptureStream, Error> {
        panic!("in-process")
    }
    fn default_device_name(&self) -> String {
        "Built-in".into()
    }
    fn list_mic_devices(&self) -> Vec<String> {
        vec![]
    }
    fn play_silence(&self) -> std::sync::mpsc::Sender<()> {
        std::sync::mpsc::channel().0
    }
    fn play_bytes(&self, _: &'static [u8]) -> std::sync::mpsc::Sender<()> {
        std::sync::mpsc::channel().0
    }
    fn probe_mic(&self, _: Option<String>) -> Result<(), Error> {
        Ok(())
    }
    fn probe_speaker(&self) -> Result<(), Error> {
        Ok(())
    }
    fn meeting_engine(&self) -> Option<Arc<dyn MeetingCaptureEngine>> {
        Some(self.0.clone())
    }
}

type Setup = (
    tempfile::TempDir,
    Arc<MeetingRuntime>,
    Arc<Helpers>,
    Arc<MeetingAudioRouter>,
    CaptureIdentity,
);

fn setup(runs: &[(f64, usize)]) -> Setup {
    let dir = tempfile::tempdir().unwrap();
    let runtime = MeetingRuntime::new(dir.path().join("meeting-capture"));
    let helpers = Arc::new(Helpers::default());
    *helpers.runs.lock().unwrap() = runs.to_vec();
    let router = MeetingAudioRouter::new(Arc::new(Audio(helpers.clone())), runtime.clone());
    let capture = runtime
        .begin("acct", "session", LifecycleOwner::App)
        .unwrap();
    (dir, runtime, helpers, router, capture)
}

fn open(router: &MeetingAudioRouter) -> CaptureStream {
    router
        .open_capture(CaptureConfig {
            sample_rate: RATE,
            chunk_size: CHUNK,
            mic_device: None,
            enable_aec: false,
        })
        .unwrap()
}

/// Opens one helper per run and returns for each the
/// recording position (in chunks) of its first captured audio and the position after it.
async fn record(runs: &[(f64, usize)]) -> Vec<(usize, usize)> {
    let (_dir, _runtime, _helpers, router, _capture) = setup(runs);

    let mut position = 0;
    let mut heard = Vec::new();
    for _ in runs {
        let mut stream = open(&router);
        assert!(stream.keeps_own_clock());
        // Ready comes first, so the listener counts the silence after it as a live capture.
        assert!(matches!(
            stream.next_event().await,
            Some(Ok(CaptureEvent::ChannelReady { .. }))
        ));
        let mut first = None;
        while let Some(event) = stream.next_event().await {
            match event.unwrap() {
                CaptureEvent::Frame(_) => {
                    first.get_or_insert(position);
                }
                CaptureEvent::Gap(gap) => {
                    assert!(
                        gap.raw_mic
                            .iter()
                            .chain(gap.raw_speaker.iter())
                            .all(|s| *s == 0.0)
                    );
                }
                _ => continue,
            }
            position += 1;
        }
        heard.push((first.unwrap(), position));
    }
    heard
}

// One chunk is 0.1 s: an origin 3 s after the first belongs at chunk 30.

#[tokio::test]
async fn a_restart_gap_is_silence() {
    let heard = record(&[(100.0, 10), (103.0, 5)]).await;
    assert_eq!(heard, [(0, 10), (30, 35)]);
}

#[tokio::test]
async fn several_gaps_do_not_add_up_errors() {
    let heard = record(&[(100.0, 10), (102.02, 10), (105.04, 10), (110.0, 1)]).await;
    assert_eq!(heard, [(0, 10), (20, 30), (50, 60), (100, 101)]);
}

#[tokio::test]
async fn a_gap_longer_than_a_saved_part_is_kept_whole() {
    let heard = record(&[(100.0, 550), (190.0, 5)]).await;
    assert_eq!(heard, [(0, 550), (900, 905)]);
}

#[tokio::test]
async fn a_helper_restarted_during_a_pause_keeps_nothing_until_the_resume() {
    let (_dir, runtime, helpers, router, capture) = setup(&[(100.0, 1), (104.0, 4)]);
    let mut first = open(&router);
    while first.next_event().await.is_some() {}
    runtime.set_paused(&capture, true).unwrap();
    let mut stream = open(&router);
    assert_eq!(
        helpers.controls.lock().unwrap()[1]
            .paused
            .load(Ordering::SeqCst),
        1
    );
    // Ready, the 39 chunks nobody recorded, then two chunks the helper heard while still paused.
    for _ in 0..1 + 39 + 2 {
        let event = stream.next_event().await.unwrap().unwrap();
        assert!(!matches!(event, CaptureEvent::Frame(_)));
        if let CaptureEvent::Gap(gap) = event {
            assert!(
                gap.raw_mic
                    .iter()
                    .chain(gap.raw_speaker.iter())
                    .all(|s| *s == 0.0)
            );
        }
    }
    runtime.set_paused(&capture, false).unwrap();
    for _ in 0..2 {
        assert!(matches!(
            stream.next_event().await,
            Some(Ok(CaptureEvent::Frame(_)))
        ));
    }
    assert!(stream.next_event().await.is_none());
}
