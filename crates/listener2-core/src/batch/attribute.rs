//! A hosted provider hears a stereo capture (mic left, system audio right)
//! downmixed, so its words say nothing about who spoke. This puts each word
//! back on the side that was clearly louder while it was spoken: channel 0
//! (the user's mic) or channel 1 (the far end of a call), so labels and the
//! bleed pass work as they do for channel-split captures.

use speech_interface::batch::Response;
use takeaway_audio_utils::Source;

use super::BatchParams;
use super::diarize::is_local_batch;
use crate::batch::TARGET_SAMPLE_RATE;

const FRAMES_PER_SECOND: usize = 100;
const FRAME_SAMPLES: usize = TARGET_SAMPLE_RATE as usize / FRAMES_PER_SECOND;
/// Double-talk, or speaker echo with echo cancellation off, puts one voice on
/// both sides; a word only moves to the system side when it is clearly louder
/// there, and anything closer stays on the mic.
const MARGIN_DB: f64 = 6.0;
const MIC_CHANNEL: i32 = 0;
const SYSTEM_CHANNEL: i32 = 1;

pub(super) async fn attribute_mixed_channels(
    params: &BatchParams,
    listen_params: &speech_interface::ListenParams,
    response: &mut Response,
) {
    if listen_params.channels != 2 || is_local_batch(params) {
        return;
    }
    let [channel] = response.results.channels.as_slice() else {
        return;
    };
    // Providers that already say which side a word came from keep their answer.
    if channel
        .alternatives
        .iter()
        .flat_map(|alternative| &alternative.words)
        .any(|word| word.channel == SYSTEM_CHANNEL)
    {
        return;
    }
    let path = params.file_path.clone();
    let energy = match tokio::task::spawn_blocking(move || side_energy(&path)).await {
        Ok(Ok(energy)) => energy,
        Ok(Err(_)) | Err(_) => {
            tracing::warn!(
                error.type = "channel_attribution_failed",
                "channel_attribution_failed"
            );
            return;
        }
    };
    let several_participants = listen_params.num_speakers.is_some_and(|count| count >= 2)
        || listen_params.min_speakers.is_some_and(|count| count >= 2);
    attribute_words(response, &energy, several_participants);
}

/// Energy per 10 ms frame of the mic and system sides of a stereo recording.
fn side_energy(path: &str) -> Result<[Vec<f64>; 2], String> {
    let source = takeaway_audio_utils::source_from_path(path).map_err(|e| e.to_string())?;
    if u16::from(source.channels()) != 2 {
        return Err("not a two-channel recording".to_string());
    }
    let mut energy = [Vec::new(), Vec::new()];
    let mut filled = 0usize;
    takeaway_audio_utils::for_each_resampled_channel_block::<_, takeaway_audio_utils::Error>(
        source,
        TARGET_SAMPLE_RATE,
        |channels| {
            for (mic, system) in channels[0].iter().zip(channels[1]) {
                if filled == 0 {
                    energy[0].push(0.0);
                    energy[1].push(0.0);
                }
                *energy[0].last_mut().unwrap() += f64::from(mic * mic);
                *energy[1].last_mut().unwrap() += f64::from(system * system);
                filled = (filled + 1) % FRAME_SAMPLES;
            }
            Ok(())
        },
    )
    .map_err(|e| e.to_string())?;
    Ok(energy)
}

fn attribute_words(
    response: &mut Response,
    energy: &[Vec<f64>; 2],
    several_participants: bool,
) -> bool {
    let window = |values: &[f64], start: f64, end: f64| {
        let from = ((start.max(0.0) * FRAMES_PER_SECOND as f64) as usize).min(values.len());
        let to = ((end.max(start) * FRAMES_PER_SECOND as f64).ceil() as usize)
            .max(from + 1)
            .min(values.len());
        values[from..to].iter().sum::<f64>()
    };
    let words = response
        .results
        .channels
        .iter_mut()
        .flat_map(|channel| channel.alternatives.iter_mut())
        .flat_map(|alternative| alternative.words.iter_mut());
    let sides: Vec<_> = words
        .map(|word| {
            let mic = window(&energy[0], word.start, word.end);
            let system = window(&energy[1], word.start, word.end);
            let louder_system = 10.0 * ((system + 1e-12) / (mic + 1e-12)).log10() >= MARGIN_DB;
            (word, louder_system)
        })
        .collect();
    // A silent system side with several people expected is a room sharing the
    // mic; the provider's own speaker split is the better answer there.
    if several_participants && !sides.iter().any(|(_, louder_system)| *louder_system) {
        return false;
    }
    for (word, louder_system) in sides {
        word.channel = if louder_system {
            SYSTEM_CHANNEL
        } else {
            MIC_CHANNEL
        };
    }
    true
}

#[cfg(test)]
mod tests {
    use speech_interface::batch::{Alternatives, Channel, Response, Results, Word};

    use super::*;

    fn word(text: &str, start: f64, end: f64) -> Word {
        Word {
            word: text.to_string(),
            start,
            end,
            confidence: 1.0,
            channel: 2,
            speaker: Some(0),
            punctuated_word: Some(text.to_string()),
        }
    }

    fn response(words: Vec<Word>) -> Response {
        Response {
            metadata: serde_json::json!({}),
            results: Results {
                channels: vec![Channel {
                    alternatives: vec![Alternatives {
                        transcript: String::new(),
                        confidence: 1.0,
                        words,
                    }],
                }],
            },
        }
    }

    /// One second each of: speech on the mic only, on the system side only,
    /// then on both at the same level.
    fn stereo_fixture() -> tempfile::NamedTempFile {
        let file = tempfile::Builder::new().suffix(".wav").tempfile().unwrap();
        let spec = hound::WavSpec {
            channels: 2,
            sample_rate: TARGET_SAMPLE_RATE,
            bits_per_sample: 32,
            sample_format: hound::SampleFormat::Float,
        };
        let mut writer = hound::WavWriter::create(file.path(), spec).unwrap();
        let rate = TARGET_SAMPLE_RATE as usize;
        for i in 0..rate * 3 {
            let tone = 0.3 * (i as f32 * 0.07).sin();
            let (mic, system) = match i / rate {
                0 => (tone, 0.0),
                1 => (0.0, tone),
                _ => (tone, tone),
            };
            writer.write_sample(mic).unwrap();
            writer.write_sample(system).unwrap();
        }
        writer.finalize().unwrap();
        file
    }

    fn channels(response: &Response) -> Vec<i32> {
        response.results.channels[0].alternatives[0]
            .words
            .iter()
            .map(|word| word.channel)
            .collect()
    }

    #[test]
    fn hosted_mixed_words_are_attributed_to_the_louder_channel() {
        let fixture = stereo_fixture();
        let energy = side_energy(fixture.path().to_str().unwrap()).unwrap();
        let mut hosted = response(vec![
            word("mine", 0.1, 0.9),
            word("theirs", 1.1, 1.9),
            word("both", 2.1, 2.9),
        ]);

        assert!(attribute_words(&mut hosted, &energy, true));
        assert_eq!(channels(&hosted), [0, 1, 0]);
    }

    #[test]
    fn shared_room_mic_keeps_the_provider_channels() {
        let fixture = stereo_fixture();
        let energy = side_energy(fixture.path().to_str().unwrap()).unwrap();
        let mut room = response(vec![word("hello", 0.1, 0.5), word("there", 0.5, 0.9)]);

        assert!(!attribute_words(&mut room, &energy, true));
        assert_eq!(channels(&room), [2, 2]);
        // A solo memo has nobody else to be: its words are the user's.
        assert!(attribute_words(&mut room, &energy, false));
        assert_eq!(channels(&room), [0, 0]);
    }

    #[test]
    fn mixed_hosted_echo_copy_is_suppressed_after_channel_attribution() {
        // The guest speaks on the system side from 1.0 s; the speaker echo of
        // it reaches the mic from 1.4 s and the provider transcribes both.
        let mut energy = [vec![0.0; 200], vec![0.0; 200]];
        energy[1][100..140].fill(1.0);
        energy[0][140..180].fill(1.0);
        let mut hosted = response(
            ["Sorry", "for", "the", "delay"]
                .iter()
                .cycle()
                .take(8)
                .enumerate()
                .map(|(i, text)| word(text, 1.0 + i as f64 * 0.1, 1.1 + i as f64 * 0.1))
                .collect(),
        );

        assert!(attribute_words(&mut hosted, &energy, true));
        super::super::bleed::suppress_cross_channel_bleed(&mut hosted);
        let kept: Vec<_> = hosted.results.channels[0].alternatives[0]
            .words
            .iter()
            .map(|word| (word.word.as_str(), word.channel))
            .collect();
        assert_eq!(kept, [("Sorry", 1), ("for", 1), ("the", 1), ("delay", 1)]);
    }
}
