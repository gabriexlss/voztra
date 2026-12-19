//! Manual-lifecycle Whisper inference engine backed by `whisper-rs`.

use std::ffi::c_void;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use voztra_protocol::{ModelQuantization, Options, Segment, SegmentTiming, WordTimestamp};
use whisper_rs::{
    FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters, WhisperSegment,
};

use crate::catalog::{default_quantization, local_model_path, resolve_artifact};
use crate::devices::{DeviceTarget, logical_cpu_count};
use crate::error::{Result, WhisperEngineError};
use crate::progress::{ProgressTracker, ProgressUpdate};
use crate::vad::{SAMPLE_RATE, VadConfig, detect_speech_spans, restore_timestamp};

/// Maximum trailing character count carried as decoder context prompt across blocks.
pub const MAX_CONTEXT_PROMPT_CHARS: usize = 400;

/// Beam width matching the v1.5 baseline.
pub const DEFAULT_BEAM_SIZE: i32 = 5;

/// A decoded 16 kHz mono f32 audio block emitted by the audio decoder.
#[derive(Debug, Clone)]
pub struct AudioBlock {
    /// Start offset of this block in the original audio, in seconds.
    pub offset: f64,
    /// Mono 16 kHz PCM samples normalized to `[-1.0, 1.0]`.
    pub samples: Vec<f32>,
    /// Total duration of the full audio stream in seconds (0.0 if unknown).
    pub total_duration: f64,
}

impl AudioBlock {
    pub fn duration_secs(&self) -> f64 {
        self.samples.len() as f64 / SAMPLE_RATE as f64
    }
}

/// Optional per-run inference settings beyond [`Options`].
#[derive(Debug, Clone)]
pub struct TranscribeConfig {
    /// Beam search width (defaults to `5`).
    pub beam_size: i32,
    /// Extract word-level timestamps (`token_timestamps`) when supported.
    pub token_timestamps: bool,
    /// VAD segmentation tuning parameters.
    pub vad_config: VadConfig,
    /// Maximum trailing context prompt characters carried across blocks.
    pub max_context_chars: usize,
}

impl Default for TranscribeConfig {
    fn default() -> Self {
        Self {
            beam_size: DEFAULT_BEAM_SIZE,
            token_timestamps: false,
            vad_config: VadConfig::default(),
            max_context_chars: MAX_CONTEXT_PROMPT_CHARS,
        }
    }
}

/// Events emitted synchronously during [`WhisperEngine::transcribe_blocks`].
#[derive(Debug, Clone)]
pub enum InferenceEvent {
    Stage(String),
    Progress(ProgressUpdate),
    Segment(Segment),
}

/// Summary returned after [`WhisperEngine::transcribe_blocks`] completes successfully.
#[derive(Debug, Clone)]
pub struct TranscriptionSummary {
    pub segments: Vec<Segment>,
    pub processed: f64,
    pub duration: f64,
    pub elapsed: f64,
}

/// Holds a single loaded GGML model in memory and enforces manual load/unload lifecycle.
pub struct WhisperEngine {
    context: Option<WhisperContext>,
    loaded_options: Option<Options>,
    loaded_path: Option<PathBuf>,
}

impl WhisperEngine {
    pub fn new() -> Self {
        Self {
            context: None,
            loaded_options: None,
            loaded_path: None,
        }
    }

    pub fn is_loaded(&self) -> bool {
        self.context.is_some()
    }

    pub fn loaded_options(&self) -> Option<&Options> {
        self.loaded_options.as_ref()
    }

    pub fn loaded_path(&self) -> Option<&Path> {
        self.loaded_path.as_deref()
    }

    /// Loads a verified local GGML model file. Never downloads from the network.
    ///
    /// Rejects loading if another model is already resident, if `device` or `threads`
    /// are invalid, or if the model file is missing locally.
    pub fn load(&mut self, options: &Options, cache_dir: &Path) -> Result<Options> {
        if self.context.is_some() {
            return Err(WhisperEngineError::ModelAlreadyLoaded);
        }

        let target = DeviceTarget::parse(&options.device)?;
        #[cfg(not(feature = "vulkan"))]
        if target.use_gpu() {
            return Err(WhisperEngineError::InvalidDevice(
                "this build does not include Vulkan GPU support".to_string(),
            ));
        }

        let max_threads = logical_cpu_count();
        if options.threads < 1 || options.threads > max_threads {
            return Err(WhisperEngineError::InvalidThreads {
                threads: options.threads,
                max: max_threads,
            });
        }

        let requested_quant = resolve_requested_quantization(options)?;
        let artifact = resolve_artifact(&options.model, requested_quant)?;
        let model_path = local_model_path(&options.model, Some(artifact.quantization), cache_dir)?
            .ok_or_else(|| WhisperEngineError::ModelNotInstalled {
                model: options.model.clone(),
                quantization: artifact.quantization,
            })?;

        let mut ctx_params = WhisperContextParameters::default();
        ctx_params.use_gpu(target.use_gpu());
        ctx_params.gpu_device(target.gpu_index());

        let context = WhisperContext::new_with_params(&model_path, ctx_params)
            .map_err(|err| WhisperEngineError::Inference(err.to_string()))?;

        let normalized = Options {
            model: options.model.clone(),
            device: options.device.clone(),
            compute_type: artifact.quantization.as_str().to_string(),
            quantization: Some(artifact.quantization),
            language: options.language.clone(),
            threads: options.threads,
            vad: options.vad,
        };

        self.context = Some(context);
        self.loaded_options = Some(normalized.clone());
        self.loaded_path = Some(model_path);

        Ok(normalized)
    }

    /// Releases the loaded model from memory.
    pub fn unload(&mut self) {
        self.context = None;
        self.loaded_options = None;
        self.loaded_path = None;
    }

    /// Validates that requested runtime options match the currently loaded model.
    pub fn verify_options(&self, options: &Options) -> Result<()> {
        let loaded = self
            .loaded_options
            .as_ref()
            .ok_or(WhisperEngineError::ModelNotLoaded)?;

        if options.model != loaded.model {
            return Err(WhisperEngineError::OptionsMismatch(format!(
                "model '{}' != loaded '{}'",
                options.model, loaded.model
            )));
        }
        if options.device != loaded.device {
            return Err(WhisperEngineError::OptionsMismatch(format!(
                "device '{}' != loaded '{}'",
                options.device, loaded.device
            )));
        }
        if options.threads != loaded.threads {
            return Err(WhisperEngineError::OptionsMismatch(format!(
                "threads {} != loaded {}",
                options.threads, loaded.threads
            )));
        }
        let ct = options.compute_type.trim();
        if !ct.is_empty() && !ct.eq_ignore_ascii_case("auto") && ct != loaded.compute_type {
            return Err(WhisperEngineError::OptionsMismatch(format!(
                "computeType '{ct}' != loaded '{}'",
                loaded.compute_type
            )));
        }
        Ok(())
    }

    /// Runs streaming transcription across `blocks` with monotonic progress,
    /// trailing context carry-over, optional VAD segmentation, and cooperative cancellation.
    pub fn transcribe_blocks<I, F>(
        &self,
        blocks: I,
        options: &Options,
        config: &TranscribeConfig,
        cancel: Arc<AtomicBool>,
        mut on_event: F,
    ) -> Result<TranscriptionSummary>
    where
        I: IntoIterator<Item = AudioBlock>,
        F: FnMut(InferenceEvent),
    {
        self.verify_options(options)?;
        let context = self
            .context
            .as_ref()
            .ok_or(WhisperEngineError::ModelNotLoaded)?;
        let mut state = context
            .create_state()
            .map_err(|err| WhisperEngineError::Inference(err.to_string()))?;

        if cancel.load(Ordering::Relaxed) {
            return Err(WhisperEngineError::Cancelled);
        }

        let mut tracker = ProgressTracker::new();
        let mut prompt = String::new();
        let mut all_segments = Vec::new();
        let mut known_duration = 0.0f64;
        let mut saw_samples = false;

        let language = normalize_language(&options.language);

        on_event(InferenceEvent::Stage("Preparing audio".to_string()));

        for block in blocks {
            if cancel.load(Ordering::Relaxed) {
                return Err(WhisperEngineError::Cancelled);
            }
            if block.samples.is_empty() {
                continue;
            }
            saw_samples = true;

            let block_duration = block.duration_secs();
            known_duration = known_duration
                .max(block.total_duration)
                .max(block.offset + block_duration);

            on_event(InferenceEvent::Progress(
                tracker.update(block.offset, known_duration),
            ));
            on_event(InferenceEvent::Stage("Transcribing".to_string()));

            let spans = if options.vad {
                detect_speech_spans(&block.samples, &config.vad_config)
            } else {
                vec![crate::vad::SpeechSpan {
                    start_sample: 0,
                    end_sample: block.samples.len(),
                }]
            };

            let mut block_texts = Vec::new();

            for span in spans {
                if cancel.load(Ordering::Relaxed) {
                    return Err(WhisperEngineError::Cancelled);
                }

                let slice = &block.samples[span.start_sample..span.end_sample];
                if slice.is_empty() {
                    continue;
                }

                let mut params = FullParams::new(SamplingStrategy::BeamSearch {
                    beam_size: config.beam_size.max(1),
                    patience: -1.0,
                });
                params.set_n_threads(options.threads as i32);
                params.set_language(language);
                params.set_detect_language(language.is_none());
                params.set_print_special(false);
                params.set_print_progress(false);
                params.set_print_realtime(false);
                params.set_print_timestamps(false);
                params.set_suppress_blank(true);
                params.set_token_timestamps(config.token_timestamps);
                if !prompt.is_empty() {
                    params.set_initial_prompt(&prompt);
                }

                // Install a direct, leak-free abort trampoline backed by `cancel`.
                // This avoids the type-mismatch UB in `whisper-rs` 0.16's `set_abort_callback_safe`.
                unsafe {
                    params.set_abort_callback(Some(abort_trampoline));
                    params.set_abort_callback_user_data(
                        Arc::as_ptr(&cancel) as *const AtomicBool as *mut c_void
                    );
                }

                let run_result = state.full(params, slice);
                if cancel.load(Ordering::Relaxed) {
                    return Err(WhisperEngineError::Cancelled);
                }
                if let Err(err) = run_result {
                    return Err(WhisperEngineError::Inference(err.to_string()));
                }

                let span_start_secs = span.start_secs();
                for seg in state.as_iter() {
                    if cancel.load(Ordering::Relaxed) {
                        return Err(WhisperEngineError::Cancelled);
                    }

                    let raw_text = seg
                        .to_str_lossy()
                        .map_err(|err| WhisperEngineError::Inference(err.to_string()))?;
                    let text = raw_text.trim().to_string();
                    let raw_start = seg.start_timestamp() as f64 / 100.0;
                    let raw_end = seg.end_timestamp() as f64 / 100.0;

                    let start =
                        restore_timestamp(raw_start, span_start_secs, block_duration, block.offset);
                    let end =
                        restore_timestamp(raw_end, span_start_secs, block_duration, block.offset)
                            .max(start);

                    if !text.is_empty() {
                        let words = if config.token_timestamps {
                            extract_words(&seg, span_start_secs, block_duration, block.offset)
                        } else {
                            Vec::new()
                        };

                        let segment = Segment {
                            timing: Some(SegmentTiming::Provider),
                            start,
                            end,
                            text: text.clone(),
                            words,
                        };
                        on_event(InferenceEvent::Segment(segment.clone()));
                        all_segments.push(segment);
                        block_texts.push(text);
                    }

                    on_event(InferenceEvent::Progress(
                        tracker.update(end, known_duration),
                    ));
                }
            }

            if !block_texts.is_empty() {
                prompt = tail_chars(&block_texts.join(" "), config.max_context_chars);
            }

            on_event(InferenceEvent::Progress(
                tracker.update(block.offset + block_duration, known_duration),
            ));
        }

        if cancel.load(Ordering::Relaxed) {
            return Err(WhisperEngineError::Cancelled);
        }
        if !saw_samples || tracker.processed() == 0.0 {
            return Err(WhisperEngineError::NoAudioSamples);
        }

        let done = tracker.finish(known_duration);
        on_event(InferenceEvent::Progress(done));

        Ok(TranscriptionSummary {
            segments: all_segments,
            processed: done.processed,
            duration: done.duration,
            elapsed: done.elapsed,
        })
    }
}

impl Default for WhisperEngine {
    fn default() -> Self {
        Self::new()
    }
}

unsafe extern "C" fn abort_trampoline(user_data: *mut c_void) -> bool {
    if user_data.is_null() {
        return false;
    }
    // SAFETY: `user_data` points to an `AtomicBool` kept alive by the caller's `Arc`
    // for the entire synchronous duration of `WhisperState::full`.
    let flag = unsafe { &*(user_data as *const AtomicBool) };
    flag.load(Ordering::Relaxed)
}

fn normalize_language(raw: &str) -> Option<&str> {
    let trimmed = raw.trim();
    if trimmed.is_empty() || trimmed.eq_ignore_ascii_case("auto") {
        None
    } else {
        Some(trimmed)
    }
}

fn resolve_requested_quantization(options: &Options) -> Result<ModelQuantization> {
    if let Some(q) = options.quantization {
        return Ok(q);
    }
    let ct = options.compute_type.trim().to_ascii_lowercase();
    if ct.is_empty() || ct == "auto" {
        return Ok(default_quantization(&options.model));
    }
    match ct.as_str() {
        "q4_0" => Ok(ModelQuantization::Q4_0),
        "q5_0" => Ok(ModelQuantization::Q5_0),
        "q5_1" => Ok(ModelQuantization::Q5_1),
        "q8_0" => Ok(ModelQuantization::Q8_0),
        "f16" | "float16" => Ok(ModelQuantization::F16),
        _ => Ok(default_quantization(&options.model)),
    }
}

/// Returns the last `max_chars` Unicode scalar values of `text`.
pub fn tail_chars(text: &str, max_chars: usize) -> String {
    if max_chars == 0 {
        return String::new();
    }
    let total = text.chars().count();
    if total <= max_chars {
        return text.to_string();
    }
    text.chars().skip(total - max_chars).collect()
}

fn extract_words(
    seg: &WhisperSegment<'_>,
    span_start_secs: f64,
    block_duration: f64,
    block_offset: f64,
) -> Vec<WordTimestamp> {
    let mut words: Vec<WordTimestamp> = Vec::new();
    let count = seg.n_tokens();

    let mut current_word = String::new();
    let mut word_start = 0.0f64;
    let mut word_end = 0.0f64;
    let mut prob_sum = 0.0f32;
    let mut prob_count = 0u32;

    let flush = |words: &mut Vec<WordTimestamp>,
                 buf: &mut String,
                 start: f64,
                 end: f64,
                 sum: f32,
                 cnt: u32| {
        let trimmed = buf.trim();
        if !trimmed.is_empty() {
            words.push(WordTimestamp {
                word: trimmed.to_string(),
                start,
                end: end.max(start),
                probability: (cnt > 0).then_some(sum / cnt as f32),
            });
        }
        buf.clear();
    };

    for i in 0..count {
        let Some(token) = seg.get_token(i) else {
            continue;
        };
        let Ok(piece) = token.to_str_lossy() else {
            continue;
        };
        // Skip whisper special control tokens like `[_BEG_]`, `[BLANK_AUDIO]`, etc.
        let trimmed_piece = piece.trim();
        if trimmed_piece.starts_with("[_") && trimmed_piece.ends_with(']') {
            continue;
        }
        let data = token.token_data();
        let t0 = restore_timestamp(
            data.t0 as f64 / 100.0,
            span_start_secs,
            block_duration,
            block_offset,
        );
        let t1 = restore_timestamp(
            data.t1 as f64 / 100.0,
            span_start_secs,
            block_duration,
            block_offset,
        );
        let prob = token.token_probability();

        let starts_new = piece.starts_with(' ') && !current_word.is_empty();
        if starts_new {
            flush(
                &mut words,
                &mut current_word,
                word_start,
                word_end,
                prob_sum,
                prob_count,
            );
            prob_sum = 0.0;
            prob_count = 0;
        }

        if current_word.is_empty() {
            word_start = t0;
        }
        word_end = t1;
        current_word.push_str(&piece);
        prob_sum += prob;
        prob_count += 1;
    }

    flush(
        &mut words,
        &mut current_word,
        word_start,
        word_end,
        prob_sum,
        prob_count,
    );

    words
}
