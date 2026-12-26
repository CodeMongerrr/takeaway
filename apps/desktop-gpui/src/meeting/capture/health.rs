//! What the listener's signals say about the capture's health.

use std::time::{Duration, Instant};

use super::Health;

/// Sound has to keep coming in this long before the warning is taken down.
pub(super) const SOUND_BACK: Duration = Duration::from_secs(3);

/// Whether the bar still warns that audio was interrupted. The note keeps the incident either way.
#[derive(Default)]
pub(super) struct Interruption {
    pub(super) warn: bool,
    pub(super) sound_since: Option<Instant>,
    silent_since: Option<Instant>,
}

impl Interruption {
    pub(super) fn lost(&mut self, error: &str) {
        self.warn |= !error.starts_with("audio_storage_");
        self.sound_since = None;
        self.silent_since = None;
    }

    /// True when this level is the one that takes the warning down.
    pub(super) fn heard(&mut self, mic: u16, speaker: u16) -> bool {
        if mic == 0 && speaker == 0 {
            self.silent_since.get_or_insert_with(Instant::now);
            return false;
        }
        // A quiet microphone reads zero in every ordinary pause; only a long gap starts over.
        if (self.silent_since.take()).is_some_and(|since| since.elapsed() > SOUND_BACK) {
            self.sound_since = None;
        }
        if !self.warn {
            return false;
        }
        let back = self.sound_since.get_or_insert_with(Instant::now).elapsed() >= SOUND_BACK;
        self.warn = !back;
        back
    }
}

/// The listener reports channel health on the audio error channel; these update the capture health
/// instead of being treated as errors. Returns whether
/// the signal reports a lost channel, or `None` for anything else.
pub(super) fn update_health(health: &mut Health, error: &str) -> Option<bool> {
    match error {
        "audio_capture_ready" => health.unavailable = false,
        "audio_capture_unavailable" => {
            health.unavailable = true;
            return Some(true);
        }
        "audio_mic_ready" => health.mic = Some(true),
        "audio_speaker_ready" => health.speaker = Some(true),
        "audio_disk_low" => health.disk_low = true,
        "audio_disk_ok" => health.disk_low = false,
        _ if error.contains("Disk is full") => {
            health.disk_full = true;
            return Some(true);
        }
        _ if error.starts_with("audio_mic_unavailable:") => {
            health.mic = Some(false);
            return Some(true);
        }
        _ if error.starts_with("audio_speaker_unavailable:") => {
            health.speaker = Some(false);
            return Some(true);
        }
        _ => return None,
    }
    Some(false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_pause_keeps_the_count_and_a_long_gap_starts_it_again() {
        let ago = |seconds| Instant::now().checked_sub(Duration::from_secs(seconds));
        for (silent, back) in [(1, true), (4, false)] {
            let mut interruption = Interruption::default();
            interruption.lost("audio_mic_unavailable: gone");
            assert!(!interruption.heard(1, 0));
            assert!(!interruption.heard(0, 0));
            interruption.sound_since = ago(5);
            interruption.silent_since = ago(silent);
            assert_eq!(interruption.heard(1, 0), back);
            assert_eq!(interruption.warn, !back);
        }
    }
}
