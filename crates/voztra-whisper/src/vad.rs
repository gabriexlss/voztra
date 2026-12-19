//! Lightweight Voice Activity Detection (energy/RMS + zero-crossing rate)
//! with exact timestamp preservation relative to the original audio block.

/// Expected Whisper input sample rate in Hz.
pub const SAMPLE_RATE: usize = 16_000;

/// Tuning parameters for energy/RMS + ZCR speech segmentation.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct VadConfig {
    /// Analysis frame size in samples (default: 30 ms at 16 kHz = 480 samples).
    pub frame_samples: usize,
    /// Minimum RMS amplitude to treat a frame as voiced/active speech.
    pub rms_threshold: f32,
    /// Maximum zero-crossing rate for active frames (filters pure high-frequency hiss).
    pub max_zcr: f32,
    /// Minimum speech duration in milliseconds before a span is kept.
    pub min_speech_ms: u64,
    /// Minimum silence duration in milliseconds to split adjacent speech spans.
    pub min_silence_ms: u64,
    /// Padding added before and after each speech span, in milliseconds.
    pub speech_pad_ms: u64,
}

impl Default for VadConfig {
    fn default() -> Self {
        Self {
            frame_samples: 480, // 30 ms @ 16 kHz
            rms_threshold: 0.012,
            max_zcr: 0.45,
            min_speech_ms: 200,
            min_silence_ms: 250,
            speech_pad_ms: 150,
        }
    }
}

/// Detected speech interval within a 16 kHz PCM block.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SpeechSpan {
    /// Inclusive start sample index within the original block.
    pub start_sample: usize,
    /// Exclusive end sample index within the original block.
    pub end_sample: usize,
}

impl SpeechSpan {
    pub fn start_secs(self) -> f64 {
        self.start_sample as f64 / SAMPLE_RATE as f64
    }

    pub fn end_secs(self) -> f64 {
        self.end_sample as f64 / SAMPLE_RATE as f64
    }

    pub fn duration_secs(self) -> f64 {
        self.end_sample.saturating_sub(self.start_sample) as f64 / SAMPLE_RATE as f64
    }
}

/// Clamps a segment timestamp measured inside a block (or speech span) to
/// `[0.0, block_duration]` and shifts it by `block_offset`.
pub fn restore_timestamp(
    local_secs: f64,
    span_start_secs: f64,
    block_duration: f64,
    block_offset: f64,
) -> f64 {
    let restored = span_start_secs + local_secs.max(0.0);
    let clamped = if block_duration > 0.0 {
        restored.clamp(0.0, block_duration)
    } else {
        restored.max(0.0)
    };
    block_offset + clamped
}

/// Segments a 16 kHz mono f32 block into active speech spans using frame RMS energy
/// and zero-crossing rate, preserving exact sample indices into `samples`.
pub fn detect_speech_spans(samples: &[f32], config: &VadConfig) -> Vec<SpeechSpan> {
    if samples.is_empty() || config.frame_samples == 0 {
        return Vec::new();
    }

    let frame_len = config.frame_samples;
    let total_samples = samples.len();
    let num_frames = total_samples.div_ceil(frame_len);

    // Compute adaptive noise floor from lower-energy frames so quiet speech still passes.
    let mut rms_values = Vec::with_capacity(num_frames);
    let mut zcr_values = Vec::with_capacity(num_frames);
    for chunk in samples.chunks(frame_len) {
        rms_values.push(frame_rms(chunk));
        zcr_values.push(frame_zcr(chunk));
    }

    let mut sorted_rms = rms_values.clone();
    sorted_rms.sort_by(|a, b| a.total_cmp(b));
    let noise_floor = sorted_rms[sorted_rms.len() / 10];
    let adaptive_threshold = (noise_floor * 3.0).max(config.rms_threshold);

    let min_speech_frames = ms_to_frames(config.min_speech_ms, frame_len);
    let min_silence_frames = ms_to_frames(config.min_silence_ms, frame_len);
    let pad_samples =
        ((config.speech_pad_ms as f64 / 1000.0) * SAMPLE_RATE as f64).round() as usize;

    let mut raw_spans: Vec<SpeechSpan> = Vec::new();
    let mut in_speech = false;
    let mut speech_start_frame = 0usize;
    let mut last_active_frame = 0usize;
    let mut silence_frames = 0usize;

    for (idx, (&rms, &zcr)) in rms_values.iter().zip(zcr_values.iter()).enumerate() {
        let active = rms >= adaptive_threshold && zcr <= config.max_zcr;
        if active {
            if !in_speech {
                in_speech = true;
                speech_start_frame = idx;
            }
            last_active_frame = idx;
            silence_frames = 0;
        } else if in_speech {
            silence_frames += 1;
            if silence_frames >= min_silence_frames {
                let frame_count = last_active_frame.saturating_sub(speech_start_frame) + 1;
                if frame_count >= min_speech_frames {
                    let start = (speech_start_frame * frame_len).saturating_sub(pad_samples);
                    let end = (((last_active_frame + 1) * frame_len).saturating_add(pad_samples))
                        .min(total_samples);
                    raw_spans.push(SpeechSpan {
                        start_sample: start,
                        end_sample: end,
                    });
                }
                in_speech = false;
                silence_frames = 0;
            }
        }
    }

    if in_speech {
        let frame_count = last_active_frame.saturating_sub(speech_start_frame) + 1;
        if frame_count >= min_speech_frames {
            let start = (speech_start_frame * frame_len).saturating_sub(pad_samples);
            let end = (((last_active_frame + 1) * frame_len).saturating_add(pad_samples))
                .min(total_samples);
            raw_spans.push(SpeechSpan {
                start_sample: start,
                end_sample: end,
            });
        }
    }

    merge_overlapping(raw_spans, total_samples)
}

fn merge_overlapping(spans: Vec<SpeechSpan>, total_samples: usize) -> Vec<SpeechSpan> {
    let mut merged: Vec<SpeechSpan> = Vec::with_capacity(spans.len());
    for span in spans {
        let start = span.start_sample.min(total_samples);
        let end = span.end_sample.min(total_samples);
        if end <= start {
            continue;
        }
        if let Some(last) = merged.last_mut()
            && start <= last.end_sample
        {
            last.end_sample = last.end_sample.max(end);
        } else {
            merged.push(SpeechSpan {
                start_sample: start,
                end_sample: end,
            });
        }
    }
    merged
}

fn ms_to_frames(ms: u64, frame_len: usize) -> usize {
    let samples = (ms as f64 / 1000.0) * SAMPLE_RATE as f64;
    (samples / frame_len as f64).ceil().max(1.0) as usize
}

fn frame_rms(samples: &[f32]) -> f32 {
    if samples.is_empty() {
        return 0.0;
    }
    let sum_sq: f64 = samples
        .iter()
        .map(|&s| {
            let v = s as f64;
            v * v
        })
        .sum();
    (sum_sq / samples.len() as f64).sqrt() as f32
}

fn frame_zcr(samples: &[f32]) -> f32 {
    if samples.len() < 2 {
        return 0.0;
    }
    let crossings = samples
        .windows(2)
        .filter(|w| (w[0] >= 0.0 && w[1] < 0.0) || (w[0] < 0.0 && w[1] >= 0.0))
        .count();
    crossings as f32 / (samples.len() - 1) as f32
}
