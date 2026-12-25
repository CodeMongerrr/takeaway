use std::collections::VecDeque;

pub(crate) type AudioPair = (Vec<f32>, Vec<f32>);

pub(crate) struct Joiner {
    mic: VecDeque<Vec<f32>>,
    speaker: VecDeque<Vec<f32>>,
    /// Silent chunks filled in a row for a side that is not delivering.
    mic_padded: usize,
    speaker_padded: usize,
}

impl Joiner {
    pub(crate) const MAX_LAG: usize = 4;
    const MAX_QUEUE_SIZE: usize = 30;
    /// This many in a row is a stall whose audio is lost, not chunks arriving late.
    const STALL_PADS: usize = 8;

    pub(crate) fn new() -> Self {
        Self {
            mic: VecDeque::new(),
            speaker: VecDeque::new(),
            mic_padded: 0,
            speaker_padded: 0,
        }
    }

    pub(crate) fn push_mic(&mut self, data: Vec<f32>) {
        // Back from a stall: what the other side queued meanwhile is older than this chunk.
        if std::mem::take(&mut self.mic_padded) >= Self::STALL_PADS {
            let silence = vec![0.0; data.len()];
            self.mic
                .extend(std::iter::repeat_n(silence, self.speaker.len()));
        }
        self.mic.push_back(data);
        if self.mic.len() > Self::MAX_QUEUE_SIZE {
            tracing::warn!("mic_queue_overflow");
            self.mic.pop_front();
        }
    }

    pub(crate) fn push_speaker(&mut self, data: Vec<f32>) {
        if std::mem::take(&mut self.speaker_padded) >= Self::STALL_PADS {
            let silence = vec![0.0; data.len()];
            self.speaker
                .extend(std::iter::repeat_n(silence, self.mic.len()));
        }
        self.speaker.push_back(data);
        if self.speaker.len() > Self::MAX_QUEUE_SIZE {
            tracing::warn!("speaker_queue_overflow");
            self.speaker.pop_front();
        }
    }

    pub(crate) fn clear_mic(&mut self) {
        self.mic.clear();
    }
    pub(crate) fn clear_speaker(&mut self) {
        self.speaker.clear();
    }

    pub(crate) fn pop_available_pair(
        &mut self,
        mic_ready: bool,
        speaker_ready: bool,
    ) -> Option<AudioPair> {
        if !mic_ready {
            self.clear_mic();
        }
        if !speaker_ready {
            self.clear_speaker();
        }
        if !mic_ready {
            let speaker = self.speaker.pop_front()?;
            return Some((vec![0.0; speaker.len()], speaker));
        }
        if !speaker_ready {
            let mic = self.mic.pop_front()?;
            let silence = vec![0.0; mic.len()];
            return Some((mic, silence));
        }
        self.pop_pair()
    }

    pub(crate) fn pop_pair(&mut self) -> Option<AudioPair> {
        if self.mic.front().is_some() && self.speaker.front().is_some() {
            return Some((self.mic.pop_front()?, self.speaker.pop_front()?));
        }

        if self.mic.front().is_some() && self.speaker.is_empty() && self.mic.len() > Self::MAX_LAG {
            let mic = self.mic.pop_front()?;
            let silence = vec![0.0; mic.len()];
            self.speaker_padded += 1;
            return Some((mic, silence));
        }
        if self.speaker.front().is_some()
            && self.mic.is_empty()
            && self.speaker.len() > Self::MAX_LAG
        {
            let speaker = self.speaker.pop_front()?;
            let silence = vec![0.0; speaker.len()];
            self.mic_padded += 1;
            return Some((silence, speaker));
        }

        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joiner_emits_silence_filled_pair_after_max_lag() {
        let mut joiner = Joiner::new();
        for _ in 0..=Joiner::MAX_LAG {
            joiner.push_mic(vec![0.25, -0.25]);
        }

        let (mic, speaker) = joiner.pop_pair().unwrap();
        assert_eq!(mic, vec![0.25, -0.25]);
        assert_eq!(speaker, vec![0.0, 0.0]);
    }

    #[test]
    fn a_sound_after_one_side_stalls_lands_at_the_same_time_on_both() {
        let mut joiner = Joiner::new();
        let mut pairs = Vec::new();
        // Each step is one chunk of time; the mic delivers nothing from 5 to 45.
        for step in 1..=60_u8 {
            let chunk = vec![f32::from(step)];
            if !(5..45).contains(&step) {
                joiner.push_mic(chunk.clone());
            }
            joiner.push_speaker(chunk);
            while let Some(pair) = joiner.pop_pair() {
                pairs.push(pair);
            }
        }
        assert_eq!(pairs.len(), 60);
        for (step, (mic, speaker)) in pairs.iter().enumerate() {
            assert_eq!(speaker, &[step as f32 + 1.0]);
            if step >= 45 {
                assert_eq!(mic, speaker, "tracks are out of step after the stall");
            }
        }
    }
}
