//! A provider numbers speakers afresh in every piece of a meeting, so one voice comes back under
//! several numbers. This keeps the voices heard so far in each meeting and gives a piece's far-side
//! speaker the number its voice already has, but only when the match is certain: two people under
//! one number is worse than one person under two. The profiles live in memory only.

use std::sync::{Arc, Mutex};

use speech_interface::batch::Response;
use takeaway_pyannote_local::clustering::normalize;
use takeaway_voiceprint::{
    MIN_UNIQUE_MARGIN, MIN_UNIQUE_SCORE, SpanConfig, cosine_similarity, select_speaker_spans,
};

use super::consolidate::{SpeakerProfile, embed_profiles, span_words, speaker_profiles};
use super::diarize::{ChannelAudio, MixedAudioSource};
use super::simple::resample_audio_to_channel_files_until;

const SYSTEM_CHANNEL: i32 = 1;
/// shortcut: a few meetings are enough for one app run; an older one is forgotten.
const MEETINGS_KEPT: usize = 4;

#[derive(Default)]
struct Book {
    voices: Vec<Voice>,
    next: usize,
}

struct Voice {
    number: usize,
    centroid: Vec<f32>,
    weight: f32,
}

impl Book {
    /// Label in this piece → number in the meeting. No two labels of a piece share a number: the
    /// provider told them apart. `floor` is the first number the saved transcript has not used.
    fn assign(&mut self, mut profiles: Vec<SpeakerProfile>, floor: usize) -> Vec<(usize, usize)> {
        self.next = self.next.max(floor);
        // The best-heard speakers go first, so they get the voices the others also resemble.
        profiles.sort_by(|a, b| b.weight.total_cmp(&a.weight));
        let mut mapping: Vec<(usize, usize)> = Vec::new();
        for profile in profiles {
            // Too little speech for a voiceprint: nothing says whose it is.
            let Some(centroid) = profile.centroid else {
                mapping.push((profile.label, self.fresh()));
                continue;
            };
            let mut scores = self.scores(&centroid);
            scores.sort_by(|a, b| b.1.total_cmp(&a.1));
            let number = match scores[..] {
                [(best, score), ref rest @ ..] if score >= MIN_UNIQUE_SCORE => {
                    let certain = rest
                        .first()
                        .is_none_or(|second| score - second.1 >= MIN_UNIQUE_MARGIN)
                        && mapping.iter().all(|(_, taken)| *taken != best);
                    if certain {
                        self.reinforce(best, &centroid, profile.weight);
                        best
                    } else {
                        // Not remembered: a near copy of a known voice would leave every later
                        // match between the two in doubt.
                        self.fresh()
                    }
                }
                _ => self.add(centroid, profile.weight),
            };
            mapping.push((profile.label, number));
        }
        mapping
    }

    fn fresh(&mut self) -> usize {
        self.next += 1;
        self.next - 1
    }

    fn scores(&self, centroid: &[f32]) -> Vec<(usize, f32)> {
        self.voices
            .iter()
            .filter_map(|voice| Some((voice.number, cosine_similarity(centroid, &voice.centroid)?)))
            .collect()
    }

    fn add(&mut self, centroid: Vec<f32>, weight: f32) -> usize {
        let number = self.fresh();
        self.voices.push(Voice {
            number,
            centroid,
            weight,
        });
        number
    }

    fn reinforce(&mut self, number: usize, centroid: &[f32], weight: f32) {
        let Some(voice) = self.voices.iter_mut().find(|voice| voice.number == number) else {
            return;
        };
        for (mine, theirs) in voice.centroid.iter_mut().zip(centroid) {
            *mine = *mine * voice.weight + theirs * weight;
        }
        voice.centroid = normalize(&voice.centroid);
        voice.weight += weight;
    }
}

static BOOKS: Mutex<Vec<(String, Arc<Mutex<Book>>)>> = Mutex::new(Vec::new());

fn book(meeting: &str) -> Arc<Mutex<Book>> {
    let mut books = BOOKS.lock().unwrap_or_else(|poison| poison.into_inner());
    let entry = match books.iter().position(|(id, _)| id == meeting) {
        Some(index) => books.remove(index),
        None => (meeting.to_string(), Default::default()),
    };
    let book = entry.1.clone();
    books.push(entry);
    if books.len() > MEETINGS_KEPT {
        books.remove(0);
    }
    book
}

/// Renumbers the far-side speakers of one piece of a meeting by voice. `file_path` is the stereo
/// audio the words were heard in and `floor` is the first number the saved meeting has not used.
/// A piece that can't be compared gets new numbers: the provider's start at 0 and would read as
/// voices already heard. With no model at all the provider's numbers stay, or every piece would
/// add speakers.
pub async fn match_meeting_voices(
    meeting: String,
    file_path: String,
    mut response: Response,
    floor: usize,
) -> Response {
    let words: Vec<_> = response
        .results
        .channels
        .iter()
        .filter_map(|channel| channel.alternatives.first())
        .flat_map(|alternative| &alternative.words)
        .filter(|word| word.channel == SYSTEM_CHANNEL)
        .map(|word| (word.start, word.end, word.speaker))
        .collect();
    if words.iter().all(|word| word.2.is_none()) {
        return response;
    }
    let mapping = tokio::task::spawn_blocking(move || {
        let started = std::time::Instant::now();
        let profiles = embed(&file_path, &words).or_else(|error| {
            takeaway_asset_download::locate(&takeaway_embedding::ASSET).ok_or(error)?;
            tracing::warn!("speaker_voices_not_compared");
            Ok::<_, String>(speaker_profiles(std::slice::from_ref(&words)))
        })?;
        let mapping = book(&meeting)
            .lock()
            .unwrap_or_else(|poison| poison.into_inner())
            .assign(profiles, floor);
        tracing::info!(
            elapsed_ms = started.elapsed().as_millis() as u64,
            "speaker_voices_matched"
        );
        Ok::<_, String>(mapping)
    })
    .await;
    let Ok(Ok(mapping)) = mapping else {
        tracing::warn!(error.type = "speaker_voice_match_failed", "speaker_voice_match_failed");
        return response;
    };
    for word in response
        .results
        .channels
        .iter_mut()
        .flat_map(|channel| &mut channel.alternatives)
        .flat_map(|alternative| &mut alternative.words)
        .filter(|word| word.channel == SYSTEM_CHANNEL)
    {
        if let Some((_, number)) = mapping
            .iter()
            .find(|(label, _)| Some(*label) == word.speaker)
        {
            word.speaker = Some(*number);
        }
    }
    response
}

/// One profile per provider speaker, heard on the system side of the recording.
fn embed(
    file_path: &str,
    words: &[(f64, f64, Option<usize>)],
) -> Result<Vec<SpeakerProfile>, String> {
    let source = takeaway_audio_utils::source_from_path(file_path).map_err(|e| e.to_string())?;
    let files = resample_audio_to_channel_files_until(file_path, source, || false)?;
    if files.len() != 2 {
        return Err("not a two-channel recording".to_string());
    }
    let mut audio = MixedAudioSource::for_audio(&files, ChannelAudio::File(1))?;
    let mut extractor = takeaway_embedding::EmbeddingExtractor::new().map_err(|e| e.to_string())?;
    let words = [words.to_vec()];
    let mut profiles = speaker_profiles(&words);
    let spans = select_speaker_spans(&span_words(&words), &SpanConfig::default());
    embed_profiles(&mut profiles, &spans, &mut audio, &mut extractor)?;
    Ok(profiles)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice is an axis; `lean` mixes in a second one, lowering the score against the first.
    fn said(label: usize, voice: usize, lean: f32) -> SpeakerProfile {
        let mut centroid = vec![0.0; 8];
        centroid[voice] = 1.0;
        centroid[7] = lean;
        SpeakerProfile {
            label,
            centroid: Some(normalize(&centroid)),
            weight: 5.0,
            word_starts: vec![],
        }
    }

    fn brief(label: usize) -> SpeakerProfile {
        SpeakerProfile {
            label,
            centroid: None,
            weight: 0.0,
            word_starts: vec![],
        }
    }

    fn numbers(book: &mut Book, profiles: Vec<SpeakerProfile>) -> Vec<usize> {
        let mut mapping = book.assign(profiles, 0);
        mapping.sort();
        mapping.into_iter().map(|(_, number)| number).collect()
    }

    #[test]
    fn one_voice_keeps_one_number_over_eleven_pieces() {
        let mut book = Book::default();
        for piece in 0..11 {
            // The provider calls it something else each time.
            assert_eq!(numbers(&mut book, vec![said(piece % 3, 0, 0.3)]), [0]);
        }
    }

    #[test]
    fn two_voices_stay_two_in_any_order_and_after_ten_minutes_away() {
        let mut book = Book::default();
        // The second piece is answered first.
        assert_eq!(numbers(&mut book, vec![said(0, 1, 0.0)]), [0]);
        assert_eq!(
            numbers(&mut book, vec![said(0, 0, 0.0), said(1, 1, 0.1)]),
            [1, 0]
        );
        for _ in 0..10 {
            assert_eq!(numbers(&mut book, vec![said(0, 1, 0.0)]), [0]);
        }
        assert_eq!(numbers(&mut book, vec![said(0, 0, 0.1)]), [1]);
    }

    #[test]
    fn two_labels_of_one_piece_never_share_a_number() {
        let mut book = Book::default();
        assert_eq!(
            numbers(&mut book, vec![said(0, 0, 0.0), said(1, 0, 0.1)]),
            [0, 1]
        );
        // The second number was a doubt, so it does not unsettle the voice afterwards.
        assert_eq!(numbers(&mut book, vec![said(0, 0, 0.0)]), [0]);
        assert_eq!(
            numbers(&mut book, vec![said(0, 0, 0.0), said(1, 0, 0.1)])[0],
            0
        );
    }

    #[test]
    fn a_doubtful_match_gets_its_own_number_and_keeps_it() {
        let mut book = Book::default();
        assert_eq!(numbers(&mut book, vec![said(0, 0, 0.0)]), [0]);
        // Score 0.5: not clearly the same voice.
        assert_eq!(numbers(&mut book, vec![said(0, 0, 1.7)]), [1]);
        assert_eq!(numbers(&mut book, vec![said(0, 0, 1.7)]), [1]);
    }

    #[test]
    fn a_speaker_too_brief_to_compare_is_nobody_already_heard() {
        let mut book = Book::default();
        assert_eq!(numbers(&mut book, vec![said(0, 0, 0.0)]), [0]);
        assert_eq!(numbers(&mut book, vec![brief(0)]), [1]);
    }

    #[test]
    fn a_restarted_app_reuses_no_number_already_saved() {
        let mut mapping = Book::default().assign(vec![said(0, 0, 0.0), brief(1)], 4);
        mapping.sort();
        assert_eq!(mapping, [(0, 4), (1, 5)]);
    }

    #[tokio::test]
    async fn audio_that_cannot_be_compared_gets_numbers_nobody_has() {
        let response = serde_json::from_value(serde_json::json!({
            "metadata": {},
            "results": { "channels": [{ "alternatives": [{
                "transcript": "", "confidence": 1.0,
                "words": [{ "word": "hello", "start": 0.0, "end": 0.4, "confidence": 1.0,
                    "channel": 1, "speaker": 3 }]
            }] }] }
        }))
        .unwrap();
        let same =
            match_meeting_voices("no-audio".into(), "/nonexistent.mp3".into(), response, 7).await;
        assert_eq!(
            same.results.channels[0].alternatives[0].words[0].speaker,
            Some(7)
        );
    }
}
