//! Local benchmark runner executing against the bundled `assets/benchmark.wav` clip.

use std::path::Path;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::thread;
use std::time::{Duration, Instant};

use voztra_protocol::BenchmarkResult;

use crate::engine::{AudioBlock, DEFAULT_BEAM_SIZE, TranscribeConfig, WhisperEngine};
use crate::error::{Result, WhisperEngineError};
use crate::vad::SAMPLE_RATE;

/// Embedded bundled benchmark WAV clip (`assets/benchmark.wav`).
pub const BUNDLED_BENCHMARK_WAV: &[u8] = include_bytes!("../../../assets/benchmark.wav");

/// Runs the standard local benchmark (`language = "pt"`, `vad = true`, `beam_size = 5`)
/// on the bundled `assets/benchmark.wav` clip while sampling current process RSS every 50 ms.
pub fn run_benchmark(engine: &WhisperEngine, cancel: Arc<AtomicBool>) -> Result<BenchmarkResult> {
    let samples = decode_wav_to_16k_mono(BUNDLED_BENCHMARK_WAV)?;
    run_benchmark_samples(engine, samples, cancel)
}

/// Runs the standard benchmark against a custom WAV file on disk.
pub fn run_benchmark_file(
    engine: &WhisperEngine,
    wav_path: &Path,
    cancel: Arc<AtomicBool>,
) -> Result<BenchmarkResult> {
    let bytes = std::fs::read(wav_path)?;
    let samples = decode_wav_to_16k_mono(&bytes)?;
    run_benchmark_samples(engine, samples, cancel)
}

/// Runs the standard benchmark against pre-decoded 16 kHz mono f32 samples.
pub fn run_benchmark_samples(
    engine: &WhisperEngine,
    samples: Vec<f32>,
    cancel: Arc<AtomicBool>,
) -> Result<BenchmarkResult> {
    let loaded = engine
        .loaded_options()
        .cloned()
        .ok_or(WhisperEngineError::ModelNotLoaded)?;
    if samples.is_empty() {
        return Err(WhisperEngineError::NoAudioSamples);
    }

    let mut bench_options = loaded.clone();
    bench_options.language = "pt".to_string();
    bench_options.vad = true;

    let stop = Arc::new(AtomicBool::new(false));
    let peak_rss = Arc::new(AtomicU64::new(current_process_rss_bytes()));
    let monitor_stop = Arc::clone(&stop);
    let monitor_peak = Arc::clone(&peak_rss);

    let monitor = thread::spawn(move || {
        while !monitor_stop.load(Ordering::Relaxed) {
            let rss = current_process_rss_bytes();
            monitor_peak.fetch_max(rss, Ordering::Relaxed);
            thread::sleep(Duration::from_millis(50));
        }
    });

    let duration = samples.len() as f64 / SAMPLE_RATE as f64;
    let started = Instant::now();
    let block = AudioBlock {
        offset: 0.0,
        samples,
        total_duration: duration,
    };
    let config = TranscribeConfig {
        beam_size: DEFAULT_BEAM_SIZE,
        ..TranscribeConfig::default()
    };

    let result = engine.transcribe_blocks(vec![block], &bench_options, &config, cancel, |_| {});

    stop.store(true, Ordering::Relaxed);
    let _ = monitor.join();

    result?;

    let elapsed = started.elapsed().as_secs_f64();
    let speed = duration / elapsed.max(0.001);
    let peak = peak_rss
        .load(Ordering::Relaxed)
        .max(current_process_rss_bytes());

    Ok(BenchmarkResult {
        duration,
        elapsed,
        speed,
        peak_ram: peak,
        options: loaded,
    })
}

/// Decodes a standard PCM/IEEE-float WAV byte slice to mono 16 kHz f32 in `[-1.0, 1.0]`.
pub fn decode_wav_to_16k_mono(bytes: &[u8]) -> Result<Vec<f32>> {
    if bytes.len() < 44 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WAVE" {
        return Err(WhisperEngineError::AudioDecode(
            "invalid WAV header".to_string(),
        ));
    }

    let mut pos = 12usize;
    let mut audio_format = 0u16;
    let mut channels = 0u16;
    let mut sample_rate = 0u32;
    let mut bits_per_sample = 0u16;
    let mut data_slice: Option<&[u8]> = None;

    while pos + 8 <= bytes.len() {
        let chunk_id = &bytes[pos..pos + 4];
        let chunk_size = u32::from_le_bytes([
            bytes[pos + 4],
            bytes[pos + 5],
            bytes[pos + 6],
            bytes[pos + 7],
        ]) as usize;
        pos += 8;
        if pos + chunk_size > bytes.len() {
            return Err(WhisperEngineError::AudioDecode(
                "truncated WAV chunk".to_string(),
            ));
        }
        let payload = &bytes[pos..pos + chunk_size];
        match chunk_id {
            b"fmt " if payload.len() >= 16 => {
                audio_format = u16::from_le_bytes([payload[0], payload[1]]);
                channels = u16::from_le_bytes([payload[2], payload[3]]);
                sample_rate = u32::from_le_bytes([payload[4], payload[5], payload[6], payload[7]]);
                bits_per_sample = u16::from_le_bytes([payload[14], payload[15]]);
            }
            b"data" => {
                data_slice = Some(payload);
            }
            _ => {}
        }
        pos += chunk_size + (chunk_size & 1);
    }

    let data = data_slice
        .ok_or_else(|| WhisperEngineError::AudioDecode("missing WAV data chunk".to_string()))?;
    if channels == 0 || sample_rate == 0 {
        return Err(WhisperEngineError::AudioDecode(
            "missing WAV fmt chunk".to_string(),
        ));
    }

    let mono: Vec<f32> = match (audio_format, bits_per_sample) {
        (1, 16) => decode_pcm16_mono(data, channels as usize),
        (1, 32) => decode_pcm32_mono(data, channels as usize),
        (3, 32) => decode_f32_mono(data, channels as usize),
        _ => {
            return Err(WhisperEngineError::AudioDecode(format!(
                "unsupported WAV format {audio_format} / {bits_per_sample}-bit"
            )));
        }
    };

    if mono.is_empty() {
        return Err(WhisperEngineError::NoAudioSamples);
    }

    if sample_rate == SAMPLE_RATE as u32 {
        Ok(mono)
    } else {
        Ok(resample_linear(&mono, sample_rate, SAMPLE_RATE as u32))
    }
}

fn decode_pcm16_mono(data: &[u8], channels: usize) -> Vec<f32> {
    let frame_bytes = channels * 2;
    data.chunks_exact(frame_bytes)
        .map(|frame| {
            let mut sum = 0.0f32;
            for ch in frame.as_chunks::<2>().0 {
                let s = i16::from_le_bytes(*ch);
                sum += (s as f32 / 32768.0).clamp(-1.0, 1.0);
            }
            sum / channels as f32
        })
        .collect()
}

fn decode_pcm32_mono(data: &[u8], channels: usize) -> Vec<f32> {
    let frame_bytes = channels * 4;
    data.chunks_exact(frame_bytes)
        .map(|frame| {
            let mut sum = 0.0f32;
            for ch in frame.as_chunks::<4>().0 {
                let s = i32::from_le_bytes(*ch);
                sum += (s as f32 / 2_147_483_648.0).clamp(-1.0, 1.0);
            }
            sum / channels as f32
        })
        .collect()
}

fn decode_f32_mono(data: &[u8], channels: usize) -> Vec<f32> {
    let frame_bytes = channels * 4;
    data.chunks_exact(frame_bytes)
        .map(|frame| {
            let mut sum = 0.0f32;
            for ch in frame.as_chunks::<4>().0 {
                let s = f32::from_le_bytes(*ch);
                sum += s.clamp(-1.0, 1.0);
            }
            sum / channels as f32
        })
        .collect()
}

fn resample_linear(input: &[f32], src_rate: u32, dst_rate: u32) -> Vec<f32> {
    if input.is_empty() || src_rate == 0 || dst_rate == 0 {
        return Vec::new();
    }
    let ratio = src_rate as f64 / dst_rate as f64;
    let out_len = ((input.len() as f64 * dst_rate as f64) / src_rate as f64).round() as usize;
    let mut output = Vec::with_capacity(out_len);
    for i in 0..out_len {
        let src_pos = i as f64 * ratio;
        let idx = src_pos.floor() as usize;
        let frac = (src_pos - idx as f64) as f32;
        let a = input[idx.min(input.len() - 1)];
        let b = input[(idx + 1).min(input.len() - 1)];
        output.push(a + (b - a) * frac);
    }
    output
}

/// Samples current process Resident Set Size (RSS) in bytes.
pub fn current_process_rss_bytes() -> u64 {
    #[cfg(target_os = "linux")]
    {
        if let Ok(statm) = std::fs::read_to_string("/proc/self/statm")
            && let Some(rss_pages) = statm.split_whitespace().nth(1)
            && let Ok(pages) = rss_pages.parse::<u64>()
        {
            return pages.saturating_mul(linux_page_size());
        }
        0
    }
    #[cfg(not(target_os = "linux"))]
    {
        0
    }
}

#[cfg(target_os = "linux")]
fn linux_page_size() -> u64 {
    4096
}
