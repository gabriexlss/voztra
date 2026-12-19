//! Transcription workspace page (reworked QuantSlider UX, Live Mic, File Queue,
//! monotonic Progress Card, and draft-safe Transcript Panel).

mod controls;
mod queue;
mod transcript;

use std::collections::HashMap;
use std::time::Instant;

use gpui::{
    App, Context, Entity, FontWeight, Global, Hsla, IntoElement, ParentElement, SharedString,
    Styled, Window, div, px,
};
use voztra_i18n::I18n;
use voztra_protocol::{
    ApiProtocol, EngineProfile, Job, JobStatus, ModelId, ModelQuantization, ModelState, Segment,
    Snapshot,
};

use crate::bridge::MicrophoneDevice;
use crate::shell::VoztraApp;
use crate::state::AppState;
use crate::theme::VoztraTheme;

/// Language selector presets offered per transcription.
pub const LANGUAGE_PRESETS: [(&str, &str); 8] = [
    ("auto", "Auto"),
    ("pt", "PT"),
    ("en", "EN"),
    ("es", "ES"),
    ("fr", "FR"),
    ("de", "DE"),
    ("it", "IT"),
    ("ja", "JA"),
];

/// Persistent UI state for the Transcription page stored as a GPUI [`Global`]
/// so microphone selection, active recording job ID, editor mode, and monotonic
/// progress watermarks survive page switches without modifying `AppState` or `shell.rs`.
#[derive(Default)]
pub struct TranscriptionGlobal {
    pub mic_devices: Vec<MicrophoneDevice>,
    pub mic_loaded: bool,
    pub mic_error: Option<String>,
    pub selected_mic_id: Option<String>,
    pub active_mic_job_id: Option<String>,
    pub editing_job_id: Option<String>,
    pub copied_job_id: Option<String>,
    pub max_percent_by_job: HashMap<String, f64>,
    pub job_started_at: HashMap<String, Instant>,
    pub operation_started_at: Option<(String, Instant)>,
}

impl Global for TranscriptionGlobal {}

/// Ensures [`TranscriptionGlobal`] is initialized in `cx`.
pub(super) fn ensure_global(cx: &mut App) {
    if !cx.has_global::<TranscriptionGlobal>() {
        cx.set_global(TranscriptionGlobal::default());
    }
}

/// Translates `key` via `i18n.t(key)` first, falling back to inline `pt-BR`/`en-US`
/// strings until Wave 4 merges new keys into `assets/locales/*.json`.
pub(super) fn tr(i18n: &I18n, key: &str, pt: &str, en: &str) -> String {
    let val = i18n.t(key);
    if val != key {
        val.to_string()
    } else if i18n.locale().starts_with("en") {
        en.to_string()
    } else {
        pt.to_string()
    }
}

/// Renders the primary transcription workspace page.
pub fn render_transcription(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    ensure_global(cx);
    sync_runtime_tracking(state, cx);

    let show_progress = {
        let s = state.read(cx);
        let has_active_job = s
            .snapshot
            .jobs
            .iter()
            .any(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued));
        has_active_job || s.snapshot.operation.is_some() || s.mic_recording || s.mic_starting
    };

    let mut root = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(controls::render_controls_card(state, cx))
        .child(queue::render_queue_card(state, cx));

    if show_progress {
        root = root.child(queue::render_progress_card(state, cx));
    }

    root.child(transcript::render_transcript_panel(state, window, cx))
}

/// Tracks start timestamps for running jobs/operations and prunes stale entries.
fn sync_runtime_tracking(state: &Entity<AppState>, cx: &mut App) {
    let (running_ids, op_key, active_mic_done) = {
        let s = state.read(cx);
        let running: Vec<String> = s
            .snapshot
            .jobs
            .iter()
            .filter(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued))
            .map(|j| j.id.clone())
            .collect();
        let op = s.snapshot.operation.clone();
        let g_mic = cx.global::<TranscriptionGlobal>().active_mic_job_id.clone();
        let mic_done = g_mic.as_ref().is_some_and(|id| {
            s.snapshot
                .jobs
                .iter()
                .find(|j| &j.id == id)
                .is_some_and(|j| !matches!(j.status, JobStatus::Running | JobStatus::Queued))
        });
        (running, op, mic_done)
    };

    let now = Instant::now();
    let g = cx.global_mut::<TranscriptionGlobal>();
    for id in &running_ids {
        g.job_started_at.entry(id.clone()).or_insert(now);
    }
    g.job_started_at.retain(|id, _| running_ids.contains(id));
    g.max_percent_by_job
        .retain(|id, _| running_ids.contains(id));

    match (op_key, g.operation_started_at.as_ref()) {
        (Some(op), Some((prev, _))) if prev == &op => {}
        (Some(op), _) => g.operation_started_at = Some((op, now)),
        (None, _) => g.operation_started_at = None,
    }

    if active_mic_done {
        g.active_mic_job_id = None;
    }
}

/// Returns `true` when model, quantization, device, and threads must be locked (v1.5 invariant #4).
pub fn is_model_locked(model_state: ModelState) -> bool {
    matches!(
        model_state,
        ModelState::Loaded | ModelState::Loading | ModelState::Unloading
    )
}

/// Returns all built-in Whisper models followed by any custom models present in `snapshot.models`.
pub fn available_models(snapshot: &Snapshot) -> Vec<ModelId> {
    let mut models: Vec<ModelId> = ModelId::BUILTIN.to_vec();
    for entry in &snapshot.models {
        if !models.iter().any(|m| m == &entry.id) {
            models.push(entry.id.clone());
        }
    }
    models
}

/// Returns `true` if any quantization of `model` is marked installed in `snapshot.models`.
pub fn is_model_any_installed(snapshot: &Snapshot, model: &ModelId) -> bool {
    snapshot
        .models
        .iter()
        .find(|m| &m.id == model)
        .is_some_and(|m| m.installed || m.quantizations.iter().any(|q| q.installed))
}

/// Returns `true` if the exact `(model, quant)` pair is installed locally.
pub fn is_quant_installed(snapshot: &Snapshot, model: &ModelId, quant: ModelQuantization) -> bool {
    snapshot
        .models
        .iter()
        .find(|m| &m.id == model)
        .is_some_and(|m| {
            if m.quantizations.is_empty() {
                m.installed && quant == ModelQuantization::F16
            } else {
                m.quantizations
                    .iter()
                    .any(|q| q.quantization == quant && q.installed)
            }
        })
}

/// Returns the active remote [`EngineProfile`], if the active engine is not local Whisper.
pub fn active_remote_profile(state: &AppState) -> Option<&EngineProfile> {
    let active_id = state.active_engine_id();
    if active_id == "whisper" {
        return None;
    }
    state
        .snapshot
        .engines
        .as_ref()
        .and_then(|e| e.profiles.iter().find(|p| p.id == active_id))
}

/// Human-friendly label for a remote [`ApiProtocol`].
pub const fn protocol_label(protocol: ApiProtocol) -> &'static str {
    match protocol {
        ApiProtocol::OpenaiTranscription => "OpenAI Transcription",
        ApiProtocol::OpenaiChat => "OpenAI Chat Audio",
        ApiProtocol::GeminiContent => "Gemini Content",
        ApiProtocol::GeminiInteractions => "Gemini Interactions",
        ApiProtocol::OpenaiLive => "OpenAI Live (WS)",
        ApiProtocol::GeminiLive => "Gemini Live (WS)",
    }
}

/// Returns the i18n key for a [`JobStatus`] badge.
pub const fn job_status_key(status: JobStatus) -> &'static str {
    match status {
        JobStatus::Queued => "status.queued",
        JobStatus::Running => "status.running",
        JobStatus::Complete => "status.complete",
        JobStatus::Cancelled => "status.cancelled",
        JobStatus::Error => "status.error",
        JobStatus::Interrupted => "status.interrupted",
    }
}

/// Visual colors `(background, foreground)` for a [`JobStatus`] badge.
pub fn job_status_colors(status: JobStatus, palette: VoztraTheme) -> (Hsla, Hsla) {
    match status {
        JobStatus::Queued => (palette.muted, palette.muted_fg),
        JobStatus::Running => (palette.accent, palette.primary),
        JobStatus::Complete => (palette.secondary, palette.success),
        JobStatus::Cancelled => (palette.muted, palette.muted_fg),
        JobStatus::Error => (palette.muted, palette.destructive),
        JobStatus::Interrupted => (palette.secondary, palette.warning),
    }
}

/// Returns the i18n key for a [`ModelState`] label.
pub const fn model_state_key(state: ModelState) -> &'static str {
    match state {
        ModelState::Unloaded => "status.model_unloaded",
        ModelState::Loading => "status.model_loading",
        ModelState::Loaded => "status.model_loaded",
        ModelState::Unloading => "status.model_unloading",
    }
}

/// Pure progress snapshot helper representing honest backend/UI progress state.
#[derive(Debug, Clone, PartialEq)]
pub struct ProgressView {
    pub percent: Option<f64>,
    pub stage: String,
    pub elapsed_secs: Option<f64>,
    pub processed_secs: Option<f64>,
    pub duration_secs: Option<f64>,
    pub speed: Option<f64>,
    pub eta_secs: Option<f64>,
    pub indeterminate: bool,
}

/// Keeps reported progress percentages monotonic and clamped to `0.0..=100.0`.
/// Never fabricates a percentage when `next` is `None`.
pub fn update_monotonic_percent(prev: Option<f64>, next: Option<f64>) -> Option<f64> {
    match (prev, next) {
        (_, None) => None,
        (None, Some(n)) if n.is_finite() => Some(n.clamp(0.0, 100.0)),
        (Some(p), Some(n)) if n.is_finite() => Some(p.max(n).clamp(0.0, 100.0)),
        (p, Some(_)) => p.map(|v| v.clamp(0.0, 100.0)),
    }
}

/// Formats seconds as `MM:SS` (or `H:MM:SS` when >= 1 hour).
pub fn format_timestamp(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "00:00".to_string();
    }
    let total = seconds.floor() as u64;
    let h = total / 3600;
    let m = (total % 3600) / 60;
    let s = total % 60;
    if h > 0 {
        format!("{h}:{m:02}:{s:02}")
    } else {
        format!("{m:02}:{s:02}")
    }
}

/// Formats a speed multiplier like `3.4x`.
pub fn format_speed(speed: f64) -> String {
    format!("{speed:.1}x")
}

/// Formats elapsed duration cleanly (`MM:SS` or `Xs`).
pub fn format_elapsed(seconds: f64) -> String {
    if !seconds.is_finite() || seconds < 0.0 {
        return "0s".to_string();
    }
    if seconds >= 60.0 {
        format_timestamp(seconds)
    } else {
        format!("{}s", seconds.floor() as u64)
    }
}

/// Joins segment texts into a single editable/copyable transcript string.
pub fn join_segment_text(segments: &[Segment]) -> String {
    segments
        .iter()
        .map(|s| s.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

/// Builds the [`Segment`] list sent to `export_job`, applying an unsaved draft when present.
pub fn segments_for_export(job: &Job, draft: Option<&str>) -> Vec<Segment> {
    let Some(raw_draft) = draft else {
        return job.segments.clone();
    };
    let lines: Vec<&str> = raw_draft.lines().collect();
    if job.segments.len() == lines.len() && !job.segments.is_empty() {
        job.segments
            .iter()
            .zip(lines)
            .map(|(seg, text)| {
                let mut updated = seg.clone();
                updated.text = text.trim().to_string();
                updated
            })
            .collect()
    } else {
        let start = job.segments.first().map(|s| s.start).unwrap_or(0.0);
        let end = job.segments.last().map(|s| s.end).unwrap_or(start);
        vec![Segment {
            timing: job.segments.first().and_then(|s| s.timing),
            start,
            end,
            text: raw_draft.trim().to_string(),
            words: Vec::new(),
        }]
    }
}

/// Returns the jobs belonging to the latest [`voztra_protocol::TranscriptionRequest`],
/// or up to `limit` most recent jobs if no requests exist yet.
pub fn latest_batch_jobs(snapshot: &Snapshot, limit: usize) -> (Option<&str>, Vec<&Job>) {
    if let Some(req) = snapshot.requests.last() {
        let jobs: Vec<&Job> = req
            .job_ids
            .iter()
            .filter_map(|id| snapshot.jobs.iter().find(|j| &j.id == id))
            .collect();
        if !jobs.is_empty() {
            return (Some(req.title.as_str()), jobs);
        }
    }
    let jobs: Vec<&Job> = snapshot.jobs.iter().rev().take(limit).collect();
    (None, jobs)
}

/// Computes the disabled reason for the primary "Start transcription" action, if any.
pub fn start_disabled_reason(state: &AppState) -> Option<String> {
    if state.pending_files.is_empty() {
        return Some(tr(
            &state.i18n,
            "transcription.queue_empty_hint",
            "Adicione pelo menos um arquivo de áudio para iniciar.",
            "Add at least one audio file to start.",
        ));
    }
    if state.is_busy() {
        return Some(tr(
            &state.i18n,
            "error.worker_busy",
            "O motor está ocupado no momento.",
            "The engine is currently busy.",
        ));
    }
    if state.is_local_engine() && state.snapshot.model_state != ModelState::Loaded {
        return Some(state.t("error.no_model").to_string());
    }
    None
}

/// Small reusable pill/badge element.
pub(super) fn status_pill(label: impl Into<SharedString>, bg: Hsla, fg: Hsla) -> gpui::Div {
    div()
        .px(px(8.0))
        .py(px(2.0))
        .rounded_full()
        .bg(bg)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(fg)
        .child(label.into())
}

/// Formats a job title (`display_name` if set, otherwise file name).
pub(super) fn job_title(job: &Job) -> String {
    job.display_name
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .unwrap_or(&job.file.name)
        .to_string()
}

/// Returns the human-readable engine/model tag for a job header.
pub(super) fn job_engine_badge(job: &Job) -> String {
    if let Some(profile) = &job.engine {
        let model = if profile.model.trim().is_empty() {
            protocol_label(profile.protocol).to_string()
        } else {
            profile.model.clone()
        };
        format!("{} · {model}", profile.name)
    } else {
        let quant = job
            .options
            .quantization
            .map(|q| q.label().to_string())
            .unwrap_or_else(|| job.options.compute_type.to_uppercase());
        format!("Whisper · {} · {quant}", job.options.model)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{MockCoreBridge, default_mock_snapshot, empty_snapshot};
    use voztra_protocol::{AudioFile, Options, TranscriptionRequest};

    fn make_job(id: &str, status: JobStatus, segments: Vec<Segment>) -> Job {
        Job {
            id: id.to_string(),
            request_id: None,
            display_name: Some(format!("{id}.wav")),
            engine: None,
            usage: None,
            microphone: false,
            file: AudioFile {
                id: format!("f-{id}"),
                name: format!("{id}.wav"),
                path: format!("/tmp/{id}.wav"),
            },
            options: Options::default(),
            segments,
            status,
            created_at: "2026-12-19T00:00:00Z".to_string(),
            message: None,
            post_process_mode: None,
            post_processed_text: None,
        }
    }

    #[test]
    fn model_lock_respects_v15_invariant() {
        assert!(!is_model_locked(ModelState::Unloaded));
        assert!(is_model_locked(ModelState::Loading));
        assert!(is_model_locked(ModelState::Loaded));
        assert!(is_model_locked(ModelState::Unloading));
    }

    #[test]
    fn available_models_includes_builtins_and_custom() {
        let mut snap = default_mock_snapshot();
        snap.models.push(voztra_protocol::ModelEntry {
            name: "Custom PT".to_string(),
            id: ModelId::Custom("custom-pt".to_string()),
            bytes: 100,
            installed: true,
            partial: false,
            download_bytes: 100,
            estimated: false,
            custom: true,
            quantizations: Vec::new(),
            error: None,
        });
        let list = available_models(&snap);
        assert!(list.contains(&ModelId::Tiny));
        assert!(list.contains(&ModelId::Turbo));
        assert!(list.contains(&ModelId::Custom("custom-pt".to_string())));
    }

    #[test]
    fn quant_installed_checks_exact_tier() {
        let snap = default_mock_snapshot();
        assert!(is_quant_installed(
            &snap,
            &ModelId::Small,
            ModelQuantization::Q5_1
        ));
        assert!(is_quant_installed(
            &snap,
            &ModelId::Small,
            ModelQuantization::Q8_0
        ));
        assert!(!is_quant_installed(
            &snap,
            &ModelId::Small,
            ModelQuantization::Q4_0
        ));
        assert!(!is_quant_installed(
            &snap,
            &ModelId::Medium,
            ModelQuantization::Q8_0
        ));
    }

    #[test]
    fn monotonic_percent_never_fakes_none_and_never_regresses() {
        assert_eq!(update_monotonic_percent(None, None), None);
        assert_eq!(update_monotonic_percent(Some(42.0), None), None);
        assert_eq!(update_monotonic_percent(None, Some(15.5)), Some(15.5));
        assert_eq!(update_monotonic_percent(Some(40.0), Some(32.0)), Some(40.0));
        assert_eq!(update_monotonic_percent(Some(40.0), Some(65.0)), Some(65.0));
        assert_eq!(
            update_monotonic_percent(Some(90.0), Some(140.0)),
            Some(100.0)
        );
        assert_eq!(update_monotonic_percent(None, Some(-5.0)), Some(0.0));
        assert_eq!(
            update_monotonic_percent(Some(25.0), Some(f64::NAN)),
            Some(25.0)
        );
    }

    #[test]
    fn timestamp_and_elapsed_formatting() {
        assert_eq!(format_timestamp(0.0), "00:00");
        assert_eq!(format_timestamp(65.9), "01:05");
        assert_eq!(format_timestamp(3661.0), "1:01:01");
        assert_eq!(format_timestamp(-3.0), "00:00");
        assert_eq!(format_elapsed(12.4), "12s");
        assert_eq!(format_elapsed(125.0), "02:05");
        assert_eq!(format_speed(3.44), "3.4x");
    }

    #[test]
    fn segments_for_export_preserves_timestamps_on_matching_lines() {
        let job = make_job(
            "j1",
            JobStatus::Complete,
            vec![
                Segment {
                    timing: None,
                    start: 0.0,
                    end: 2.0,
                    text: "old one".into(),
                    words: Vec::new(),
                },
                Segment {
                    timing: None,
                    start: 2.0,
                    end: 5.0,
                    text: "old two".into(),
                    words: Vec::new(),
                },
            ],
        );
        let exported = segments_for_export(&job, Some("new one\nnew two"));
        assert_eq!(exported.len(), 2);
        assert_eq!(exported[0].start, 0.0);
        assert_eq!(exported[0].text, "new one");
        assert_eq!(exported[1].end, 5.0);
        assert_eq!(exported[1].text, "new two");

        let single = segments_for_export(&job, Some("merged paragraph"));
        assert_eq!(single.len(), 1);
        assert_eq!(single[0].start, 0.0);
        assert_eq!(single[0].end, 5.0);
        assert_eq!(single[0].text, "merged paragraph");
    }

    #[test]
    fn latest_batch_jobs_prefers_last_request() {
        let mut snap = empty_snapshot();
        snap.jobs = vec![
            make_job("j1", JobStatus::Complete, Vec::new()),
            make_job("j2", JobStatus::Running, Vec::new()),
            make_job("j3", JobStatus::Queued, Vec::new()),
        ];
        snap.requests = vec![TranscriptionRequest {
            id: "r1".into(),
            title: "Lote 1".into(),
            created_at: "2026-12-19T00:00:00Z".into(),
            job_ids: vec!["j2".into(), "j3".into()],
        }];
        let (title, jobs) = latest_batch_jobs(&snap, 5);
        assert_eq!(title, Some("Lote 1"));
        assert_eq!(jobs.len(), 2);
        assert_eq!(jobs[0].id, "j2");
        assert_eq!(jobs[1].id, "j3");
    }

    #[test]
    fn start_disabled_reason_guards_empty_unloaded_and_busy() {
        let bridge = std::sync::Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge);
        assert!(start_disabled_reason(&state).is_some());

        state.pending_files.push(AudioFile {
            id: "f1".into(),
            name: "clip.wav".into(),
            path: "/tmp/clip.wav".into(),
        });
        assert!(start_disabled_reason(&state).is_some()); // model unloaded

        state.snapshot.model_state = ModelState::Loaded;
        assert!(start_disabled_reason(&state).is_none());

        state.snapshot.operation = Some("benchmark".into());
        assert!(start_disabled_reason(&state).is_some());
    }
}
