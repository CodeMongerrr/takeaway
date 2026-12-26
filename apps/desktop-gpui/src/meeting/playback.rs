use std::num::{NonZeroU16, NonZeroU32};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, mpsc};
use std::time::Duration;

use desktop_runtime::{Result, ServiceError};
use rodio::Player;
use takeaway_audio_utils::{Source, open_default_playback_sink, source_from_path};

use super::model::failure;

pub const RATES: [f32; 9] = [0.5, 0.75, 1., 1.25, 1.5, 1.75, 2., 2.5, 3.];
const MAX_PEAKS: usize = 4096;

pub(crate) struct Centered<S>(pub S);

impl<S: Source> Iterator for Centered<S> {
    type Item = f32;

    fn next(&mut self) -> Option<Self::Item> {
        let channels = usize::from(self.0.channels().get());
        takeaway_audio_utils::mono_frames(&mut self.0, channels).next()
    }
}

impl<S: Source> Source for Centered<S> {
    fn current_span_len(&self) -> Option<usize> {
        self.0
            .current_span_len()
            .map(|samples| samples / usize::from(self.0.channels().get()))
    }
    fn channels(&self) -> NonZeroU16 {
        NonZeroU16::MIN
    }
    fn sample_rate(&self) -> NonZeroU32 {
        self.0.sample_rate()
    }
    fn total_duration(&self) -> Option<Duration> {
        self.0.total_duration()
    }
    fn try_seek(
        &mut self,
        position: Duration,
    ) -> std::result::Result<(), rodio::source::SeekError> {
        self.0.try_seek(position)
    }
}

pub enum Command {
    Open(PathBuf),
    Play,
    Pause,
    /// Back to the start, releasing the output device until the next play.
    Stop,
    Seek(Duration),
    Rate(f32),
}

#[derive(Clone, Default)]
pub struct Snapshot {
    pub path: Option<PathBuf>,
    pub playing: bool,
    pub position: Duration,
    pub duration: Duration,
    pub rate: f32,
    pub waveform: Arc<[[f32; 2]]>,
    pub error: Option<ServiceError>,
    pub revision: u64,
}

#[derive(Clone)]
pub struct Playback {
    commands: mpsc::SyncSender<Command>,
    state: Arc<Mutex<Snapshot>>,
}

/// The audio player state: `stopped` at the start or end, `paused` in between.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum State {
    Playing,
    Paused,
    Stopped,
}

impl Snapshot {
    pub fn state(&self) -> State {
        if self.playing {
            State::Playing
        } else if self.position.is_zero() || self.position >= self.duration {
            State::Stopped
        } else {
            State::Paused
        }
    }
}

impl Playback {
    pub fn spawn() -> Result<Self> {
        let (commands, receiver) = mpsc::sync_channel(16);
        let state = Arc::new(Mutex::new(Snapshot {
            rate: 1.,
            ..Snapshot::default()
        }));
        let shared = state.clone();
        std::thread::Builder::new()
            .name("meeting-playback".into())
            .spawn(move || {
                let mut player: Option<Player> = None;
                let mut device = None;
                loop {
                    // Only playing audio has a position to track; otherwise sleep until a command.
                    let playing = player
                        .as_ref()
                        .is_some_and(|sink| !sink.is_paused() && !sink.empty());
                    let command = if playing {
                        receiver.recv_timeout(Duration::from_millis(100))
                    } else {
                        receiver
                            .recv()
                            .map_err(|_| mpsc::RecvTimeoutError::Disconnected)
                    };
                    // Opening only decodes; the output device connects on first play, so
                    // viewing a note never holds an audio device.
                    let mut connect = |player: &mut Option<Player>| -> Result<()> {
                        if player.is_some() {
                            return Ok(());
                        }
                        let (path, position, rate) = {
                            let state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                            (state.path.clone(), state.position, state.rate)
                        };
                        let path = path.ok_or_else(|| failure("No playable audio is loaded."))?;
                        let stream = open_default_playback_sink().map_err(failure)?;
                        let sink = Player::connect_new(stream.mixer());
                        sink.pause();
                        sink.append(Centered(source_from_path(&path).map_err(failure)?));
                        sink.set_speed(rate);
                        if !position.is_zero() {
                            sink.try_seek(position).map_err(failure)?;
                        }
                        *player = Some(sink);
                        device = Some(stream);
                        Ok(())
                    };
                    let result = match command {
                        Ok(Command::Open(path)) => {
                            if let Some(player) = player.take() {
                                player.stop();
                            }
                            device = None;
                            load(&shared, path, decode_waveform)
                        }
                        Ok(Command::Play) => connect(&mut player).and_then(|()| {
                            let Some(sink) = &player else {
                                return Ok(());
                            };
                            if sink.empty() {
                                let path = shared
                                    .lock()
                                    .unwrap_or_else(|poison| poison.into_inner())
                                    .path
                                    .clone()
                                    .ok_or_else(|| failure("No audio loaded."))?;
                                sink.append(Centered(source_from_path(path).map_err(failure)?));
                            }
                            sink.play();
                            Ok(())
                        }),
                        Ok(Command::Pause) => {
                            if let Some(sink) = &player {
                                sink.pause();
                            }
                            Ok(())
                        }
                        Ok(Command::Stop) => {
                            if let Some(player) = player.take() {
                                player.stop();
                            }
                            device = None;
                            let mut state =
                                shared.lock().unwrap_or_else(|poison| poison.into_inner());
                            state.position = Duration::ZERO;
                            state.playing = false;
                            state.revision += 1;
                            Ok(())
                        }
                        Ok(Command::Seek(position)) => match &player {
                            Some(sink) => sink.try_seek(position).map_err(failure),
                            None => {
                                let mut state =
                                    shared.lock().unwrap_or_else(|poison| poison.into_inner());
                                if state.path.is_some() {
                                    state.position = position.min(state.duration);
                                    state.revision += 1;
                                    Ok(())
                                } else {
                                    Err(failure("No playable audio is loaded."))
                                }
                            }
                        },
                        Ok(Command::Rate(rate)) if RATES.contains(&rate) => {
                            if let Some(sink) = &player {
                                sink.set_speed(rate);
                            }
                            let mut state =
                                shared.lock().unwrap_or_else(|poison| poison.into_inner());
                            state.rate = rate;
                            state.revision += 1;
                            Ok(())
                        }
                        Ok(Command::Rate(_)) => Err(failure("Unsupported playback rate.")),
                        Err(mpsc::RecvTimeoutError::Timeout) => Ok(()),
                        Err(mpsc::RecvTimeoutError::Disconnected) => break,
                    };
                    let mut state = shared.lock().unwrap_or_else(|poison| poison.into_inner());
                    if let Some(sink) = &player {
                        let position = if sink.empty() {
                            state.duration
                        } else {
                            sink.get_pos()
                        };
                        let playing = !sink.is_paused() && !sink.empty();
                        if state.position != position || state.playing != playing {
                            state.position = position.min(state.duration);
                            state.playing = playing;
                            state.revision += 1;
                        }
                    }
                    if let Err(error) = result {
                        state.error = Some(error);
                        state.revision += 1;
                    }
                }
                drop(device);
            })
            .map_err(failure)?;
        Ok(Self { commands, state })
    }

    pub fn send(&self, command: Command) -> Result<()> {
        self.commands
            .try_send(command)
            .map_err(|error| match error {
                mpsc::TrySendError::Full(_) => ServiceError::Busy,
                mpsc::TrySendError::Disconnected(_) => ServiceError::Closed,
            })
    }

    pub fn snapshot(&self) -> Snapshot {
        self.state
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .clone()
    }

    #[cfg(test)]
    pub(crate) fn test_channel() -> (Self, mpsc::Receiver<Command>) {
        let (commands, receiver) = mpsc::sync_channel(16);
        let state = Arc::new(Mutex::new(Snapshot {
            rate: 1.,
            ..Snapshot::default()
        }));
        (Self { commands, state }, receiver)
    }
}

/// Reads a recording into `shared`.
fn load(
    shared: &Mutex<Snapshot>,
    path: PathBuf,
    decode: impl FnOnce(&std::path::Path) -> Result<(Arc<[[f32; 2]]>, Duration)>,
) -> Result<()> {
    let lock = || shared.lock().unwrap_or_else(|poison| poison.into_inner());
    {
        let mut state = lock();
        *state = Snapshot {
            rate: 1.,
            revision: state.revision + 1,
            ..Snapshot::default()
        };
    }
    // Reading a long recording through takes a while: show the length it states until then.
    let header = source_from_path(&path)
        .ok()
        .and_then(|source| source.total_duration());
    {
        let mut state = lock();
        state.duration = header.unwrap_or_default();
        state.revision += 1;
    }
    let (waveform, decoded) = decode(&path).inspect_err(|_| {
        let mut state = lock();
        state.duration = Duration::ZERO;
        state.revision += 1;
    })?;
    let duration = shown_duration(decoded, || header);
    let mut state = lock();
    state.duration = duration;
    state.waveform = waveform;
    state.path = Some(path.clone());
    state.error = None;
    state.revision += 1;
    Ok(())
}

pub fn decode_waveform(path: &std::path::Path) -> Result<(Arc<[[f32; 2]]>, Duration)> {
    let mut decoder = source_from_path(path).map_err(failure)?;
    let channels = u16::from(decoder.channels()) as usize;
    let rate = u32::from(decoder.sample_rate()) as u64;
    if channels == 0 || rate == 0 {
        return Err(failure("Invalid audio metadata."));
    }
    let mut peaks: Vec<[f32; 2]> = Vec::with_capacity(MAX_PEAKS);
    let mut frames = 0_u64;
    let mut bucket_width = (rate / 100).max(1);
    let mut in_bucket = 0;
    let mut peak = [0_f32; 2];
    while let Some(first) = decoder.next() {
        peak[0] = peak[0].max(first.abs());
        if channels == 1 {
            peak[1] = peak[0];
        }
        for channel in 1..channels {
            let value = decoder
                .next()
                .ok_or_else(|| failure("Truncated audio frame."))?;
            peak[channel.min(1)] = peak[channel.min(1)].max(value.abs());
        }
        frames += 1;
        in_bucket += 1;
        if in_bucket == bucket_width {
            peaks.push(peak);
            peak = [0., 0.];
            in_bucket = 0;
            if peaks.len() == MAX_PEAKS {
                for index in 0..MAX_PEAKS / 2 {
                    peaks[index] = [
                        peaks[index * 2][0].max(peaks[index * 2 + 1][0]),
                        peaks[index * 2][1].max(peaks[index * 2 + 1][1]),
                    ];
                }
                peaks.truncate(MAX_PEAKS / 2);
                bucket_width *= 2;
            }
        }
    }
    if in_bucket != 0 {
        peaks.push(peak);
    }
    let maximum = peaks.iter().flatten().copied().fold(0_f32, f32::max);
    if maximum > 0. {
        for peak in &mut peaks {
            for value in peak {
                *value = (*value / maximum).clamp(0., 1.);
            }
        }
    }
    Ok((
        peaks.into(),
        Duration::from_secs_f64(frames as f64 / rate as f64),
    ))
}

/// The decoder ends quietly on a bad first packet; the container's length then stands in so
/// the player doesn't read 00:00 for a recording that has audio. Playback only: capture
/// appends at the frame-exact length, so it keeps `decode_waveform`'s own.
fn shown_duration(decoded: Duration, container: impl FnOnce() -> Option<Duration>) -> Duration {
    if decoded.is_zero() {
        container().unwrap_or_default()
    } else {
        decoded
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for_revision(playback: &Playback, previous: u64) -> Snapshot {
        let deadline = std::time::Instant::now() + Duration::from_secs(2);
        loop {
            let snapshot = playback.snapshot();
            if snapshot.revision > previous {
                return snapshot;
            }
            assert!(
                std::time::Instant::now() < deadline,
                "timed out waiting for playback revision past {previous}"
            );
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    #[test]
    fn playback_applies_all_supported_rates_through_3x_and_rejects_unsupported() {
        let playback = Playback::spawn().unwrap();
        assert_eq!(playback.snapshot().rate, 1.);

        for rate in RATES {
            let previous = playback.snapshot().revision;
            playback.send(Command::Rate(rate)).unwrap();
            let snapshot = wait_for_revision(&playback, previous);
            assert_eq!(snapshot.rate, rate);
            assert!(snapshot.error.is_none());
        }

        let previous = playback.snapshot().revision;
        playback.send(Command::Rate(4.)).unwrap();
        let snapshot = wait_for_revision(&playback, previous);
        assert_eq!(snapshot.rate, 3.);
        assert!(snapshot.error.is_some());

        let (mixer, _source) =
            rodio::mixer::mixer(NonZeroU16::MIN, NonZeroU32::new(16_000).unwrap());
        let player = Player::connect_new(&mixer);
        player.set_speed(3.);
        assert_eq!(player.speed(), 3.);
    }

    #[test]
    fn an_idle_player_still_stops_and_seeks_at_once() {
        let playback = Playback::spawn().unwrap();
        // Nothing plays, so the thread is parked in recv() rather than polling.
        std::thread::sleep(Duration::from_millis(250));
        for command in [Command::Seek(Duration::from_secs(1)), Command::Stop] {
            let previous = playback.snapshot().revision;
            let sent = std::time::Instant::now();
            playback.send(command).unwrap();
            wait_for_revision(&playback, previous);
            assert!(sent.elapsed() < Duration::from_millis(500));
        }
    }

    #[test]
    fn a_recording_shows_its_length_before_it_has_been_read_through() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("audio.wav");
        let spec = hound::WavSpec {
            channels: 1,
            sample_rate: 16_000,
            bits_per_sample: 16,
            sample_format: hound::SampleFormat::Int,
        };
        let mut writer = hound::WavWriter::create(&path, spec).unwrap();
        for sample in 0..3 * 16_000 {
            writer.write_sample((sample % 100) as i16).unwrap();
        }
        writer.finalize().unwrap();

        let shared = Mutex::new(Snapshot::default());
        let length = || shared.lock().unwrap().duration;
        load(&shared, path.clone(), |path| {
            assert_eq!(length(), Duration::from_secs(3));
            decode_waveform(path)
        })
        .unwrap();
        assert_eq!(length(), Duration::from_secs(3));
        assert!(!shared.lock().unwrap().waveform.is_empty());

        // One that can't be read after all shows no length.
        load(&shared, path, |_| Err(failure("unreadable"))).unwrap_err();
        assert_eq!(length(), Duration::ZERO);
    }

    #[test]
    fn an_mp3_states_its_length_without_being_read_through() {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../crates/data/src/english_1/audio.mp3");
        let stated = source_from_path(&path).unwrap().total_duration().unwrap();
        let (_, read) = decode_waveform(&path).unwrap();
        assert!(
            stated.abs_diff(read) < Duration::from_secs(1),
            "{stated:?} {read:?}"
        );
    }

    #[test]
    fn zero_decoded_frames_fall_back_to_the_container_length() {
        let header = || Some(Duration::from_secs(404));
        assert_eq!(
            shown_duration(Duration::ZERO, header),
            Duration::from_secs(404)
        );
        assert_eq!(shown_duration(Duration::ZERO, || None), Duration::ZERO);
        // Decoded frames are exact, so they win whenever there are any.
        assert_eq!(
            shown_duration(Duration::from_secs(2), header),
            Duration::from_secs(2)
        );
    }
}
