use takeaway_onnx::{
    ndarray::{self, Axis},
    ort::{self, session::Session, value::TensorRef},
};

/// Downloaded on first use rather than shipped, with the embedding model.
pub static ASSET: takeaway_asset_download::Asset = takeaway_asset_download::Asset {
    file: concat!(
        "057ee564753071c0",
        "b09b5b611648b50a",
        "c188d50846bff5f0",
        "1e9f7bbf1591ea25",
        ".onnx"
    ),
    sha256: concat!(
        "057ee564753071c0",
        "b09b5b611648b50a",
        "c188d50846bff5f0",
        "1e9f7bbf1591ea25"
    ),
    size: 5986908,
    bundled: Some(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/src/data/segmentation.onnx"
    )),
};

pub const SAMPLE_RATE: u32 = 16_000;
/// The model is trained on 10 s windows and only accepts that length.
pub const WINDOW_SAMPLES: usize = SAMPLE_RATE as usize * 10;
/// Each output frame summarises this many input samples.
pub const FRAME_SIZE: usize = 270;
/// Receptive-field offset of the first output frame.
pub const FRAME_START: usize = 721;
/// The model separates at most this many concurrent speakers inside a window.
pub const LOCAL_SPEAKERS: usize = 3;

// segmentation-3.0 predicts a powerset over three local speakers, ordered by
// cardinality: silence, the three singletons, then the three pairs.
const POWERSET: [[bool; LOCAL_SPEAKERS]; 7] = [
    [false, false, false],
    [true, false, false],
    [false, true, false],
    [false, false, true],
    [true, true, false],
    [true, false, true],
    [false, true, true],
];

/// Per-frame activity of the local speakers inside one 10 s window.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WindowActivity {
    pub frames: Vec<[bool; LOCAL_SPEAKERS]>,
}

impl WindowActivity {
    pub fn active_frames(&self, speaker: usize) -> usize {
        self.frames.iter().filter(|frame| frame[speaker]).count()
    }

    /// Frames where `speaker` talks alone; overlapped frames contaminate
    /// speaker embeddings.
    pub fn clean_frames(&self, speaker: usize) -> usize {
        self.frames
            .iter()
            .filter(|frame| frame[speaker] && frame.iter().filter(|active| **active).count() == 1)
            .count()
    }

    pub fn speech_frames(&self) -> usize {
        self.frames
            .iter()
            .filter(|frame| frame.iter().any(|active| *active))
            .count()
    }
}

pub fn frame_start_sample(frame: usize) -> usize {
    FRAME_START + frame * FRAME_SIZE
}

/// Number of output frames fully covered by `samples` valid input samples.
pub fn frames_for_samples(samples: usize) -> usize {
    samples.saturating_sub(FRAME_START) / FRAME_SIZE
}

/// Starts fetching the model in the background. Local diarization asks for it when a local
/// run begins, so nobody who only uses hosted transcription ever downloads it.
pub fn prefetch() {
    takeaway_asset_download::prefetch(&ASSET);
}

pub struct Segmenter {
    session: Session,
}

impl Segmenter {
    pub fn new() -> Result<Self, crate::Error> {
        let path = takeaway_asset_download::wait(&ASSET, takeaway_embedding::DOWNLOAD_WAIT)?;
        let bytes = std::fs::read(path).map_err(takeaway_asset_download::Error::Io)?;
        let session = takeaway_onnx::load_model_from_bytes(&bytes)?;
        Ok(Self { session })
    }

    /// Runs one window. `window` must hold exactly [`WINDOW_SAMPLES`] samples in
    /// `[-1, 1]`; the model normalises the waveform so scale does not matter.
    pub fn run_window(&mut self, window: &[f32]) -> Result<WindowActivity, crate::Error> {
        if window.len() != WINDOW_SAMPLES {
            return Err(crate::Error::WindowLength {
                expected: WINDOW_SAMPLES,
                actual: window.len(),
            });
        }

        let array = ndarray::Array1::from_iter(window.iter().copied())
            .insert_axis(Axis(0))
            .insert_axis(Axis(1))
            .into_dyn();
        let inputs = ort::inputs![TensorRef::from_array_view(array.view())?];
        let run_output = self.session.run(inputs)?;
        let output_tensor = run_output
            .values()
            .next()
            .ok_or(crate::Error::EmptyRowError)?;
        let outputs = output_tensor.try_extract_array::<f32>()?;

        let mut frames = Vec::new();
        for batch in outputs.outer_iter() {
            for row in batch.axis_iter(Axis(0)) {
                let class = row
                    .iter()
                    .enumerate()
                    .max_by(|(_, a), (_, b)| a.total_cmp(b))
                    .map(|(index, _)| index)
                    .ok_or(crate::Error::EmptyRowError)?;
                frames.push(POWERSET[class.min(POWERSET.len() - 1)]);
            }
        }

        Ok(WindowActivity { frames })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pcm_bytes_to_f32(bytes: &[u8]) -> Vec<f32> {
        bytes
            .chunks_exact(2)
            .map(|chunk| i16::from_le_bytes([chunk[0], chunk[1]]) as f32 / 32768.0)
            .collect()
    }

    #[test]
    fn window_produces_frames_with_speech() {
        let audio = pcm_bytes_to_f32(takeaway_data::english_1::AUDIO);
        let mut window = audio[..WINDOW_SAMPLES.min(audio.len())].to_vec();
        window.resize(WINDOW_SAMPLES, 0.0);

        let mut segmenter = Segmenter::new().unwrap();
        let activity = segmenter.run_window(&window).unwrap();

        assert_eq!(activity.frames.len(), frames_for_samples(WINDOW_SAMPLES));
        assert!(activity.speech_frames() > 0);
    }

    #[test]
    fn silence_produces_no_speech() {
        let window = vec![0.0f32; WINDOW_SAMPLES];
        let mut segmenter = Segmenter::new().unwrap();
        let activity = segmenter.run_window(&window).unwrap();
        assert_eq!(activity.speech_frames(), 0);
    }

    #[test]
    fn rejects_wrong_window_length() {
        let mut segmenter = Segmenter::new().unwrap();
        assert!(segmenter.run_window(&[0.0; 10]).is_err());
    }
}
