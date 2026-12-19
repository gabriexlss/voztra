//! Cross-platform microphone enumeration and bounded live capture via `cpal` + `rubato`.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, SyncSender, TrySendError};
use std::thread::{self, JoinHandle};

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{SampleFormat, Stream, StreamConfig};

use crate::resample::{MonoResampler, downmix_interleaved_to_mono};
use crate::wav::{encode_wav_mono, f32_to_pcm16_le};
use crate::{
    AudioError, DEFAULT_LIVE_BLOCK_SECONDS, DEFAULT_MIC_QUEUE_CAPACITY, TARGET_SAMPLE_RATE,
};

/// Metadata describing a discovered audio input device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AudioInputDevice {
    /// Stable backend identifier for the device.
    pub id: String,
    /// Human-readable device name.
    pub name: String,
    /// Whether this device is the host's default input device.
    pub is_default: bool,
    /// Device default input sample rate in Hz.
    pub default_sample_rate: u32,
    /// Device default input channel count.
    pub default_channels: u16,
}

/// Configuration for [`MicrophoneCapture`] and [`CapturePipeline`].
#[derive(Debug, Clone, PartialEq)]
pub struct MicCaptureConfig {
    /// Optional target device ID from [`list_input_devices`]. Uses the default device if `None`.
    pub device_id: Option<String>,
    /// Target duration of each emitted [`MicFrame`] in seconds (default `1.0`).
    pub frame_duration_secs: f64,
    /// Bounded channel capacity between capture and consumer (default `64`).
    pub queue_capacity: usize,
    /// Output sample rate in Hz (default `16_000`).
    pub target_sample_rate: u32,
}

impl Default for MicCaptureConfig {
    fn default() -> Self {
        Self {
            device_id: None,
            frame_duration_secs: DEFAULT_LIVE_BLOCK_SECONDS,
            queue_capacity: DEFAULT_MIC_QUEUE_CAPACITY,
            target_sample_rate: TARGET_SAMPLE_RATE,
        }
    }
}

impl MicCaptureConfig {
    /// Validates configuration and returns the target frame length in output samples.
    pub fn validate(&self) -> Result<usize, AudioError> {
        if self.target_sample_rate == 0 {
            return Err(AudioError::InvalidConfig(
                "target_sample_rate must be greater than zero".to_string(),
            ));
        }
        if !self.frame_duration_secs.is_finite() || self.frame_duration_secs <= 0.0 {
            return Err(AudioError::InvalidConfig(format!(
                "frame_duration_secs must be finite and positive (got {})",
                self.frame_duration_secs
            )));
        }
        if self.queue_capacity == 0 {
            return Err(AudioError::InvalidConfig(
                "queue_capacity must be at least 1".to_string(),
            ));
        }
        let frame_samples = (self.frame_duration_secs * f64::from(self.target_sample_rate))
            .round()
            .max(1.0) as usize;
        Ok(frame_samples)
    }
}

/// A captured mono audio frame already resampled to the target rate (default 16 kHz).
#[derive(Debug, Clone, PartialEq)]
pub struct MicFrame {
    /// Normalized mono samples in `[-1.0, 1.0]`.
    pub samples: Vec<f32>,
    /// Start offset of this frame in seconds relative to stream start.
    pub offset_secs: f64,
    /// Duration of this frame in seconds.
    pub duration_secs: f64,
}

impl MicFrame {
    /// Encodes this frame as little-endian PCM16 bytes.
    pub fn to_pcm16_le(&self) -> Vec<u8> {
        f32_to_pcm16_le(&self.samples)
    }

    /// Encodes this frame as a RIFF WAV byte buffer at `sample_rate` Hz.
    pub fn to_wav(&self, sample_rate: u32) -> Vec<u8> {
        encode_wav_mono(&self.samples, sample_rate)
    }
}

/// Enumerates available audio input devices on the default host.
///
/// In headless environments with no audio hardware or unavailable audio daemons,
/// returns an empty `Vec` instead of failing.
pub fn list_input_devices() -> Vec<AudioInputDevice> {
    let host = cpal::default_host();
    let default_id = host
        .default_input_device()
        .and_then(|dev| dev.id().ok())
        .map(|id| id.to_string());

    let Ok(devices) = host.input_devices() else {
        return Vec::new();
    };

    let mut result = Vec::new();
    for device in devices {
        let Ok(config) = device.default_input_config() else {
            continue;
        };
        let id = device
            .id()
            .map(|id| id.to_string())
            .unwrap_or_else(|_| device.to_string());
        let name = device
            .description()
            .map(|d| d.name().to_string())
            .unwrap_or_else(|_| device.to_string());
        let is_default = default_id.as_deref() == Some(id.as_str());
        result.push(AudioInputDevice {
            id,
            name,
            is_default,
            default_sample_rate: config.sample_rate(),
            default_channels: config.channels(),
        });
    }
    result
}

/// Hardware-independent streaming capture pipeline (bounded raw queue -> resampler thread -> bounded frame queue).
///
/// Separating this from `cpal::Stream` guarantees that `rubato` resampling never runs on
/// the real-time audio callback thread, enforces bounded memory under slow consumers, and
/// enables thorough unit testing without audio hardware.
pub struct CapturePipeline {
    raw_tx: Option<SyncSender<RawChunk>>,
    cancel_flag: Arc<AtomicBool>,
    overflow_flag: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
}

#[derive(Debug)]
enum RawChunk {
    Samples(Vec<f32>),
    Error(AudioError),
}

/// Non-blocking sender handle suitable for use inside real-time audio callbacks.
#[derive(Clone)]
pub struct CaptureSender {
    raw_tx: SyncSender<RawChunk>,
    cancel_flag: Arc<AtomicBool>,
    overflow_flag: Arc<AtomicBool>,
}

impl CaptureSender {
    /// Pushes interleaved multi-channel `f32` samples without blocking.
    ///
    /// If the bounded queue is full, sets the overflow flag and returns `false`.
    pub fn try_push_interleaved(&self, samples: Vec<f32>) -> bool {
        if self.cancel_flag.load(Ordering::Relaxed) || samples.is_empty() {
            return false;
        }
        match self.raw_tx.try_send(RawChunk::Samples(samples)) {
            Ok(()) => true,
            Err(TrySendError::Full(_)) => {
                self.overflow_flag.store(true, Ordering::Release);
                false
            }
            Err(TrySendError::Disconnected(_)) => false,
        }
    }

    /// Reports a stream error from the audio callback without blocking.
    pub fn try_push_error(&self, error: AudioError) {
        let _ = self.raw_tx.try_send(RawChunk::Error(error));
    }
}

/// Bounded receiver yielding resampled [`MicFrame`]s or terminal capture errors.
pub type FrameReceiver = Receiver<Result<MicFrame, AudioError>>;

/// Active native microphone capture handle and frame stream returned by [`CapturePipeline::start`].
pub type StartedPipeline = (CapturePipeline, CaptureSender, FrameReceiver);

impl CapturePipeline {
    /// Starts a new capture pipeline worker thread.
    pub fn start(
        input_rate: u32,
        input_channels: u16,
        config: &MicCaptureConfig,
    ) -> Result<StartedPipeline, AudioError> {
        let frame_samples = config.validate()?;
        if input_channels == 0 {
            return Err(AudioError::InvalidConfig(
                "input_channels must be at least 1".to_string(),
            ));
        }

        let resampler = MonoResampler::new(input_rate, config.target_sample_rate)?;
        let queue_capacity = config.queue_capacity;
        let target_rate = config.target_sample_rate;

        let (raw_tx, raw_rx) = mpsc::sync_channel::<RawChunk>(queue_capacity);
        let (frame_tx, frame_rx) =
            mpsc::sync_channel::<Result<MicFrame, AudioError>>(queue_capacity);

        let cancel_flag = Arc::new(AtomicBool::new(false));
        let overflow_flag = Arc::new(AtomicBool::new(false));

        let sender = CaptureSender {
            raw_tx: raw_tx.clone(),
            cancel_flag: Arc::clone(&cancel_flag),
            overflow_flag: Arc::clone(&overflow_flag),
        };

        let worker_cancel = Arc::clone(&cancel_flag);
        let worker_overflow = Arc::clone(&overflow_flag);
        let worker = thread::Builder::new()
            .name("voztra-mic-resample".to_string())
            .spawn(move || {
                run_pipeline_worker(
                    raw_rx,
                    frame_tx,
                    resampler,
                    usize::from(input_channels),
                    target_rate,
                    frame_samples,
                    worker_cancel,
                    worker_overflow,
                );
            })
            .map_err(|e| AudioError::Capture(format!("failed to spawn capture worker: {e}")))?;

        let pipeline = Self {
            raw_tx: Some(raw_tx),
            cancel_flag,
            overflow_flag,
            worker: Some(worker),
        };
        Ok((pipeline, sender, frame_rx))
    }

    /// Gracefully stops accepting new samples, flushes remaining buffered audio, and waits for completion.
    pub fn finish(mut self) -> Result<(), AudioError> {
        // Drop sender so the worker drains `raw_rx`, flushes the resampler, and exits cleanly.
        self.raw_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
        if self.overflow_flag.load(Ordering::Acquire) {
            return Err(AudioError::QueueOverflow);
        }
        Ok(())
    }

    /// Immediately aborts capture without flushing remaining audio.
    pub fn cancel(mut self) {
        self.cancel_flag.store(true, Ordering::Release);
        self.raw_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

impl Drop for CapturePipeline {
    fn drop(&mut self) {
        self.cancel_flag.store(true, Ordering::Release);
        self.raw_tx.take();
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn run_pipeline_worker(
    raw_rx: Receiver<RawChunk>,
    frame_tx: SyncSender<Result<MicFrame, AudioError>>,
    mut resampler: MonoResampler,
    input_channels: usize,
    target_rate: u32,
    frame_samples: usize,
    cancel_flag: Arc<AtomicBool>,
    overflow_flag: Arc<AtomicBool>,
) {
    let mut mono_scratch = Vec::new();
    let mut pending_out = Vec::new();
    let mut next_offset: u64 = 0;

    while let Ok(chunk) = raw_rx.recv() {
        if cancel_flag.load(Ordering::Acquire) {
            return;
        }
        if overflow_flag.load(Ordering::Acquire) {
            let _ = frame_tx.try_send(Err(AudioError::QueueOverflow));
            return;
        }

        match chunk {
            RawChunk::Error(err) => {
                let _ = frame_tx.try_send(Err(err));
                return;
            }
            RawChunk::Samples(interleaved) => {
                mono_scratch.clear();
                downmix_interleaved_to_mono(&interleaved, input_channels, &mut mono_scratch);
                if let Err(err) = resampler.push_mono(&mono_scratch, &mut pending_out) {
                    let _ = frame_tx.try_send(Err(err));
                    return;
                }

                while pending_out.len() >= frame_samples {
                    if cancel_flag.load(Ordering::Acquire) {
                        return;
                    }
                    let samples: Vec<f32> = pending_out.drain(..frame_samples).collect();
                    let offset_secs = next_offset as f64 / f64::from(target_rate);
                    let duration_secs = samples.len() as f64 / f64::from(target_rate);
                    next_offset = next_offset.saturating_add(samples.len() as u64);

                    if send_frame_or_overflow(
                        &frame_tx,
                        MicFrame {
                            samples,
                            offset_secs,
                            duration_secs,
                        },
                        &overflow_flag,
                    ) {
                        return;
                    }
                }
            }
        }
    }

    if cancel_flag.load(Ordering::Acquire) {
        return;
    }

    if overflow_flag.load(Ordering::Acquire) {
        let _ = frame_tx.try_send(Err(AudioError::QueueOverflow));
        return;
    }

    if let Err(err) = resampler.flush(&mut pending_out) {
        let _ = frame_tx.try_send(Err(err));
        return;
    }

    while !pending_out.is_empty() {
        if cancel_flag.load(Ordering::Acquire) {
            return;
        }
        let take = pending_out.len().min(frame_samples);
        let samples: Vec<f32> = pending_out.drain(..take).collect();
        let offset_secs = next_offset as f64 / f64::from(target_rate);
        let duration_secs = samples.len() as f64 / f64::from(target_rate);
        next_offset = next_offset.saturating_add(samples.len() as u64);

        if send_frame_or_overflow(
            &frame_tx,
            MicFrame {
                samples,
                offset_secs,
                duration_secs,
            },
            &overflow_flag,
        ) {
            return;
        }
    }
}

/// Sends a frame over the bounded output channel; returns `true` if the worker should stop.
fn send_frame_or_overflow(
    frame_tx: &SyncSender<Result<MicFrame, AudioError>>,
    frame: MicFrame,
    overflow_flag: &AtomicBool,
) -> bool {
    match frame_tx.try_send(Ok(frame)) {
        Ok(()) => false,
        Err(TrySendError::Full(_)) => {
            overflow_flag.store(true, Ordering::Release);
            true
        }
        Err(TrySendError::Disconnected(_)) => true,
    }
}

/// Active native microphone capture session backed by `cpal` and [`CapturePipeline`].
pub struct MicrophoneCapture {
    stream: Option<Stream>,
    pipeline: Option<CapturePipeline>,
}

impl MicrophoneCapture {
    /// Starts live microphone capture and returns the handle alongside a bounded frame receiver.
    pub fn start(config: MicCaptureConfig) -> Result<(Self, FrameReceiver), AudioError> {
        let _ = config.validate()?;
        let host = cpal::default_host();

        let device = match config.device_id.as_deref() {
            Some(target_id) => host
                .input_devices()
                .map_err(|e| AudioError::Capture(e.to_string()))?
                .find(|dev| {
                    dev.id().ok().map(|id| id.to_string()).as_deref() == Some(target_id)
                        || dev.to_string() == target_id
                })
                .ok_or_else(|| AudioError::DeviceNotFound(target_id.to_string()))?,
            None => host
                .default_input_device()
                .ok_or(AudioError::NoInputDevice)?,
        };

        let supported = device
            .default_input_config()
            .map_err(|e| AudioError::Capture(e.to_string()))?;
        let sample_format = supported.sample_format();
        let stream_config: StreamConfig = supported.into();

        let (pipeline, sender, rx) =
            CapturePipeline::start(stream_config.sample_rate, stream_config.channels, &config)?;

        let err_sender = sender.clone();
        let err_cb = move |err: cpal::Error| {
            err_sender.try_push_error(AudioError::Capture(err.to_string()));
        };

        let stream = match sample_format {
            SampleFormat::F32 => {
                let tx = sender.clone();
                device.build_input_stream(
                    stream_config,
                    move |data: &[f32], _| {
                        tx.try_push_interleaved(data.to_vec());
                    },
                    err_cb,
                    None,
                )
            }
            SampleFormat::I16 => {
                let tx = sender.clone();
                device.build_input_stream(
                    stream_config,
                    move |data: &[i16], _| {
                        let converted: Vec<f32> = data
                            .iter()
                            .map(|&s| (f32::from(s) / 32768.0).clamp(-1.0, 1.0))
                            .collect();
                        tx.try_push_interleaved(converted);
                    },
                    err_cb,
                    None,
                )
            }
            SampleFormat::U16 => {
                let tx = sender.clone();
                device.build_input_stream(
                    stream_config,
                    move |data: &[u16], _| {
                        let converted: Vec<f32> = data
                            .iter()
                            .map(|&s| ((f32::from(s) - 32768.0) / 32768.0).clamp(-1.0, 1.0))
                            .collect();
                        tx.try_push_interleaved(converted);
                    },
                    err_cb,
                    None,
                )
            }
            SampleFormat::I32 => {
                let tx = sender.clone();
                device.build_input_stream(
                    stream_config,
                    move |data: &[i32], _| {
                        let converted: Vec<f32> = data
                            .iter()
                            .map(|&s| (s as f64 / 2_147_483_648.0).clamp(-1.0, 1.0) as f32)
                            .collect();
                        tx.try_push_interleaved(converted);
                    },
                    err_cb,
                    None,
                )
            }
            other => {
                pipeline.cancel();
                return Err(AudioError::Capture(format!(
                    "unsupported microphone sample format: {other:?}"
                )));
            }
        }
        .map_err(|e| AudioError::Capture(e.to_string()))?;

        stream
            .play()
            .map_err(|e| AudioError::Capture(e.to_string()))?;

        Ok((
            Self {
                stream: Some(stream),
                pipeline: Some(pipeline),
            },
            rx,
        ))
    }

    /// Gracefully stops the microphone stream and flushes remaining buffered audio before closing.
    pub fn finish(mut self) -> Result<(), AudioError> {
        drop(self.stream.take());
        match self.pipeline.take() {
            Some(pipeline) => pipeline.finish(),
            None => Ok(()),
        }
    }

    /// Immediately stops capture without flushing remaining buffered audio.
    pub fn cancel(mut self) {
        drop(self.stream.take());
        if let Some(pipeline) = self.pipeline.take() {
            pipeline.cancel();
        }
    }
}

impl Drop for MicrophoneCapture {
    fn drop(&mut self) {
        drop(self.stream.take());
        if let Some(pipeline) = self.pipeline.take() {
            pipeline.cancel();
        }
    }
}
