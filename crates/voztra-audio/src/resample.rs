//! Streaming mono downmixing and high-quality sample-rate conversion via `rubato`.

use rubato::audioadapter_buffers::direct::InterleavedSlice;
use rubato::{
    Async, Fft, FixedAsync, FixedSync, Indexing, Resampler, SincInterpolationParameters,
    SincInterpolationType, WindowFunction,
};

use crate::AudioError;

/// Default input chunk size fed to the resampler on each step.
const DEFAULT_CHUNK_SIZE: usize = 1024;
/// Maximum minimum synchronous FFT block size before switching to sinc `Async`.
const MAX_FFT_MIN_BLOCK: usize = 2048;

/// Downmixes interleaved multi-channel `f32` frames to mono by averaging channels.
///
/// Any trailing incomplete frame is ignored. Non-finite samples are treated as `0.0`.
pub fn downmix_interleaved_to_mono(samples: &[f32], channels: usize, out: &mut Vec<f32>) {
    if channels == 0 || samples.is_empty() {
        return;
    }
    if channels == 1 {
        out.extend(samples.iter().map(|&s| if s.is_finite() { s } else { 0.0 }));
        return;
    }
    let inv = 1.0 / channels as f32;
    out.reserve(samples.len() / channels);
    for frame in samples.chunks_exact(channels) {
        let mut sum = 0.0f32;
        for &sample in frame {
            if sample.is_finite() {
                sum += sample;
            }
        }
        out.push(sum * inv);
    }
}

/// Downmixes planar multi-channel `f32` buffers (all channels of equal length) to mono.
pub fn downmix_planar_to_mono(planes: &[Vec<f32>], frames: usize, out: &mut Vec<f32>) {
    let channels = planes.len();
    if channels == 0 || frames == 0 {
        return;
    }
    if channels == 1 {
        out.extend(
            planes[0]
                .iter()
                .take(frames)
                .map(|&s| if s.is_finite() { s } else { 0.0 }),
        );
        return;
    }
    let inv = 1.0 / channels as f32;
    out.reserve(frames);
    for i in 0..frames {
        let mut sum = 0.0f32;
        for plane in planes {
            let sample = plane[i];
            if sample.is_finite() {
                sum += sample;
            }
        }
        out.push(sum * inv);
    }
}

/// Stateful streaming mono resampler targeting a fixed output sample rate.
///
/// Uses `rubato::Fft` for rational sample-rate pairs with compact FFT sizes
/// (such as 48 kHz, 44.1 kHz, 22.05 kHz, 8 kHz -> 16 kHz) and falls back to
/// `rubato::Async` windowed-sinc interpolation for coprime/arbitrary rates.
///
/// When `input_rate == output_rate`, samples pass through with zero resampling
/// overhead.
pub struct MonoResampler {
    input_rate: u32,
    output_rate: u32,
    resampler: Option<Box<dyn Resampler<f32>>>,
    pending_in: Vec<f32>,
    output_scratch: Vec<f32>,
    delay_to_skip: usize,
    total_in_samples: u64,
    total_out_emitted: u64,
    flushed: bool,
}

impl MonoResampler {
    /// Creates a new mono streaming resampler from `input_rate` Hz to `output_rate` Hz.
    pub fn new(input_rate: u32, output_rate: u32) -> Result<Self, AudioError> {
        if input_rate == 0 || output_rate == 0 {
            return Err(AudioError::InvalidConfig(format!(
                "sample rates must be positive (got {input_rate} -> {output_rate})"
            )));
        }

        if input_rate == output_rate {
            return Ok(Self {
                input_rate,
                output_rate,
                resampler: None,
                pending_in: Vec::new(),
                output_scratch: Vec::new(),
                delay_to_skip: 0,
                total_in_samples: 0,
                total_out_emitted: 0,
                flushed: false,
            });
        }

        let in_usize = input_rate as usize;
        let out_usize = output_rate as usize;
        let min_block = in_usize / gcd(in_usize, out_usize);

        let resampler: Box<dyn Resampler<f32>> = if min_block <= MAX_FFT_MIN_BLOCK {
            let chunk = DEFAULT_CHUNK_SIZE.max(min_block).min(4096);
            Box::new(
                Fft::<f32>::new(in_usize, out_usize, chunk, 1, FixedSync::Input)
                    .map_err(|e| AudioError::Resample(e.to_string()))?,
            )
        } else {
            let params = SincInterpolationParameters {
                sinc_len: 128,
                f_cutoff: Some(0.95),
                interpolation: SincInterpolationType::Linear,
                oversampling_factor: 128,
                window: WindowFunction::BlackmanHarris2,
            };
            let ratio = output_rate as f64 / input_rate as f64;
            Box::new(
                Async::<f32>::new_sinc(
                    ratio,
                    1.1,
                    &params,
                    DEFAULT_CHUNK_SIZE,
                    1,
                    FixedAsync::Input,
                )
                .map_err(|e| AudioError::Resample(e.to_string()))?,
            )
        };

        let delay_to_skip = resampler.output_delay();
        let max_out = resampler.output_frames_max();
        let init_in_cap = resampler_initial_cap(resampler.input_frames_next());

        Ok(Self {
            input_rate,
            output_rate,
            resampler: Some(resampler),
            pending_in: Vec::with_capacity(init_in_cap),
            output_scratch: vec![0.0; max_out],
            delay_to_skip,
            total_in_samples: 0,
            total_out_emitted: 0,
            flushed: false,
        })
    }

    pub fn input_rate(&self) -> u32 {
        self.input_rate
    }

    pub fn output_rate(&self) -> u32 {
        self.output_rate
    }

    pub fn total_in_samples(&self) -> u64 {
        self.total_in_samples
    }

    pub fn total_out_emitted(&self) -> u64 {
        self.total_out_emitted
    }

    /// Pushes mono `f32` samples and appends any ready resampled frames to `out`.
    pub fn push_mono(&mut self, samples: &[f32], out: &mut Vec<f32>) -> Result<(), AudioError> {
        if samples.is_empty() {
            return Ok(());
        }
        self.flushed = false;
        self.total_in_samples = self.total_in_samples.saturating_add(samples.len() as u64);

        let Some(resampler) = self.resampler.as_mut() else {
            out.reserve(samples.len());
            for &sample in samples {
                out.push(if sample.is_finite() { sample } else { 0.0 });
            }
            self.total_out_emitted = self.total_out_emitted.saturating_add(samples.len() as u64);
            return Ok(());
        };

        let max_out = resampler.output_frames_max();
        if self.output_scratch.len() < max_out {
            self.output_scratch.resize(max_out, 0.0);
        }

        self.pending_in.reserve(samples.len());
        for &sample in samples {
            self.pending_in
                .push(if sample.is_finite() { sample } else { 0.0 });
        }

        loop {
            let needed = resampler.input_frames_next();
            if self.pending_in.len() < needed {
                break;
            }
            let input_adapter = InterleavedSlice::new(&self.pending_in, 1, needed)
                .map_err(|e| AudioError::Resample(e.to_string()))?;
            let mut output_adapter =
                InterleavedSlice::new_mut(&mut self.output_scratch, 1, max_out)
                    .map_err(|e| AudioError::Resample(e.to_string()))?;
            let (consumed, produced) = resampler
                .process_into_buffer(&input_adapter, &mut output_adapter, None)
                .map_err(|e| AudioError::Resample(e.to_string()))?;
            self.pending_in.drain(..consumed);

            emit_with_delay_trim(
                &self.output_scratch,
                produced,
                &mut self.delay_to_skip,
                None,
                &mut self.total_out_emitted,
                out,
            );
        }

        Ok(())
    }

    /// Flushes remaining buffered samples and internal resampler delay at EOF.
    ///
    /// Safe to call multiple times; subsequent calls are no-ops until new samples are pushed.
    pub fn flush(&mut self, out: &mut Vec<f32>) -> Result<(), AudioError> {
        if self.flushed {
            return Ok(());
        }
        self.flushed = true;

        let Some(resampler) = self.resampler.as_mut() else {
            return Ok(());
        };

        if self.total_in_samples == 0 {
            return Ok(());
        }

        let max_out = resampler.output_frames_max();
        if self.output_scratch.len() < max_out {
            self.output_scratch.resize(max_out, 0.0);
        }

        let expected_total_out =
            expected_output_frames(self.total_in_samples, self.input_rate, self.output_rate);

        // Drain any remaining partial input chunk first.
        if !self.pending_in.is_empty() {
            let needed = resampler.input_frames_next();
            let valid = self.pending_in.len().min(needed);
            if self.pending_in.len() < needed {
                self.pending_in.resize(needed, 0.0);
            }
            let indexing = Indexing::new().partial_len(valid);
            let input_adapter = InterleavedSlice::new(&self.pending_in, 1, needed)
                .map_err(|e| AudioError::Resample(e.to_string()))?;
            let mut output_adapter =
                InterleavedSlice::new_mut(&mut self.output_scratch, 1, max_out)
                    .map_err(|e| AudioError::Resample(e.to_string()))?;
            let (_consumed, produced) = resampler
                .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
                .map_err(|e| AudioError::Resample(e.to_string()))?;
            self.pending_in.clear();

            emit_with_delay_trim(
                &self.output_scratch,
                produced,
                &mut self.delay_to_skip,
                Some(expected_total_out),
                &mut self.total_out_emitted,
                out,
            );
        }

        // Push silence frames to flush the resampler's internal startup/filter delay.
        let mut guard_iters = 0usize;
        while self.total_out_emitted < expected_total_out {
            let needed = resampler.input_frames_next();
            if self.pending_in.len() < needed {
                self.pending_in.resize(needed, 0.0);
            }
            let indexing = Indexing::new().partial_len(0);
            let input_adapter = InterleavedSlice::new(&self.pending_in, 1, needed)
                .map_err(|e| AudioError::Resample(e.to_string()))?;
            let mut output_adapter =
                InterleavedSlice::new_mut(&mut self.output_scratch, 1, max_out)
                    .map_err(|e| AudioError::Resample(e.to_string()))?;
            let (_consumed, produced) = resampler
                .process_into_buffer(&input_adapter, &mut output_adapter, Some(&indexing))
                .map_err(|e| AudioError::Resample(e.to_string()))?;

            let prev_emitted = self.total_out_emitted;
            let prev_skip = self.delay_to_skip;
            emit_with_delay_trim(
                &self.output_scratch,
                produced,
                &mut self.delay_to_skip,
                Some(expected_total_out),
                &mut self.total_out_emitted,
                out,
            );

            guard_iters += 1;
            if (self.total_out_emitted == prev_emitted && self.delay_to_skip == prev_skip)
                || guard_iters > 1024
            {
                break;
            }
        }

        self.pending_in.clear();
        Ok(())
    }
}

fn emit_with_delay_trim(
    data: &[f32],
    produced: usize,
    delay_to_skip: &mut usize,
    max_total_out: Option<u64>,
    total_out_emitted: &mut u64,
    out: &mut Vec<f32>,
) {
    let available = produced.min(data.len());
    if available == 0 {
        return;
    }

    let skip = (*delay_to_skip).min(available);
    *delay_to_skip -= skip;
    let slice = &data[skip..available];
    if slice.is_empty() {
        return;
    }

    let take = match max_total_out {
        Some(limit) => {
            let remaining = limit.saturating_sub(*total_out_emitted) as usize;
            slice.len().min(remaining)
        }
        None => slice.len(),
    };

    if take > 0 {
        out.reserve(take);
        for &s in &slice[..take] {
            out.push(if s.is_finite() {
                s.clamp(-1.0, 1.0)
            } else {
                0.0
            });
        }
        *total_out_emitted = total_out_emitted.saturating_add(take as u64);
    }
}

fn expected_output_frames(total_in: u64, input_rate: u32, output_rate: u32) -> u64 {
    let num = u128::from(total_in) * u128::from(output_rate) + u128::from(input_rate) / 2;
    (num / u128::from(input_rate)) as u64
}

fn resampler_initial_cap(chunk: usize) -> usize {
    chunk.saturating_mul(2).max(DEFAULT_CHUNK_SIZE)
}

fn gcd(mut a: usize, mut b: usize) -> usize {
    while b != 0 {
        let t = b;
        b = a % b;
        a = t;
    }
    a.max(1)
}
