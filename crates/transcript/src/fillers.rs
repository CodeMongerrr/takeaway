//! Cleaned transcripts: filler sounds and cut-off false starts are removed and nothing else is
//! rewritten.
//!
//! shortcut: Deepgram is asked with `filler_words=false`, so its transcripts arrive with most
//! fillers already gone; request them for meetings only (dictation shares the adapters) when the
//! full transcript has to be verbatim.

use crate::RenderedTranscriptSegment;

const TERMINATORS: [char; 8] = ['.', '?', '!', '。', '？', '！', '।', '॥'];
const PUNCTUATION: [char; 17] = [
    ',', '.', '?', '!', ';', ':', '…', '-', '–', '—', '。', '，', '？', '！', '、', '।', '॥',
];
const ENGLISH: [&str; 16] = [
    "the", "and", "you", "that", "this", "with", "have", "what", "they", "there", "would", "about",
    "think", "just", "it's", "i'm",
];

/// "um" is a word in German and Portuguese, so it is only a filler in a transcript that reads as
/// English.
///
/// shortcut: guessed from common words over the whole transcript because writers store no language;
/// use `transcripts.language` once it is filled.
pub fn reads_as_english<'a>(texts: impl IntoIterator<Item = &'a str>) -> bool {
    let (mut english, mut total) = (0usize, 0usize);
    for word in texts.into_iter().flat_map(str::split_whitespace) {
        let core = word.trim_matches(|c: char| !c.is_alphanumeric());
        total += 1;
        english += usize::from(ENGLISH.contains(&core.to_lowercase().as_str()));
    }
    english > 0 && english * 12 >= total
}

/// One entry per word: `None` for a filler, otherwise the word, which takes over the sentence mark
/// or capital of a filler removed beside it.
pub fn remove_filler_words(words: &[&str], english: bool) -> Vec<Option<String>> {
    let mut cleaned: Vec<Option<String>> = Vec::with_capacity(words.len());
    let mut previous: Option<usize> = None;
    let mut capitalize = false;
    for (index, word) in words.iter().enumerate() {
        let token = word.trim();
        let core = token.trim_matches(PUNCTUATION);
        let before = previous.and_then(|index| cleaned[index].as_deref());
        let millimetres = core.starts_with("mm")
            && before.is_some_and(|text| text.trim_end().ends_with(|c: char| c.is_ascii_digit()));
        if (is_filler(core, english) && !millimetres)
            || is_cut_off(token, core, words.get(index + 1))
        {
            let sentence_start = before.is_none_or(|text| text.trim_end().ends_with(TERMINATORS));
            capitalize |= sentence_start && core.starts_with(char::is_uppercase);
            let tail = &token[token.find(core).unwrap_or(0) + core.len()..];
            // A trailing ellipsis is the pause itself, not the end of a sentence.
            let mark = (!tail.contains("..") && !tail.contains('…'))
                .then(|| tail.chars().find(|c| TERMINATORS.contains(c)))
                .flatten();
            if let (false, Some(mark), Some(index)) = (sentence_start, mark, previous)
                && let Some(text) = cleaned[index].as_mut()
            {
                text.truncate(text.trim_end_matches([',', ';', ':', ' ']).len());
                text.push(mark);
            }
            cleaned.push(None);
            continue;
        }
        let mut word = word.to_string();
        if !token.is_empty() {
            if std::mem::take(&mut capitalize)
                && !token.chars().any(char::is_uppercase)
                && let Some((start, first)) = word.char_indices().find(|(_, c)| c.is_alphanumeric())
            {
                word.replace_range(
                    start..start + first.len_utf8(),
                    &first.to_uppercase().to_string(),
                );
            }
            previous = Some(cleaned.len());
        }
        cleaned.push(Some(word));
    }
    cleaned
}

/// [`remove_filler_words`] over running text. Lines without a filler are returned as they were.
pub fn remove_filler_text(text: &str, english: bool) -> String {
    text.split('\n')
        .map(|line| {
            let words: Vec<&str> = line.split_whitespace().collect();
            let cleaned = remove_filler_words(&words, english);
            if cleaned.iter().all(Option::is_some) {
                line.to_string()
            } else {
                cleaned.into_iter().flatten().collect::<Vec<_>>().join(" ")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

/// A false start: "wa-" right before "want". Only a plain hyphen; "no— nobody" is an
/// interruption after a whole word.
fn is_cut_off(token: &str, core: &str, next: Option<&&str>) -> bool {
    let next = next.map_or("", |next| next.trim().trim_matches(PUNCTUATION));
    !core.is_empty()
        && token.ends_with('-')
        && core.chars().count() < next.chars().count()
        && next.to_lowercase().starts_with(&core.to_lowercase())
}

fn is_filler(core: &str, english: bool) -> bool {
    // All caps is an acronym ("UM", "MM"), not a sound.
    if core.chars().count() < 2 || core.chars().skip(1).any(char::is_uppercase) {
        return false;
    }
    // Hindi sounds; never plain "हम", which means "we".
    if matches!(
        core,
        "उह" | "उम" | "उम्म" | "अम्म" | "अं" | "ऊं" | "हम्म" | "हम्मम"
    ) {
        return true;
    }
    // Stretched sounds ("ummm", "hmm") compare with repeated letters collapsed.
    let mut letters: Vec<char> = core.to_lowercase().chars().collect();
    letters.dedup();
    match letters.iter().collect::<String>().as_str() {
        "um" => english,
        "uh" | "uhm" | "erm" | "hm" | "m" | "ah" => true,
        _ => false,
    }
}

/// The clean copy: filler sounds removed and each speaker's turn joined into one paragraph. A
/// turn that was only fillers drops out.
pub fn clean_paragraphs(segments: &[RenderedTranscriptSegment]) -> Vec<(String, String)> {
    let english = reads_as_english(segments.iter().map(|segment| segment.text.as_str()));
    let mut paragraphs: Vec<(String, String)> = Vec::new();
    for segment in segments {
        let text = remove_filler_text(&segment.text, english);
        let text = text.trim();
        if text.is_empty() {
            continue;
        }
        match paragraphs.last_mut() {
            Some((speaker, paragraph)) if *speaker == segment.speaker_label => {
                paragraph.push(' ');
                paragraph.push_str(text);
            }
            _ => paragraphs.push((segment.speaker_label.clone(), text.to_owned())),
        }
    }
    paragraphs
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{ChannelProfile, SegmentKey};

    #[test]
    fn clean_copy_drops_fillers_and_joins_a_speakers_turn() {
        let segment = |speaker: &str, text: &str| RenderedTranscriptSegment {
            provisional_speaker: None,
            id: text.into(),
            key: SegmentKey {
                channel: ChannelProfile::DirectMic,
                speaker_index: None,
                speaker_human_id: None,
            },
            speaker_label: speaker.into(),
            start_ms: 0,
            end_ms: 0,
            text: text.into(),
            words: Vec::new(),
        };
        let paragraphs = clean_paragraphs(&[
            segment("You", "Um, so the release went out."),
            segment("You", "And the docs are live."),
            segment("Speaker 1", "Uh."),
            segment("Speaker 1", "Great, thanks."),
        ]);
        assert_eq!(
            paragraphs,
            vec![
                (
                    "You".to_owned(),
                    "So the release went out. And the docs are live.".to_owned()
                ),
                ("Speaker 1".to_owned(), "Great, thanks.".to_owned()),
            ]
        );
    }

    #[test]
    fn removes_filler_sounds_and_tidies_their_punctuation() {
        for (full, cleaned) in [
            (
                "Um, we should, uh, ship the build.",
                "We should, ship the build.",
            ),
            ("Erm... hmm, mm. Ahh, okay.", "Okay."),
            ("Can we move it, umm? Yes.", "Can we move it? Yes."),
            ("That is done. Uhm. next one", "That is done. Next one"),
            ("I was thinking uh... maybe", "I was thinking maybe"),
            ("So. Um, iPhone sales", "So. iPhone sales"),
            ("Hmmm.", ""),
        ] {
            assert_eq!(remove_filler_text(full, true), cleaned, "{full}");
        }
    }

    #[test]
    fn leaves_words_answers_units_and_quotes_alone() {
        for text in [
            "The umbrella drum hummed, ahead of the summer.",
            "Mm-hmm, uh-huh, mhm.",
            "UM and MM are acronyms; to err is human.",
            "It is 5 mm wide.",
            "He typed \"um\" (uh) there.",
            "two  spaces\nand a second line",
        ] {
            assert_eq!(remove_filler_text(text, true), text);
        }
    }

    #[test]
    fn keeps_um_outside_english() {
        let german = "Ähm, wir treffen uns um zehn Uhr, und dann um die Ecke.";
        let portuguese = "Isto é um teste, hmm, um bom teste.";
        let english = "So, um, I think we should ship the build.";
        assert!(!reads_as_english([german]));
        assert!(!reads_as_english([portuguese]));
        assert!(reads_as_english([english]));
        assert!(!reads_as_english([""]));
        assert_eq!(remove_filler_text(german, false), german);
        assert_eq!(
            remove_filler_text(portuguese, false),
            "Isto é um teste, um bom teste."
        );
        assert_eq!(
            remove_filler_text("今日は会議です。", false),
            "今日は会議です。"
        );
    }

    #[test]
    fn removes_hindi_filler_sounds() {
        assert_eq!(remove_filler_text("उह, मैं कल आऊंगा", false), "मैं कल आऊंगा");
        assert_eq!(remove_filler_text("हम्म, ठीक है", false), "ठीक है");
        assert_eq!(remove_filler_text("ठीक है हम्म।", false), "ठीक है।");
        assert_eq!(remove_filler_text("उम्म मैं आऊंगा", false), "मैं आऊंगा");
        let we = "हम कल मिलेंगे";
        assert_eq!(remove_filler_text(we, false), we);
    }

    #[test]
    fn drops_cut_off_false_starts() {
        assert_eq!(
            remove_filler_text("I wa- want the build", true),
            "I want the build"
        );
        assert_eq!(remove_filler_text("Wa- want it", true), "Want it");
        for kept in [
            "Mm-hmm, Wi-Fi",
            "a well- known x-ray",
            "Pre- and post-launch",
            "He said no— nobody came",
            "so – sorry",
        ] {
            assert_eq!(remove_filler_text(kept, true), kept);
        }
    }

    #[test]
    fn word_lists_keep_their_spacing_and_positions() {
        assert_eq!(
            remove_filler_words(&[" Uh,", " we", " agree,", " um."], true),
            [
                None,
                Some(" We".to_string()),
                Some(" agree.".to_string()),
                None
            ]
        );
    }
}
