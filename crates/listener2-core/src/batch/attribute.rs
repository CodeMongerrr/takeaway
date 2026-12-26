//! A hosted provider hears a stereo capture (mic left, system audio right)
//! downmixed, so its words say nothing about who spoke. This puts each word
//! back on the side that was clearly louder while it was spoken: channel 0
//! (the user's mic) or channel 1 (the far end of a call), so labels and the
//! bleed pass work as they do for channel-split captures.

use speech_interface::batch::{Response, Word};
use takeaway_audio_utils::Source;

use super::BatchParams;
use super::diarize::is_local_batch;
use crate::batch::TARGET_SAMPLE_RATE;

const FRAMES_PER_SECOND: usize = 100;
const FRAME_SAMPLES: usize = TARGET_SAMPLE_RATE as usize / FRAMES_PER_SECOND;
/// Double-talk, or speaker echo with echo cancellation off, puts one voice on
/// both sides. A word moves to the system side when it is this much louder there,
/// or when the mic is no more than this above the echo to expect.
const MARGIN_DB: f64 = 6.0;
/// A mic quieter than this holds nobody's voice, so it never wins a word of a call.
const SILENT_DB: f64 = -60.0;
/// The user's own voice; echo left after cancellation mostly stays under it.
const SPEECH_DB: f64 = -45.0;
/// Echo is judged only after the other side has talked for this many frames (5 s).
const ECHO_FRAMES: usize = 5 * FRAMES_PER_SECOND;
/// The longest pause between two words of one sentence.
const SENTENCE_GAP_SECS: f64 = 1.0;
/// A word this close behind the one before it was said in the same breath.
const TRAILING_GAP_SECS: f64 = 0.3;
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

/// How much louder than the call's own sound its echo is on the mic, in dB: a low value (the
/// 20th percentile) while the other side talks, so the user's own talking barely raises it.
/// `None` until there is enough of that to tell, or when it says the mic is the louder one:
/// that is not known to be echo, and no word moves unsure.
// shortcut: echo louder on the mic than in the call's own sound stays with the user.
fn echo_gain(energy: &[Vec<f64>; 2]) -> Option<f64> {
    let speech = FRAME_SAMPLES as f64 * 10f64.powf(SPEECH_DB / 10.0);
    let mut gains: Vec<f64> = energy[0]
        .iter()
        .zip(&energy[1])
        .filter(|(_, system)| **system >= speech)
        .map(|(mic, system)| 10.0 * ((mic + 1e-12) / system).log10())
        .collect();
    if gains.len() < ECHO_FRAMES {
        return None;
    }
    let low = gains.len() / 5;
    let gain = *gains.select_nth_unstable_by(low, f64::total_cmp).1;
    (gain <= 0.0).then_some(gain)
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
        let frames = &values[from..to];
        frames.iter().sum::<f64>() / (frames.len().max(1) * FRAME_SAMPLES) as f64
    };
    let db = |power: f64| 10.0 * (power + 1e-12).log10();
    let echo_gain = echo_gain(energy);
    let words = response
        .results
        .channels
        .iter_mut()
        .flat_map(|channel| channel.alternatives.iter_mut())
        .flat_map(|alternative| alternative.words.iter_mut());
    let mut sides: Vec<_> = words
        .map(|word| {
            let mic = db(window(&energy[0], word.start, word.end));
            let system = db(window(&energy[1], word.start, word.end));
            // Speakers: a mic no louder than the echo to expect holds only the other side.
            let echo = system >= SPEECH_DB
                && echo_gain.is_some_and(|gain| mic - system < gain + MARGIN_DB);
            let louder_system = echo || system - mic >= MARGIN_DB;
            let clearly_mic = !echo && mic >= SPEECH_DB && mic - system >= MARGIN_DB;
            (
                word,
                louder_system,
                mic < SILENT_DB,
                clearly_mic,
                mic >= SPEECH_DB,
            )
        })
        .collect();
    // A silent system side with several people expected is a room sharing the
    // mic; the provider's own speaker split is the better answer there.
    let a_call = sides.iter().any(|side| side.1);
    if several_participants && !a_call {
        return false;
    }
    if a_call {
        for side in &mut sides {
            side.1 |= side.2;
        }
        // A word the mic does not clearly own stays in the other side's sentence
        // beside it: forwards for sentence ends, backwards for sentence starts.
        for i in 1..sides.len() {
            join_sentence(&mut sides, i, i - 1);
        }
        for i in (1..sides.len()).rev() {
            join_sentence(&mut sides, i - 1, i);
        }
        for i in 1..sides.len() {
            keep_trailing_word(&mut sides, i);
        }
    }
    for (word, louder_system, ..) in sides {
        word.channel = if louder_system {
            SYSTEM_CHANNEL
        } else {
            MIC_CHANNEL
        };
    }
    true
}

/// `(word, on the system side, silent mic, clearly the mic, the mic is speaking)`
type Side<'a> = (&'a mut Word, bool, bool, bool, bool);

fn join_sentence(sides: &mut [Side<'_>], word: usize, neighbour: usize) {
    let (this, other) = (&sides[word], &sides[neighbour]);
    let gap = (this.0.start - other.0.end).max(other.0.start - this.0.end);
    if !this.3 && other.1 && this.0.speaker == other.0.speaker && gap <= SENTENCE_GAP_SECS {
        sides[word].1 = true;
    }
}

/// The other side starting up over the user's last word is louder for that word alone, and the
/// word is still the end of the user's sentence. One the provider gave another voice, one after a
/// finished sentence, and one that carries on into the other side's words all stay over there.
fn keep_trailing_word(sides: &mut [Side<'_>], word: usize) {
    let (before, this) = (&sides[word - 1], &sides[word]);
    let speaker = this.0.speaker;
    let carries_on = sides.get(word + 1).is_some_and(|next| {
        next.1 && next.0.speaker == speaker && next.0.start - this.0.end <= SENTENCE_GAP_SECS
    });
    let finished = before
        .0
        .punctuated_word
        .as_deref()
        .is_some_and(|text| text.ends_with(['.', '?', '!', '।', '—']));
    if this.1
        && this.4
        && !before.1
        && before.3
        && before.0.speaker == speaker
        && this.0.start - before.0.end <= TRAILING_GAP_SECS
        && !finished
        && !carries_on
    {
        sides[word].1 = false;
    }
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
            Word {
                speaker: Some(1),
                ..word("both", 2.1, 2.9)
            },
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

    /// Frame energy of a level in dBFS.
    fn level(db: f64) -> f64 {
        10f64.powf(db / 10.0) * FRAME_SAMPLES as f64
    }

    /// The guest talks from 1 s to 3 s; `mic` sets levels for spans of seconds.
    fn call(mic: &[(f64, f64, f64)]) -> [Vec<f64>; 2] {
        let mut energy = [vec![0.0; 500], vec![0.0; 500]];
        energy[1][100..300].fill(level(-28.0));
        for &(from, to, db) in mic {
            energy[0][(from * 100.0) as usize..(to * 100.0) as usize].fill(level(db));
        }
        energy
    }

    fn said(text: &str, start: f64, speaker: usize) -> Word {
        Word {
            speaker: Some(speaker),
            ..word(text, start, start + 0.3)
        }
    }

    #[test]
    fn echo_in_the_other_sides_sentence_stays_with_it() {
        // Echo as loud as the system side on the first, a middle and the last word,
        // then a word where both sides are silent.
        let energy = call(&[(1.0, 1.3, -30.0), (1.8, 2.1, -30.0), (2.6, 2.9, -30.0)]);
        let mut hosted = response(vec![
            said("The", 1.0, 0),
            said("notes", 1.4, 0),
            said("are", 1.8, 0),
            said("all", 2.2, 0),
            said("done", 2.6, 0),
            said("about", 4.0, 0),
        ]);
        assert!(attribute_words(&mut hosted, &energy, true));
        assert_eq!(channels(&hosted), [1; 6]);
    }

    #[test]
    fn a_far_sentence_is_not_cut_by_its_echo_on_the_mic() {
        // Two words inside one sentence, and then the last word of a Hindi one.
        let shapes: [(&[&str], (f64, f64)); 2] = [
            (&["Pack", "the", "van.", "Red", "boxes."], (1.8, 2.5)),
            (&["अच्छा,", "चाय", "ठंडी", "हो", "गई।"], (2.6, 2.9)),
        ];
        for (sentence, (from, to)) in shapes {
            let energy = call(&[(from, to, -29.0)]);
            let mut hosted = response(
                sentence
                    .iter()
                    .enumerate()
                    .map(|(i, text)| said(text, 1.0 + i as f64 * 0.4, 0))
                    .collect(),
            );
            assert!(attribute_words(&mut hosted, &energy, true));
            assert_eq!(channels(&hosted), [SYSTEM_CHANNEL; 5]);
        }
    }

    #[test]
    fn the_users_own_yes_and_okay_stay_theirs() {
        // Speakers: "yes" over the guest, another voice. Headphones: "okay" in a pause.
        let energy = call(&[(1.8, 2.1, -20.0), (3.5, 3.8, -50.0)]);
        let mut hosted = response(vec![
            said("The", 1.0, 0),
            said("yes", 1.8, 1),
            said("notes", 2.2, 0),
            said("okay", 3.5, 1),
        ]);
        assert!(attribute_words(&mut hosted, &energy, true));
        assert_eq!(channels(&hosted), [1, 0, 1, 0]);
    }

    #[test]
    fn speaker_echo_closer_than_the_margin_is_still_the_other_side() {
        // The call talks for 10 s and its echo reaches the mic only 2 dB under it. The user
        // talks well over the echo at 5 s, and alone at 12 s.
        let mut energy = [vec![0.0; 1500], vec![0.0; 1500]];
        energy[1][0..1000].fill(level(-28.0));
        energy[0][0..1000].fill(level(-30.0));
        energy[0][500..530].fill(level(-18.0));
        energy[0][1200..1230].fill(level(-30.0));
        let mut hosted = response(vec![
            said("budget", 2.0, 0),
            said("wait", 5.0, 1),
            said("sorry", 12.0, 1),
        ]);
        assert!(attribute_words(&mut hosted, &energy, true));
        assert_eq!(channels(&hosted), [1, 0, 0]);
    }

    #[test]
    fn a_far_hum_under_a_talking_user_takes_none_of_their_words() {
        // Headphones: the call sends only a hum, and the user talks for more than half of it,
        // then for nearly all of it.
        for talking in [900, 1400] {
            let mut energy = [vec![level(-70.0); 1500], vec![level(-40.0); 1500]];
            energy[0][0..talking].fill(level(-25.0));
            let mut hosted = response(vec![said("budget", 2.0, 0)]);
            attribute_words(&mut hosted, &energy, false);
            assert_eq!(channels(&hosted), [0], "talking for {talking} frames");
        }
    }

    #[test]
    fn headphones_with_a_silent_mic_give_it_no_word() {
        // A far side too faint to be 6 dB over the mic's noise floor.
        let mut energy = call(&[(4.0, 4.5, -62.0)]);
        energy[1][400..450].fill(level(-58.0));
        let mut hosted = response(vec![said("The", 1.0, 0), said("bye", 4.1, 1)]);
        assert!(attribute_words(&mut hosted, &energy, true));
        assert_eq!(channels(&hosted), [1, 1]);
    }

    #[test]
    fn both_talking_at_once_keeps_each_voice() {
        // The user talks over the guest at about the same level.
        let energy = call(&[(1.5, 2.2, -28.0)]);
        let mut hosted = response(vec![
            said("The", 1.0, 0),
            said("wait", 1.5, 1),
            said("sorry", 1.9, 1),
            said("notes", 2.3, 0),
        ]);
        assert!(attribute_words(&mut hosted, &energy, true));
        assert_eq!(channels(&hosted), [1, 0, 0, 1]);
    }

    #[test]
    fn a_recording_with_no_call_sound_loses_no_word() {
        let mut energy = call(&[(1.0, 1.3, -30.0), (2.0, 2.3, -50.0)]);
        energy[1].fill(0.0);
        let words = || {
            response(vec![
                said("one", 1.0, 0),
                said("two", 2.0, 1),
                said("three", 4.0, 0),
            ])
        };
        // A solo memo: every word is the user's.
        let mut memo = words();
        assert!(attribute_words(&mut memo, &energy, false));
        super::super::bleed::suppress_cross_channel_bleed(&mut memo);
        assert_eq!(channels(&memo), [0, 0, 0]);
        // A room sharing the mic keeps the provider's speaker split.
        let mut room = words();
        assert!(!attribute_words(&mut room, &energy, true));
        super::super::bleed::suppress_cross_channel_bleed(&mut room);
        assert_eq!(channels(&room), [2, 2, 2]);
    }

    /// The user says "Just as we planned"; on "planned" the other side starts up, louder.
    fn talked_over_at_the_end() -> [Vec<f64>; 2] {
        let mut energy = [vec![level(-90.0); 300], vec![level(-90.0); 300]];
        energy[0][..100].fill(level(-30.0));
        energy[0][100..130].fill(level(-32.0));
        energy[1][100..230].fill(level(-22.0));
        energy
    }

    #[test]
    fn a_sentence_the_user_began_keeps_its_last_word() {
        let mut heard = response(vec![
            word("Just", 0.0, 0.3),
            word("as", 0.3, 0.6),
            word("we", 0.6, 1.0),
            word("planned", 1.0, 1.3),
        ]);
        assert!(attribute_words(
            &mut heard,
            &talked_over_at_the_end(),
            false
        ));
        assert_eq!(channels(&heard), [MIC_CHANNEL; 4]);
    }

    #[test]
    fn a_real_interruption_still_goes_to_the_other_side() {
        let heard = |next: Word| {
            let mut heard = response(vec![word("we", 0.6, 1.0), next, word("door", 1.3, 1.6)]);
            assert!(attribute_words(
                &mut heard,
                &talked_over_at_the_end(),
                false
            ));
            channels(&heard)
        };
        // Another voice.
        assert_eq!(heard(said("wait", 1.0, 1))[1], SYSTEM_CHANNEL);
        // The start of what the other side goes on to say.
        assert_eq!(heard(word("so", 1.0, 1.3))[1..], [SYSTEM_CHANNEL; 2]);
    }
}
