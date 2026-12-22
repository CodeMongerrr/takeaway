use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use takeaway_audio_utils::Source;

use crate::encoder::f32_to_i16;
use crate::{Error, MonoStreamEncoder};

const ENCODE_FRAMES: usize = 4096;

/// Decodes any supported audio file, downmixes it to mono, and writes it back out
/// as MP3 segments of at most `segment_duration`. Providers that cap upload size
/// or time out on long audio get one request per segment.
pub fn encode_mono_segments(
    source_path: &Path,
    output_dir: &Path,
    segment_duration: Duration,
) -> Result<Vec<PathBuf>, Error> {
    Ok(
        encode_mono_segments_trimmed(source_path, output_dir, segment_duration, None)?
            .into_iter()
            .map(|segment| segment.path)
            .collect(),
    )
}

/// One encoded piece and where it starts in the source recording, so words timed inside the piece
/// can be put back on the recording's clock.
pub struct TrimmedSegment {
    pub path: PathBuf,
    pub start_secs: f64,
}

/// A sample this quiet is digital silence: a pause is written as exact zeros, which no live
/// microphone produces (a few steps of 16-bit quantisation of slack for lossy decoders).
const SILENCE: f32 = 1e-4;

/// Like `encode_mono_segments`, but with `min_silence` set it leaves out every run of digital
/// silence at least that long, so paused time is never uploaded. A cut ends the piece before it;
/// the next piece starts after it and reports that start.
pub fn encode_mono_segments_trimmed(
    source_path: &Path,
    output_dir: &Path,
    segment_duration: Duration,
    min_silence: Option<Duration>,
) -> Result<Vec<TrimmedSegment>, Error> {
    let source = takeaway_audio_utils::source_from_path(source_path)?;
    let sample_rate: u32 = source.sample_rate().into();
    let channels = usize::from(u16::from(source.channels())).max(1);
    let frames_per_segment = frames_per_segment(sample_rate, segment_duration)?;
    let cut_frames = min_silence
        .map(|silence| frames_per_segment_len(sample_rate, silence))
        .filter(|frames| *frames > 0);

    let mut segments: Vec<TrimmedSegment> = Vec::new();
    let mut current: Option<SegmentEncoder> = None;
    // Silent samples held back until the run proves long enough to cut.
    let mut held: Vec<f32> = Vec::new();
    let mut cutting = false;
    let mut index: usize = 0;

    let mut push =
        |sample: f32, at: usize, current: &mut Option<SegmentEncoder>| -> Result<(), Error> {
            if current
                .as_ref()
                .is_some_and(|segment| segment.frames >= frames_per_segment)
            {
                current
                    .take()
                    .expect("segment was just observed")
                    .finish()?;
            }
            if current.is_none() {
                let path = output_dir.join(format!("segment-{:04}.mp3", segments.len()));
                *current = Some(SegmentEncoder::create(&path, sample_rate)?);
                segments.push(TrimmedSegment {
                    path,
                    start_secs: at as f64 / f64::from(sample_rate),
                });
            }
            current
                .as_mut()
                .expect("segment was just created")
                .push(sample)
        };

    for sample in takeaway_audio_utils::mono_frames(source, channels) {
        match cut_frames {
            Some(cut) if sample.abs() <= SILENCE => {
                if cutting {
                    index += 1;
                    continue;
                }
                held.push(sample);
                if held.len() >= cut {
                    held.clear();
                    cutting = true;
                    if let Some(segment) = current.take() {
                        segment.finish()?;
                    }
                }
            }
            Some(_) => {
                cutting = false;
                let first = index - held.len();
                for (offset, held_sample) in held.drain(..).enumerate() {
                    push(held_sample, first + offset, &mut current)?;
                }
                push(sample, index, &mut current)?;
            }
            None => push(sample, index, &mut current)?,
        }
        index += 1;
    }
    // A short silent tail was never proven to be a pause, so it stays.
    let first = index - held.len();
    for (offset, held_sample) in held.drain(..).enumerate() {
        push(held_sample, first + offset, &mut current)?;
    }
    if let Some(segment) = current {
        segment.finish()?;
    }

    Ok(segments)
}

fn frames_per_segment_len(sample_rate: u32, duration: Duration) -> usize {
    ((u128::from(sample_rate) * duration.as_millis()) / 1000) as usize
}

fn frames_per_segment(sample_rate: u32, segment_duration: Duration) -> Result<usize, Error> {
    let frames = (u128::from(sample_rate) * segment_duration.as_millis()) / 1000;
    usize::try_from(frames)
        .ok()
        .filter(|frames| *frames > 0)
        .ok_or(Error::InvalidSegmentDuration(segment_duration))
}

struct SegmentEncoder {
    encoder: MonoStreamEncoder,
    writer: BufWriter<File>,
    pcm: Vec<i16>,
    encoded: Vec<u8>,
    frames: usize,
}

impl SegmentEncoder {
    fn create(path: &Path, sample_rate: u32) -> Result<Self, Error> {
        Ok(Self {
            encoder: MonoStreamEncoder::new(sample_rate)?,
            writer: BufWriter::new(File::create(path)?),
            pcm: Vec::with_capacity(ENCODE_FRAMES),
            encoded: Vec::new(),
            frames: 0,
        })
    }

    fn push(&mut self, sample: f32) -> Result<(), Error> {
        self.pcm.push(f32_to_i16(sample));
        self.frames += 1;

        if self.pcm.len() >= ENCODE_FRAMES {
            self.drain()?;
        }
        Ok(())
    }

    fn drain(&mut self) -> Result<(), Error> {
        self.encoded.clear();
        self.encoder.encode_i16(&self.pcm, &mut self.encoded)?;
        self.writer.write_all(&self.encoded)?;
        self.pcm.clear();
        Ok(())
    }

    fn finish(mut self) -> Result<(), Error> {
        self.drain()?;
        self.encoded.clear();
        self.encoder.flush(&mut self.encoded)?;
        self.writer.write_all(&self.encoded)?;
        self.writer.flush()?;
        self.writer.get_ref().sync_all()?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_per_segment_scales_with_sample_rate() {
        assert_eq!(
            frames_per_segment(16_000, Duration::from_secs(10)).unwrap(),
            160_000
        );
        assert!(frames_per_segment(16_000, Duration::ZERO).is_err());
    }
}
