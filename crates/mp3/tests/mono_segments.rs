mod common;

use std::time::Duration;

use common::{Case, TestResult, decode_mp3_bytes, write_fixture_wav};
use mp3::encode_mono_segments;
use tempfile::tempdir;

#[test]
fn splits_stereo_audio_into_mono_segments() -> TestResult {
    let dir = tempdir()?;
    let source = dir.path().join("source.wav");
    let case = Case {
        channels: 2,
        frames: 16_000 * 5,
        sample_rate: 16_000,
    };
    write_fixture_wav(&source, case)?;

    let segments = encode_mono_segments(&source, dir.path(), Duration::from_secs(2))?;

    assert_eq!(segments.len(), 3, "5s of audio in 2s segments");
    for segment in &segments {
        let (spec, samples) = decode_mp3_bytes(&std::fs::read(segment)?)?;
        assert_eq!(spec.channels, 1, "segments are downmixed to mono");
        assert_eq!(spec.sample_rate, case.sample_rate);
        assert!(!samples.is_empty(), "segment decoded to no audio");
    }

    Ok(())
}

#[test]
fn keeps_short_audio_in_a_single_segment() -> TestResult {
    let dir = tempdir()?;
    let source = dir.path().join("source.wav");
    write_fixture_wav(
        &source,
        Case {
            channels: 1,
            frames: 16_000,
            sample_rate: 16_000,
        },
    )?;

    let segments = encode_mono_segments(&source, dir.path(), Duration::from_secs(600))?;

    assert_eq!(segments.len(), 1);
    Ok(())
}

/// Two seconds of tone, six seconds of exact silence (a pause), two more of tone.
fn paused_recording(path: &std::path::Path) -> TestResult {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 16_000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec)?;
    for frame in 0..16_000 * 10 {
        let paused = (32_000..128_000).contains(&frame);
        writer.write_sample(if paused {
            0.0
        } else {
            ((frame as f32) * 0.3).sin() * 0.5
        })?;
    }
    writer.finalize()?;
    Ok(())
}

#[test]
fn leaves_out_paused_silence_and_reports_where_each_piece_starts() -> TestResult {
    let dir = tempdir()?;
    let source = dir.path().join("paused.wav");
    paused_recording(&source)?;

    let kept = mp3::encode_mono_segments_trimmed(
        &source,
        dir.path(),
        Duration::from_secs(600),
        Some(Duration::from_secs(3)),
    )?;
    let uploaded: f64 = kept
        .iter()
        .map(|segment| {
            let (spec, samples) = decode_mp3_bytes(&std::fs::read(&segment.path)?)?;
            Ok::<_, Box<dyn std::error::Error>>(samples.len() as f64 / f64::from(spec.sample_rate))
        })
        .sum::<Result<f64, _>>()?;

    assert_eq!(kept.len(), 2, "one piece each side of the pause");
    assert!(kept[0].start_secs.abs() < 1e-6);
    assert!(
        (kept[1].start_secs - 8.0).abs() < 1e-3,
        "{}",
        kept[1].start_secs
    );
    assert!(
        uploaded < 4.5,
        "six paused seconds were uploaded: {uploaded}s"
    );

    // Without trimming the pause is part of the upload.
    let whole =
        mp3::encode_mono_segments_trimmed(&source, dir.path(), Duration::from_secs(600), None)?;
    assert_eq!(whole.len(), 1);
    Ok(())
}
