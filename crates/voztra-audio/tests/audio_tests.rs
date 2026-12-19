use std::f32::consts::PI;
use std::io::Cursor;
use std::path::PathBuf;
use std::thread;
use std::time::Duration;

use voztra_audio::{
    AudioBlockIterator, AudioError, CapturePipeline, DecodeConfig, MicCaptureConfig, MonoResampler,
    TARGET_SAMPLE_RATE, decode_blocks, decode_to_16khz_mono, encode_wav_16khz_mono,
    encode_wav_interleaved, list_input_devices,
};

fn benchmark_wav_path() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../assets/benchmark.wav")
}

fn rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples.iter().map(|&s| f64::from(s) * f64::from(s)).sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

/// Goertzel power at `target_freq` Hz for a mono signal sampled at `sample_rate` Hz.
fn goertzel_power(samples: &[f32], sample_rate: f64, target_freq: f64) -> f64 {
    let k = (0.5 + (samples.len() as f64 * target_freq) / sample_rate).floor();
    let omega = (2.0 * std::f64::consts::PI * k) / samples.len() as f64;
    let coeff = 2.0 * omega.cos();
    let mut s_prev = 0.0f64;
    let mut s_prev2 = 0.0f64;
    for &sample in samples {
        let s = f64::from(sample) + coeff * s_prev - s_prev2;
        s_prev2 = s_prev;
        s_prev = s;
    }
    let power = s_prev2 * s_prev2 + s_prev * s_prev - coeff * s_prev * s_prev2;
    power / (samples.len() as f64 * samples.len() as f64)
}

fn sine_wave_interleaved(
    sample_rate: u32,
    duration_secs: f32,
    freq_hz: f32,
    channels: u16,
    phase_invert_right: bool,
) -> Vec<f32> {
    let frames = (sample_rate as f32 * duration_secs).round() as usize;
    let mut out = Vec::with_capacity(frames * usize::from(channels));
    for n in 0..frames {
        let t = n as f32 / sample_rate as f32;
        let s = 0.5 * (2.0 * PI * freq_hz * t).sin();
        for ch in 0..channels {
            if phase_invert_right && ch % 2 == 1 {
                out.push(-s);
            } else {
                out.push(s);
            }
        }
    }
    out
}

#[test]
fn decodes_bundled_benchmark_wav() {
    let path = benchmark_wav_path();
    assert!(
        path.exists(),
        "missing benchmark fixture at {}",
        path.display()
    );

    let (samples, total_duration) = decode_to_16khz_mono(&path).expect("decode benchmark.wav");
    assert!(!samples.is_empty());
    assert!(
        samples
            .iter()
            .all(|s| s.is_finite() && (-1.0..=1.0).contains(s))
    );

    let decoded_secs = samples.len() as f64 / f64::from(TARGET_SAMPLE_RATE);
    assert!(
        (decoded_secs - 9.99855).abs() < 0.05,
        "unexpected decoded duration: {decoded_secs:.5}s"
    );
    if let Some(dur) = total_duration {
        assert!(
            (dur - 9.99855).abs() < 0.05,
            "unexpected container duration: {dur:.5}s"
        );
    }

    let level = rms(&samples);
    assert!(
        level > 0.001,
        "expected non-silent benchmark audio, got RMS={level}"
    );
}

#[test]
fn resamples_48khz_stereo_to_16khz_mono_preserving_frequency_and_duration() {
    let duration_secs = 2.0f32;
    let interleaved = sine_wave_interleaved(48_000, duration_secs, 440.0, 2, false);
    let wav_bytes = encode_wav_interleaved(&interleaved, 48_000, 2);

    let iter = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(wav_bytes)),
        None, // no extension hint — must probe container contents
        DecodeConfig::default(),
    )
    .expect("open 48kHz stereo WAV without extension");

    let mut samples = Vec::new();
    for block in iter {
        samples.extend_from_slice(&block.expect("decode block").samples);
    }

    let expected_samples = (f64::from(duration_secs) * f64::from(TARGET_SAMPLE_RATE)) as usize;
    assert!(
        samples.len().abs_diff(expected_samples) <= 16,
        "expected ~{expected_samples} samples, got {}",
        samples.len()
    );

    let p_440 = goertzel_power(&samples, f64::from(TARGET_SAMPLE_RATE), 440.0);
    let p_1000 = goertzel_power(&samples, f64::from(TARGET_SAMPLE_RATE), 1000.0);
    assert!(
        p_440 > 0.04,
        "expected strong 440 Hz tone after resampling, got power={p_440}"
    );
    assert!(
        p_440 > p_1000 * 100.0,
        "expected 440 Hz to dominate over 1000 Hz ({p_440} vs {p_1000})"
    );
}

#[test]
fn stereo_downmix_averages_channels() {
    let interleaved = sine_wave_interleaved(48_000, 0.5, 440.0, 2, true);
    let wav_bytes = encode_wav_interleaved(&interleaved, 48_000, 2);
    let samples: Vec<f32> = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(wav_bytes)),
        None,
        DecodeConfig::default(),
    )
    .expect("open phase-inverted stereo WAV")
    .flat_map(|b| b.expect("block").samples)
    .collect();

    assert!(!samples.is_empty());
    assert!(
        rms(&samples) < 1e-4,
        "opposite-phase stereo channels should cancel to near zero, got RMS={}",
        rms(&samples)
    );
}

#[test]
fn chunking_without_overlap_splits_and_drains_cleanly() {
    let mono = sine_wave_interleaved(16_000, 5.0, 440.0, 1, false);
    let wav_bytes = encode_wav_16khz_mono(&mono);

    let cfg = DecodeConfig {
        block_seconds: 2.0,
        overlap_secs: 0.0,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let blocks: Vec<_> =
        AudioBlockIterator::from_media_source(Box::new(Cursor::new(wav_bytes)), Some("wav"), cfg)
            .expect("open")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect blocks");

    assert_eq!(blocks.len(), 3);
    assert!((blocks[0].offset_secs - 0.0).abs() < 1e-6);
    assert!((blocks[0].duration_secs - 2.0).abs() < 1e-6);
    assert!((blocks[1].offset_secs - 2.0).abs() < 1e-6);
    assert!((blocks[1].duration_secs - 2.0).abs() < 1e-6);
    assert!((blocks[2].offset_secs - 4.0).abs() < 1e-6);
    assert!((blocks[2].duration_secs - 1.0).abs() < 1e-6);
    assert_eq!(
        blocks.iter().map(|b| b.samples.len()).sum::<usize>(),
        80_000
    );
}

#[test]
fn chunking_with_overlap_retains_exact_overlap_samples() {
    // 5.2s audio with 2.0s blocks and 0.5s overlap -> step = 1.5s.
    // Expected offsets: 0.0 (2.0s), 1.5 (2.0s), 3.0 (2.0s), 4.5 (0.7s).
    let mono = sine_wave_interleaved(16_000, 5.2, 330.0, 1, false);
    let wav_bytes = encode_wav_16khz_mono(&mono);

    let cfg = DecodeConfig {
        block_seconds: 2.0,
        overlap_secs: 0.5,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let blocks: Vec<_> =
        AudioBlockIterator::from_media_source(Box::new(Cursor::new(wav_bytes)), None, cfg)
            .expect("open")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect");

    assert_eq!(blocks.len(), 4);
    let expected_offsets = [0.0, 1.5, 3.0, 4.5];
    let expected_durations = [2.0, 2.0, 2.0, 0.7];
    for (i, block) in blocks.iter().enumerate() {
        assert!((block.offset_secs - expected_offsets[i]).abs() < 1e-6);
        assert!((block.duration_secs - expected_durations[i]).abs() < 1e-4);
    }

    let overlap_samples = 8_000;
    assert_eq!(
        &blocks[0].samples[blocks[0].samples.len() - overlap_samples..],
        &blocks[1].samples[..overlap_samples]
    );
    assert_eq!(
        &blocks[1].samples[blocks[1].samples.len() - overlap_samples..],
        &blocks[2].samples[..overlap_samples]
    );
    assert_eq!(
        &blocks[2].samples[blocks[2].samples.len() - overlap_samples..],
        &blocks[3].samples[..overlap_samples]
    );
}

#[test]
fn chunking_with_overlap_skips_redundant_overlap_only_tail() {
    // Exactly 5.0s with 2.0s blocks and 0.5s overlap -> step = 1.5s.
    // Block 0: [0.0, 2.0), Block 1: [1.5, 3.5), Block 2: [3.0, 5.0).
    // Remaining [4.5, 5.0) is purely overlap already emitted in Block 2.
    let mono = sine_wave_interleaved(16_000, 5.0, 330.0, 1, false);
    let wav_bytes = encode_wav_16khz_mono(&mono);
    let cfg = DecodeConfig {
        block_seconds: 2.0,
        overlap_secs: 0.5,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let blocks: Vec<_> =
        AudioBlockIterator::from_media_source(Box::new(Cursor::new(wav_bytes)), None, cfg)
            .expect("open")
            .collect::<Result<Vec<_>, _>>()
            .expect("collect");

    assert_eq!(blocks.len(), 3);
    assert!((blocks[2].offset_secs - 3.0).abs() < 1e-6);
    assert!((blocks[2].duration_secs - 2.0).abs() < 1e-6);
}

#[test]
fn probes_by_container_content_ignoring_wrong_extension() {
    let mono = sine_wave_interleaved(16_000, 0.5, 440.0, 1, false);
    let wav_bytes = encode_wav_16khz_mono(&mono);

    let blocks: Vec<_> = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(wav_bytes)),
        Some("mp3"), // intentionally misleading extension
        DecodeConfig::default(),
    )
    .expect("valid WAV should probe even with .mp3 extension hint")
    .collect::<Result<Vec<_>, _>>()
    .expect("decode");

    assert_eq!(blocks.iter().map(|b| b.samples.len()).sum::<usize>(), 8_000);
}

#[test]
fn rejects_invalid_and_empty_audio() {
    let corrupt = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(b"not valid audio data".to_vec())),
        Some("wav"),
        DecodeConfig::default(),
    );
    assert!(matches!(corrupt, Err(AudioError::Probe(_))));

    let empty_wav = encode_wav_16khz_mono(&[]);
    let mut iter = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(empty_wav)),
        Some("wav"),
        DecodeConfig::default(),
    )
    .expect("empty WAV container header is valid");
    let first = iter.next().expect("should yield EmptyAudio error");
    assert!(matches!(first, Err(AudioError::EmptyAudio)));
    assert!(iter.next().is_none());
}

#[test]
fn wav_encode_decode_round_trip() {
    let original = sine_wave_interleaved(16_000, 1.0, 523.25, 1, false);
    let wav = encode_wav_16khz_mono(&original);

    let decoded: Vec<f32> = AudioBlockIterator::from_media_source(
        Box::new(Cursor::new(wav)),
        None,
        DecodeConfig::for_live(),
    )
    .expect("open encoded WAV")
    .flat_map(|b| b.expect("block").samples)
    .collect();

    assert_eq!(decoded.len(), original.len());
    let max_err = original
        .iter()
        .zip(decoded.iter())
        .map(|(a, b)| (a - b).abs())
        .fold(0.0f32, f32::max);
    assert!(
        max_err < 1e-3,
        "max PCM16 round-trip error too high: {max_err}"
    );
}

#[test]
fn async_sinc_fallback_handles_coprime_sample_rate() {
    let input = sine_wave_interleaved(48_001, 1.0, 440.0, 1, false);
    let mut resampler = MonoResampler::new(48_001, 16_000).expect("build async sinc resampler");
    let mut out = Vec::new();
    for chunk in input.chunks(513) {
        resampler.push_mono(chunk, &mut out).expect("push");
    }
    resampler.flush(&mut out).expect("flush");

    assert!(
        out.len().abs_diff(16_000) <= 32,
        "expected ~16000 samples, got {}",
        out.len()
    );
    let p_440 = goertzel_power(&out, 16_000.0, 440.0);
    assert!(p_440 > 0.03, "expected 440 Hz tone preserved, got {p_440}");
}

#[test]
fn decode_blocks_helper_works_on_benchmark() {
    let blocks =
        decode_blocks(benchmark_wav_path(), DecodeConfig::for_live()).expect("decode_blocks");
    assert_eq!(blocks.len(), 10);
    for (idx, block) in blocks.iter().enumerate() {
        assert!((block.offset_secs - idx as f64).abs() < 1e-6);
    }
}

#[test]
fn capture_pipeline_resamples_and_flushes_on_finish() {
    let config = MicCaptureConfig {
        device_id: None,
        frame_duration_secs: 0.25,
        queue_capacity: 32,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let (pipeline, sender, rx) =
        CapturePipeline::start(48_000, 2, &config).expect("start pipeline");

    let producer = thread::spawn(move || {
        let interleaved = sine_wave_interleaved(48_000, 1.0, 440.0, 2, false);
        for chunk in interleaved.chunks(960) {
            assert!(sender.try_push_interleaved(chunk.to_vec()));
            thread::sleep(Duration::from_millis(1));
        }
    });

    producer.join().expect("producer finished");
    pipeline.finish().expect("graceful finish");

    let mut total_samples = 0usize;
    let mut prev_offset = 0.0f64;
    let mut frame_count = 0usize;
    while let Ok(item) = rx.recv() {
        let frame = item.expect("valid frame");
        assert!(frame.offset_secs >= prev_offset);
        prev_offset = frame.offset_secs;
        total_samples += frame.samples.len();
        frame_count += 1;
    }

    assert!(
        frame_count >= 4,
        "expected at least 4 frames of 0.25s, got {frame_count}"
    );
    assert!(
        total_samples.abs_diff(16_000) <= 32,
        "expected ~16000 flushed samples, got {total_samples}"
    );
}

#[test]
fn capture_pipeline_detects_backpressure_overflow() {
    let config = MicCaptureConfig {
        device_id: None,
        frame_duration_secs: 0.05,
        queue_capacity: 2,
        target_sample_rate: TARGET_SAMPLE_RATE,
    };
    let (pipeline, sender, _rx) = CapturePipeline::start(16_000, 1, &config).expect("start");

    // Push far more frames than the bounded queue can hold without reading `_rx`.
    let mut saw_backpressure = false;
    for _ in 0..50 {
        if !sender.try_push_interleaved(vec![0.1f32; 800]) {
            saw_backpressure = true;
            break;
        }
        thread::sleep(Duration::from_millis(2));
    }

    let finish_result = pipeline.finish();
    assert!(
        saw_backpressure || matches!(finish_result, Err(AudioError::QueueOverflow)),
        "expected bounded queue backpressure or QueueOverflow"
    );
}

#[test]
fn capture_pipeline_cancel_exits_promptly() {
    let config = MicCaptureConfig::default();
    let (pipeline, sender, _rx) = CapturePipeline::start(48_000, 1, &config).expect("start");
    let _ = sender.try_push_interleaved(vec![0.0; 4800]);
    pipeline.cancel();
}

#[test]
fn list_input_devices_does_not_panic_in_headless_env() {
    let devices = list_input_devices();
    for dev in devices {
        assert!(!dev.id.is_empty());
        assert!(!dev.name.is_empty());
    }
}

#[test]
fn config_validation_rejects_bad_parameters() {
    assert!(
        DecodeConfig {
            block_seconds: 0.0,
            ..Default::default()
        }
        .validate()
        .is_err()
    );

    assert!(
        DecodeConfig {
            block_seconds: 10.0,
            overlap_secs: 10.0,
            ..Default::default()
        }
        .validate()
        .is_err()
    );

    assert!(
        DecodeConfig {
            overlap_secs: -1.0,
            ..Default::default()
        }
        .validate()
        .is_err()
    );

    assert!(
        MicCaptureConfig {
            queue_capacity: 0,
            ..Default::default()
        }
        .validate()
        .is_err()
    );
}
