//! Incremental audio and video audio-track decoding to 16 kHz mono `f32` (`[-1.0, 1.0]`) blocks.
//!
//! Supported natively via pure-Rust `symphonia`:
//! - Containers: WAV, AIFF, CAF, OGG, MP4/M4A/M4V/MOV (`isomp4`), MKV/WebM (`mkv`).
//! - Codecs: PCM, ADPCM, FLAC, MP1/MP2/MP3, AAC-LC, ALAC, Vorbis.
//!
//! When opening a filesystem path whose audio codec is recognized but unsupported by `symphonia`
//! (such as Opus in WebM/MKV/MP4, AC-3, E-AC-3, DTS, or TrueHD), or a container `symphonia` cannot
//! demux (such as AVI or WMA), [`AudioBlockIterator::open_with_config`] transparently falls back
//! to a streaming `ffmpeg` subprocess if `ffmpeg` is available on `PATH`.

use std::fs::File;
use std::path::Path;

use symphonia::core::codecs::CodecParameters;
use symphonia::core::codecs::audio::well_known::{
    CODEC_ID_AC3, CODEC_ID_AC4, CODEC_ID_DCA, CODEC_ID_EAC3, CODEC_ID_MONKEYS_AUDIO,
    CODEC_ID_MUSEPACK, CODEC_ID_OPUS, CODEC_ID_SPEEX, CODEC_ID_TRUEHD, CODEC_ID_TTA,
    CODEC_ID_WAVPACK, CODEC_ID_WMA,
};
use symphonia::core::codecs::audio::{
    AudioCodecId, AudioDecoder, AudioDecoderOptions, CODEC_ID_NULL_AUDIO,
};
use symphonia::core::errors::Error as SymphoniaError;
use symphonia::core::formats::probe::Hint;
use symphonia::core::formats::{FormatOptions, FormatReader, Track, TrackFlags};
use symphonia::core::io::{MediaSource, MediaSourceStream};
use symphonia::core::meta::MetadataOptions;
use symphonia::core::units::{Duration, TimeBase};
use symphonia::default::{get_codecs, get_probe};

use crate::ffmpeg::{FfmpegDecoder, FfmpegSpawnError, is_ffmpeg_probe_fallback_extension};
use crate::resample::{MonoResampler, downmix_planar_to_mono};
use crate::{AudioError, DEFAULT_BLOCK_SECONDS, DEFAULT_LIVE_BLOCK_SECONDS, TARGET_SAMPLE_RATE};

/// A decoded chunk of normalized mono `f32` audio samples (`[-1.0, 1.0]`).
#[derive(Debug, Clone, PartialEq)]
pub struct AudioBlock {
    /// Decoded mono samples at the configured target sample rate (default 16 kHz).
    pub samples: Vec<f32>,
    /// Start offset of this block in seconds relative to the beginning of the stream.
    pub offset_secs: f64,
    /// Duration of this block in seconds (`samples.len() / target_sample_rate`).
    pub duration_secs: f64,
    /// Estimated total duration of the audio track in seconds, if known from the container.
    pub total_duration_secs: Option<f64>,
}

/// Configuration for [`AudioBlockIterator`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct DecodeConfig {
    /// Duration of each emitted block in seconds (default `30.0`).
    pub block_seconds: f64,
    /// Overlap duration retained between consecutive blocks in seconds (default `0.0`).
    pub overlap_secs: f64,
    /// Target output sample rate in Hz (default `16_000`).
    pub target_sample_rate: u32,
}

impl Default for DecodeConfig {
    fn default() -> Self {
        Self {
            block_seconds: DEFAULT_BLOCK_SECONDS,
            overlap_secs: 0.0,
            target_sample_rate: TARGET_SAMPLE_RATE,
        }
    }
}

impl DecodeConfig {
    /// Preset for low-latency live streaming (1 second blocks, no overlap, 16 kHz mono).
    pub fn for_live() -> Self {
        Self {
            block_seconds: DEFAULT_LIVE_BLOCK_SECONDS,
            overlap_secs: 0.0,
            target_sample_rate: TARGET_SAMPLE_RATE,
        }
    }

    /// Validates configuration invariants and returns `(block_samples, overlap_samples)`.
    pub fn validate(&self) -> Result<(usize, usize), AudioError> {
        if self.target_sample_rate == 0 {
            return Err(AudioError::InvalidConfig(
                "target_sample_rate must be greater than zero".to_string(),
            ));
        }
        if !self.block_seconds.is_finite() || self.block_seconds <= 0.0 {
            return Err(AudioError::InvalidConfig(format!(
                "block_seconds must be finite and positive (got {})",
                self.block_seconds
            )));
        }
        if !self.overlap_secs.is_finite() || self.overlap_secs < 0.0 {
            return Err(AudioError::InvalidConfig(format!(
                "overlap_secs must be finite and non-negative (got {})",
                self.overlap_secs
            )));
        }
        if self.overlap_secs >= self.block_seconds {
            return Err(AudioError::InvalidConfig(format!(
                "overlap_secs ({}) must be strictly less than block_seconds ({})",
                self.overlap_secs, self.block_seconds
            )));
        }

        let rate = self.target_sample_rate as f64;
        let block_samples = (self.block_seconds * rate).round().max(1.0) as usize;
        let overlap_samples = (self.overlap_secs * rate).round() as usize;
        if overlap_samples >= block_samples {
            return Err(AudioError::InvalidConfig(
                "overlap_samples must be strictly less than block_samples".to_string(),
            ));
        }
        Ok((block_samples, overlap_samples))
    }
}

struct SymphoniaBackend {
    format: Box<dyn FormatReader>,
    decoder: Box<dyn AudioDecoder>,
    track_id: u32,
    resampler: Option<MonoResampler>,
    planar_scratch: Vec<Vec<f32>>,
    mono_scratch: Vec<f32>,
}

impl SymphoniaBackend {
    fn push_next_packet(
        &mut self,
        target_sample_rate: u32,
        pending_out: &mut Vec<f32>,
    ) -> Result<bool, AudioError> {
        let packet = match self.format.next_packet() {
            Ok(Some(packet)) => packet,
            Ok(None) => return Ok(false),
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                return Ok(false);
            }
            Err(SymphoniaError::ResetRequired) => {
                self.decoder.reset();
                return Ok(true);
            }
            Err(err) => return Err(AudioError::Decode(err.to_string())),
        };

        // Ignore video, subtitle, and secondary audio tracks inside multimedia containers.
        if packet.track_id != self.track_id {
            return Ok(true);
        }

        let decoded = match self.decoder.decode(&packet) {
            Ok(buf) => buf,
            Err(SymphoniaError::DecodeError(_)) => {
                // Skip isolated corrupt packets (matching common streaming decoders).
                // If no valid audio is ever produced, EOF emits `EmptyAudio`.
                return Ok(true);
            }
            Err(SymphoniaError::IoError(err))
                if err.kind() == std::io::ErrorKind::UnexpectedEof =>
            {
                return Ok(false);
            }
            Err(err) => return Err(AudioError::Decode(err.to_string())),
        };

        let frames = decoded.frames();
        if frames == 0 {
            return Ok(true);
        }

        let input_rate = decoded.spec().rate();
        if input_rate == 0 {
            return Err(AudioError::Decode(
                "decoded audio has 0 Hz sample rate".to_string(),
            ));
        }

        // Handle late-discovered or mid-stream sample-rate changes gracefully.
        let needs_new_resampler = match self.resampler.as_ref() {
            Some(r) => r.input_rate() != input_rate,
            None => true,
        };
        if needs_new_resampler {
            if let Some(mut old) = self.resampler.take() {
                old.flush(pending_out)?;
            }
            self.resampler = Some(MonoResampler::new(input_rate, target_sample_rate)?);
        }

        self.planar_scratch.clear();
        decoded.copy_to_vecs_planar::<f32>(&mut self.planar_scratch);

        self.mono_scratch.clear();
        downmix_planar_to_mono(&self.planar_scratch, frames, &mut self.mono_scratch);

        if let Some(resampler) = self.resampler.as_mut() {
            resampler.push_mono(&self.mono_scratch, pending_out)?;
        }

        Ok(true)
    }

    fn flush(&mut self, pending_out: &mut Vec<f32>) -> Result<(), AudioError> {
        if let Some(mut resampler) = self.resampler.take() {
            resampler.flush(pending_out)?;
        }
        Ok(())
    }
}

enum DecoderBackend {
    Symphonia(Box<SymphoniaBackend>),
    Ffmpeg(FfmpegDecoder),
}

enum OpenOutcome {
    Ready {
        backend: Box<SymphoniaBackend>,
        total_duration_secs: Option<f64>,
    },
    UnsupportedCodec {
        codec_id: AudioCodecId,
        total_duration_secs: Option<f64>,
        detail: String,
    },
    NoAudioStream {
        has_unrecognized_track: bool,
    },
}

/// Streaming decoder that demuxes audio and video containers, selects the primary audio track,
/// decodes, downmixes to mono, resamples to 16 kHz, and yields bounded [`AudioBlock`] chunks
/// without loading the entire file into RAM.
pub struct AudioBlockIterator {
    backend: DecoderBackend,
    total_duration_secs: Option<f64>,
    target_sample_rate: u32,
    block_samples: usize,
    overlap_samples: usize,
    pending_out: Vec<f32>,
    next_sample_offset: u64,
    emitted_any: bool,
    eof_reached: bool,
    finished: bool,
}

impl AudioBlockIterator {
    /// Opens an audio or video file using default settings (30s blocks, 0s overlap, 16 kHz mono).
    ///
    /// Stream validity is determined by probing the container contents, never by file extension.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, AudioError> {
        Self::open_with_config(path, DecodeConfig::default())
    }

    /// Opens an audio or video file with the provided [`DecodeConfig`].
    ///
    /// Stream validity is determined by probing the container contents, never by file extension.
    /// If pure-Rust `symphonia` cannot decode the detected audio codec (e.g., Opus in WebM/MKV/MP4)
    /// or cannot probe a known container format (e.g., AVI or WMA), falls back to streaming via
    /// `ffmpeg` when available on `PATH`.
    pub fn open_with_config(
        path: impl AsRef<Path>,
        config: DecodeConfig,
    ) -> Result<Self, AudioError> {
        let (block_samples, overlap_samples) = config.validate()?;
        let path_ref = path.as_ref();
        let file = File::open(path_ref).map_err(|source| AudioError::Io {
            path: Some(path_ref.to_path_buf()),
            source,
        })?;
        let hint_ext = path_ref.extension().and_then(|ext| ext.to_str());

        let format = match probe_media_source(Box::new(file), hint_ext) {
            Ok(fmt) => fmt,
            Err(probe_err) => {
                if is_ffmpeg_probe_fallback_extension(hint_ext) {
                    return match FfmpegDecoder::spawn(path_ref, config.target_sample_rate) {
                        Ok(ffmpeg) => Ok(Self::new(
                            DecoderBackend::Ffmpeg(ffmpeg),
                            None,
                            config.target_sample_rate,
                            block_samples,
                            overlap_samples,
                        )),
                        Err(FfmpegSpawnError::NotFound) => {
                            let ext_label = hint_ext.unwrap_or("media");
                            Err(AudioError::Probe(format!(
                                "{probe_err} (install FFmpeg and add it to PATH to decode .{ext_label} files)"
                            )))
                        }
                        Err(FfmpegSpawnError::Io(io_err)) => Err(AudioError::Probe(format!(
                            "{probe_err} (failed to launch FFmpeg fallback: {io_err})"
                        ))),
                    };
                }
                return Err(AudioError::Probe(probe_err));
            }
        };

        match open_symphonia_audio_track(format, config.target_sample_rate)? {
            OpenOutcome::Ready {
                backend,
                total_duration_secs,
            } => Ok(Self::new(
                DecoderBackend::Symphonia(backend),
                total_duration_secs,
                config.target_sample_rate,
                block_samples,
                overlap_samples,
            )),
            OpenOutcome::UnsupportedCodec {
                codec_id,
                total_duration_secs,
                detail,
            } => match FfmpegDecoder::spawn(path_ref, config.target_sample_rate) {
                Ok(ffmpeg) => Ok(Self::new(
                    DecoderBackend::Ffmpeg(ffmpeg),
                    total_duration_secs,
                    config.target_sample_rate,
                    block_samples,
                    overlap_samples,
                )),
                Err(FfmpegSpawnError::NotFound) => Err(unsupported_codec_error(codec_id, &detail)),
                Err(FfmpegSpawnError::Io(io_err)) => Err(AudioError::UnsupportedCodec(format!(
                    "{} (failed to launch FFmpeg fallback: {io_err}): {detail}",
                    codec_display_name(codec_id)
                ))),
            },
            OpenOutcome::NoAudioStream {
                has_unrecognized_track,
            } => {
                if has_unrecognized_track
                    && let Ok(ffmpeg) = FfmpegDecoder::spawn(path_ref, config.target_sample_rate)
                {
                    return Ok(Self::new(
                        DecoderBackend::Ffmpeg(ffmpeg),
                        None,
                        config.target_sample_rate,
                        block_samples,
                        overlap_samples,
                    ));
                }
                Err(AudioError::NoAudioStream)
            }
        }
    }

    /// Opens an audio or video stream from an arbitrary [`MediaSource`] with an optional format
    /// hint using pure-Rust `symphonia` decoding only.
    ///
    /// The extension hint is non-authoritative: container contents are always probed.
    pub fn from_media_source(
        source: Box<dyn MediaSource>,
        hint_extension: Option<&str>,
        config: DecodeConfig,
    ) -> Result<Self, AudioError> {
        let (block_samples, overlap_samples) = config.validate()?;
        let format = probe_media_source(source, hint_extension).map_err(AudioError::Probe)?;

        match open_symphonia_audio_track(format, config.target_sample_rate)? {
            OpenOutcome::Ready {
                backend,
                total_duration_secs,
            } => Ok(Self::new(
                DecoderBackend::Symphonia(backend),
                total_duration_secs,
                config.target_sample_rate,
                block_samples,
                overlap_samples,
            )),
            OpenOutcome::UnsupportedCodec {
                codec_id, detail, ..
            } => Err(unsupported_codec_error(codec_id, &detail)),
            OpenOutcome::NoAudioStream { .. } => Err(AudioError::NoAudioStream),
        }
    }

    fn new(
        backend: DecoderBackend,
        total_duration_secs: Option<f64>,
        target_sample_rate: u32,
        block_samples: usize,
        overlap_samples: usize,
    ) -> Self {
        Self {
            backend,
            total_duration_secs,
            target_sample_rate,
            block_samples,
            overlap_samples,
            pending_out: Vec::new(),
            next_sample_offset: 0,
            emitted_any: false,
            eof_reached: false,
            finished: false,
        }
    }

    /// Returns the estimated total duration of the audio track in seconds, if known.
    pub fn total_duration_secs(&self) -> Option<f64> {
        self.total_duration_secs
    }

    /// Returns the target sample rate in Hz.
    pub fn target_sample_rate(&self) -> u32 {
        self.target_sample_rate
    }

    fn emit_full_block(&mut self) -> AudioBlock {
        let step_samples = self.block_samples - self.overlap_samples;
        let samples = self.pending_out[..self.block_samples].to_vec();
        let offset_secs = self.next_sample_offset as f64 / f64::from(self.target_sample_rate);
        let duration_secs = samples.len() as f64 / f64::from(self.target_sample_rate);
        self.pending_out.drain(..step_samples);
        self.next_sample_offset = self.next_sample_offset.saturating_add(step_samples as u64);
        self.emitted_any = true;
        AudioBlock {
            samples,
            offset_secs,
            duration_secs,
            total_duration_secs: self.total_duration_secs,
        }
    }

    fn emit_final_block(&mut self) -> Option<AudioBlock> {
        if self.pending_out.is_empty() {
            return None;
        }
        // Avoid emitting a redundant tail block composed solely of overlap samples
        // that were already returned in the preceding block.
        if self.emitted_any && self.pending_out.len() <= self.overlap_samples {
            self.pending_out.clear();
            return None;
        }
        let samples = std::mem::take(&mut self.pending_out);
        let offset_secs = self.next_sample_offset as f64 / f64::from(self.target_sample_rate);
        let duration_secs = samples.len() as f64 / f64::from(self.target_sample_rate);
        self.next_sample_offset = self.next_sample_offset.saturating_add(samples.len() as u64);
        self.emitted_any = true;
        Some(AudioBlock {
            samples,
            offset_secs,
            duration_secs,
            total_duration_secs: self.total_duration_secs,
        })
    }

    fn push_next(&mut self) -> Result<bool, AudioError> {
        match &mut self.backend {
            DecoderBackend::Symphonia(inner) => {
                inner.push_next_packet(self.target_sample_rate, &mut self.pending_out)
            }
            DecoderBackend::Ffmpeg(ffmpeg) => ffmpeg.read_samples(&mut self.pending_out),
        }
    }

    fn flush_backend(&mut self) -> Result<(), AudioError> {
        match &mut self.backend {
            DecoderBackend::Symphonia(inner) => inner.flush(&mut self.pending_out),
            DecoderBackend::Ffmpeg(_) => Ok(()),
        }
    }
}

impl Iterator for AudioBlockIterator {
    type Item = Result<AudioBlock, AudioError>;

    fn next(&mut self) -> Option<Self::Item> {
        if self.finished {
            return None;
        }

        loop {
            if self.pending_out.len() >= self.block_samples {
                return Some(Ok(self.emit_full_block()));
            }

            if self.eof_reached {
                self.finished = true;
                if let Some(block) = self.emit_final_block() {
                    return Some(Ok(block));
                }
                if !self.emitted_any {
                    return Some(Err(AudioError::EmptyAudio));
                }
                return None;
            }

            match self.push_next() {
                Ok(true) => continue,
                Ok(false) => {
                    self.eof_reached = true;
                    if let Err(err) = self.flush_backend() {
                        self.finished = true;
                        return Some(Err(err));
                    }
                }
                Err(err) => {
                    self.finished = true;
                    return Some(Err(err));
                }
            }
        }
    }
}

/// Decodes an entire audio or video file's audio track into 16 kHz mono `f32` samples
/// and returns its duration if known.
pub fn decode_to_16khz_mono(path: impl AsRef<Path>) -> Result<(Vec<f32>, Option<f64>), AudioError> {
    let iter = AudioBlockIterator::open(path)?;
    let total_duration = iter.total_duration_secs();
    let mut all_samples = Vec::new();
    for block in iter {
        let block = block?;
        all_samples.extend_from_slice(&block.samples);
    }
    if all_samples.is_empty() {
        return Err(AudioError::EmptyAudio);
    }
    Ok((all_samples, total_duration))
}

/// Decodes an audio or video file into a `Vec<AudioBlock>` using the provided configuration.
pub fn decode_blocks(
    path: impl AsRef<Path>,
    config: DecodeConfig,
) -> Result<Vec<AudioBlock>, AudioError> {
    AudioBlockIterator::open_with_config(path, config)?.collect()
}

fn probe_media_source(
    source: Box<dyn MediaSource>,
    hint_extension: Option<&str>,
) -> Result<Box<dyn FormatReader>, String> {
    let mss = MediaSourceStream::new(source, Default::default());
    let mut hint = Hint::new();
    if let Some(ext) = hint_extension {
        hint.with_extension(ext);
    }
    get_probe()
        .probe(
            &hint,
            mss,
            FormatOptions::default(),
            MetadataOptions::default(),
        )
        .map_err(|e| e.to_string())
}

fn calc_duration_secs(time_base: Option<TimeBase>, duration: Option<Duration>) -> Option<f64> {
    let tb = time_base?;
    let dur = duration?;
    let secs = tb.calc_duration(dur)?.as_secs_f64();
    (secs.is_finite() && secs >= 0.0).then_some(secs)
}

fn track_duration_secs(format: &dyn FormatReader, track: &Track) -> Option<f64> {
    // MKV/WebM populate duration on `media_info` rather than per-track metadata.
    calc_duration_secs(track.time_base, track.duration).or_else(|| {
        let info = format.media_info();
        calc_duration_secs(info.time_base, info.duration)
    })
}

fn open_symphonia_audio_track(
    format: Box<dyn FormatReader>,
    target_sample_rate: u32,
) -> Result<OpenOutcome, AudioError> {
    let codecs = get_codecs();
    let decoder_opts = AudioDecoderOptions::default();

    let mut has_unrecognized_track = false;
    let mut audio_tracks = Vec::new();
    for track in format.tracks() {
        match track.codec_params.as_ref() {
            Some(CodecParameters::Audio(params)) if params.codec != CODEC_ID_NULL_AUDIO => {
                audio_tracks.push((
                    track.id,
                    track.flags.contains(TrackFlags::DEFAULT),
                    track_duration_secs(format.as_ref(), track),
                    params.clone(),
                ));
            }
            None => has_unrecognized_track = true,
            _ => {}
        }
    }

    if audio_tracks.is_empty() {
        return Ok(OpenOutcome::NoAudioStream {
            has_unrecognized_track,
        });
    }

    // Prefer the default audio track if Symphonia can decode it; otherwise pick the first
    // natively decodable audio track (e.g., skipping an unsupported secondary/default codec).
    let mut selected = None;
    let mut first_unsupported: Option<(AudioCodecId, Option<f64>, String)> = None;

    for pass_default in [true, false] {
        for (track_id, is_default, duration_secs, params) in &audio_tracks {
            if *is_default != pass_default {
                continue;
            }
            match codecs.make_audio_decoder(params, &decoder_opts) {
                Ok(decoder) => {
                    let resampler = match params.sample_rate {
                        Some(rate) if rate > 0 => {
                            Some(MonoResampler::new(rate, target_sample_rate)?)
                        }
                        _ => None,
                    };
                    selected = Some((*track_id, decoder, resampler, *duration_secs));
                    break;
                }
                Err(err) => {
                    if first_unsupported.is_none() {
                        first_unsupported = Some((params.codec, *duration_secs, err.to_string()));
                    }
                }
            }
        }
        if selected.is_some() {
            break;
        }
    }

    if let Some((track_id, decoder, resampler, total_duration_secs)) = selected {
        return Ok(OpenOutcome::Ready {
            backend: Box::new(SymphoniaBackend {
                format,
                decoder,
                track_id,
                resampler,
                planar_scratch: Vec::new(),
                mono_scratch: Vec::new(),
            }),
            total_duration_secs,
        });
    }

    let (codec_id, total_duration_secs, detail) =
        first_unsupported.expect("audio_tracks is non-empty");
    Ok(OpenOutcome::UnsupportedCodec {
        codec_id,
        total_duration_secs,
        detail,
    })
}

fn codec_display_name(codec_id: AudioCodecId) -> &'static str {
    match codec_id {
        CODEC_ID_OPUS => "Opus",
        CODEC_ID_AC3 => "AC-3",
        CODEC_ID_EAC3 => "E-AC-3",
        CODEC_ID_AC4 => "AC-4",
        CODEC_ID_DCA => "DTS",
        CODEC_ID_TRUEHD => "TrueHD",
        CODEC_ID_WMA => "WMA",
        CODEC_ID_SPEEX => "Speex",
        CODEC_ID_MUSEPACK => "Musepack",
        CODEC_ID_WAVPACK => "WavPack",
        CODEC_ID_MONKEYS_AUDIO => "APE",
        CODEC_ID_TTA => "TTA",
        _ => "unsupported codec",
    }
}

fn unsupported_codec_error(codec_id: AudioCodecId, detail: &str) -> AudioError {
    AudioError::UnsupportedCodec(format!(
        "{} (install FFmpeg and add it to PATH to decode this codec): {detail}",
        codec_display_name(codec_id)
    ))
}
