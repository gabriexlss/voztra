//! Reactive GPUI [`AppState`] enforcing all Voztra v1.5 UX invariants.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use gpui::{Context, Entity, Window};
use voztra_i18n::I18n;
use voztra_protocol::{
    AudioFile, ConfirmationRequest, Job, JobStatus, Metrics, ModelQuantization, ModelState,
    Options, Segment, Snapshot, UpdateState,
};

use crate::bridge::{BackendEvent, CoreBridge, ExportFormat};
use crate::theme::{ThemeMode, sync_gpui_theme};

/// The 7 persistent application pages.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum PageId {
    #[default]
    Transcription,
    Engines,
    Models,
    Gpu,
    History,
    Settings,
    News,
}

impl PageId {
    /// Navigation sidebar ordering matching Voztra v1.5.
    pub const ALL: [PageId; 7] = [
        Self::Transcription,
        Self::Engines,
        Self::Models,
        Self::Gpu,
        Self::History,
        Self::Settings,
        Self::News,
    ];

    /// Stable identifier string for element IDs and routing.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Transcription => "transcription",
            Self::Engines => "engines",
            Self::Models => "models",
            Self::Gpu => "gpu",
            Self::History => "history",
            Self::Settings => "settings",
            Self::News => "news",
        }
    }

    /// i18n key for the navigation label and page title.
    pub const fn title_key(self) -> &'static str {
        match self {
            Self::Transcription => "nav.transcription",
            Self::Engines => "nav.engines",
            Self::Models => "nav.models",
            Self::Gpu => "nav.gpu",
            Self::History => "nav.history",
            Self::Settings => "nav.settings",
            Self::News => "nav.updates",
        }
    }

    /// i18n key for the subtitle shown under the page title.
    pub const fn description_key(self) -> &'static str {
        match self {
            Self::Transcription => "shell.page_desc.transcription",
            Self::Engines => "shell.page_desc.engines",
            Self::Models => "shell.page_desc.models",
            Self::Gpu => "shell.page_desc.gpu",
            Self::History => "shell.page_desc.history",
            Self::Settings => "shell.page_desc.settings",
            Self::News => "shell.page_desc.news",
        }
    }
}

/// Visual severity for floating toast notifications.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ToastKind {
    Info,
    Success,
    Warning,
    Error,
}

/// Floating notification item rendered by [`crate::components::toasts`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ToastNotice {
    pub id: u64,
    pub kind: ToastKind,
    pub message: String,
}

/// Central reactive UI state owned by a single GPUI `Entity<AppState>`.
///
/// Enforces the authoritative v1.5 UX invariants:
/// - Switching `page` never clears drafts, pending files, options, or engine state.
/// - Unsaved transcript `drafts` survive incoming [`Snapshot`] events and are cleared
///   only when `export_job` succeeds.
/// - Editing a draft is blocked while its job is `Running` or `Queued`.
/// - A new `active_job_id` only steals `selected_job_id` when nothing is selected or
///   when the previously active job was the one selected.
pub struct AppState {
    pub bridge: Arc<dyn CoreBridge>,
    pub snapshot: Snapshot,
    pub metrics: Option<Metrics>,
    pub updates: UpdateState,
    pub i18n: I18n,
    pub theme_mode: ThemeMode,
    pub page: PageId,
    pub selected_job_id: Option<String>,
    pub drafts: HashMap<String, String>,
    pub pending_files: Vec<AudioFile>,
    pub options: Options,
    pub resources_open: bool,
    pub engine_menu_open: bool,
    pub pending_confirmation: Option<ConfirmationRequest>,
    pub error: Option<String>,
    pub toast_messages: Vec<ToastNotice>,
    pub mic_recording: bool,
    pub mic_starting: bool,
    next_toast_id: u64,
}

impl AppState {
    /// Creates a new [`AppState`] seeded from `bridge.snapshot()` and `bridge.updates_snapshot()`.
    pub fn new(bridge: Arc<dyn CoreBridge>) -> Self {
        let snapshot = bridge.snapshot();
        let updates = bridge.updates_snapshot();
        let selected_job_id = snapshot
            .active_job_id
            .clone()
            .or_else(|| snapshot.jobs.first().map(|j| j.id.clone()));
        let error = snapshot.error.clone();
        let options = Options {
            threads: snapshot.threads.max(1),
            ..Options::default()
        };

        Self {
            bridge,
            snapshot,
            metrics: None,
            updates,
            i18n: I18n::new(),
            theme_mode: ThemeMode::Dark,
            page: PageId::Transcription,
            selected_job_id,
            drafts: HashMap::new(),
            pending_files: Vec::new(),
            options,
            resources_open: false,
            engine_menu_open: false,
            pending_confirmation: None,
            error,
            toast_messages: Vec::new(),
            mic_recording: false,
            mic_starting: false,
            next_toast_id: 1,
        }
    }

    /// Returns the active [`VoztraTheme`](crate::theme::VoztraTheme) palette.
    pub fn palette(&self) -> crate::theme::VoztraTheme {
        self.theme_mode.palette()
    }

    /// Translates an i18n key using the active locale.
    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        self.i18n.t(key)
    }

    /// Translates an i18n key with `{placeholder}` interpolation.
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        self.i18n.t_args(key, args)
    }

    /// Switches the active page without disturbing drafts, pending files, or engine state.
    pub fn set_page(&mut self, page: PageId) {
        self.page = page;
        self.engine_menu_open = false;
    }

    /// Returns the active engine ID (`"whisper"` for local, or a remote profile ID).
    pub fn active_engine_id(&self) -> &str {
        self.snapshot
            .engines
            .as_ref()
            .map(|e| e.active_id.as_str())
            .filter(|id| !id.is_empty())
            .unwrap_or("whisper")
    }

    /// Returns `true` when the active engine is local Whisper.
    pub fn is_local_engine(&self) -> bool {
        self.active_engine_id() == "whisper"
    }

    /// Returns a human-friendly name for the active engine.
    pub fn active_engine_label(&self) -> String {
        let active_id = self.active_engine_id();
        if active_id == "whisper" {
            return self.i18n.t("shell.engine_local").to_string();
        }
        self.snapshot
            .engines
            .as_ref()
            .and_then(|e| e.profiles.iter().find(|p| p.id == active_id))
            .map(|p| p.name.clone())
            .unwrap_or_else(|| active_id.to_string())
    }

    /// Returns `true` while any transcription, model load/unload, operation, or mic capture is active.
    pub fn is_busy(&self) -> bool {
        let job_busy = self
            .snapshot
            .jobs
            .iter()
            .any(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued));
        let model_busy = matches!(
            self.snapshot.model_state,
            ModelState::Loading | ModelState::Unloading
        );
        let op_busy = self.snapshot.operation.is_some();
        job_busy || model_busy || op_busy || self.mic_recording || self.mic_starting
    }

    /// Returns `true` when switching engines is permitted.
    ///
    /// Per v1.5 spec, engine switching is blocked while busy except during read-only
    /// `api-models` listing operations.
    pub fn can_switch_engine(&self) -> bool {
        let job_busy = self
            .snapshot
            .jobs
            .iter()
            .any(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued));
        let model_busy = matches!(
            self.snapshot.model_state,
            ModelState::Loading | ModelState::Unloading
        );
        let blocking_op = self
            .snapshot
            .operation
            .as_deref()
            .is_some_and(|op| op != "api-models");
        !(job_busy || model_busy || blocking_op || self.mic_recording || self.mic_starting)
    }

    /// Returns the currently selected job, if present in the latest snapshot.
    pub fn selected_job(&self) -> Option<&Job> {
        let id = self.selected_job_id.as_deref()?;
        self.snapshot.jobs.iter().find(|j| j.id == id)
    }

    /// Returns `true` if `job_id` can accept transcript draft edits (blocked when `Running`/`Queued`).
    pub fn can_edit_job(&self, job_id: &str) -> bool {
        !self
            .snapshot
            .jobs
            .iter()
            .any(|j| j.id == job_id && matches!(j.status, JobStatus::Running | JobStatus::Queued))
    }

    /// Updates an unsaved transcript draft if the job is not actively `Running` or `Queued`.
    /// Returns `true` if the edit was accepted.
    pub fn set_draft(&mut self, job_id: impl Into<String>, text: impl Into<String>) -> bool {
        let id = job_id.into();
        if !self.can_edit_job(&id) {
            return false;
        }
        self.drafts.insert(id, text.into());
        true
    }

    /// Reads the unsaved draft for `job_id`, if any.
    pub fn draft(&self, job_id: &str) -> Option<&str> {
        self.drafts.get(job_id).map(String::as_str)
    }

    /// Applies an incoming [`Snapshot`] while preserving `drafts` and the selection-stealing rule.
    pub fn apply_snapshot(&mut self, incoming: Snapshot) {
        let prev_active = self.snapshot.active_job_id.clone();
        let next_active = incoming.active_job_id.clone();

        if let Some(new_active_id) = next_active.as_deref() {
            let should_steal = self.selected_job_id.is_none()
                || (prev_active.is_some() && self.selected_job_id == prev_active);
            if should_steal {
                self.selected_job_id = Some(new_active_id.to_string());
            }
        }

        if let Some(err) = incoming.error.clone() {
            self.error = Some(err);
        }

        self.snapshot = incoming;
    }

    /// Applies any backend push event to `AppState`.
    pub fn apply_event(&mut self, event: BackendEvent) {
        match event {
            BackendEvent::Snapshot(snap) => self.apply_snapshot(*snap),
            BackendEvent::Metrics(metrics) => self.metrics = Some(metrics),
            BackendEvent::Updates(updates) => self.updates = updates,
            BackendEvent::Confirmation(req) => self.pending_confirmation = Some(req),
            BackendEvent::ConfirmationCleared(id) => {
                if self
                    .pending_confirmation
                    .as_ref()
                    .is_some_and(|req| req.id == id)
                {
                    self.pending_confirmation = None;
                }
            }
            BackendEvent::Error(msg) => {
                self.error = Some(msg.clone());
                self.push_toast(ToastKind::Error, msg);
            }
            BackendEvent::Notice(msg) => {
                self.push_toast(ToastKind::Info, msg);
            }
        }
    }

    /// Appends a toast notification and returns its assigned ID.
    pub fn push_toast(&mut self, kind: ToastKind, message: impl Into<String>) -> u64 {
        let id = self.next_toast_id;
        self.next_toast_id += 1;
        self.toast_messages.push(ToastNotice {
            id,
            kind,
            message: message.into(),
        });
        if self.toast_messages.len() > 5 {
            self.toast_messages.remove(0);
        }
        id
    }

    /// Dismisses a toast by ID.
    pub fn dismiss_toast(&mut self, id: u64) {
        self.toast_messages.retain(|t| t.id != id);
    }

    /// Clears the shell error banner.
    pub fn clear_error(&mut self) {
        self.error = None;
    }

    /// Updates theme mode and notifies the backend bridge.
    pub fn set_theme_mode(&mut self, mode: ThemeMode) {
        if self.theme_mode == mode {
            return;
        }
        self.theme_mode = mode;
        let locale = self.i18n.locale().to_string();
        if let Err(err) = self.bridge.update_settings(mode, locale) {
            self.error = Some(err);
        }
    }

    /// Toggles between Light and Dark mode and syncs `gpui-component`'s theme global.
    pub fn toggle_theme(&mut self, window: Option<&mut Window>, cx: &mut gpui::App) {
        let next = self.theme_mode.toggled();
        self.set_theme_mode(next);
        sync_gpui_theme(next, window, cx);
    }

    /// Updates the UI locale if available and persists the preference via `bridge.update_settings`.
    pub fn set_locale(&mut self, code: &str) -> bool {
        if !self.i18n.set_locale(code) {
            return false;
        }
        if let Err(err) = self
            .bridge
            .update_settings(self.theme_mode, code.to_string())
        {
            self.error = Some(err);
        }
        true
    }

    /// Updates the selected quantization tier in `self.options`.
    pub fn set_quantization(&mut self, quant: ModelQuantization) {
        self.options.quantization = Some(quant);
        self.options.compute_type = quant.as_str().to_string();
    }

    /// Returns the currently selected quantization tier (defaults to `Q8_0`).
    pub fn selected_quantization(&self) -> ModelQuantization {
        self.options.quantization.unwrap_or_default()
    }

    /// Imports external file paths via the backend bridge into `pending_files` (deduplicated by path).
    pub fn import_paths(&mut self, paths: Vec<PathBuf>) {
        if paths.is_empty() {
            return;
        }
        match self.bridge.import_paths(paths) {
            Ok(files) => {
                let added = files.len();
                for file in files {
                    if !self
                        .pending_files
                        .iter()
                        .any(|existing| existing.path == file.path)
                    {
                        self.pending_files.push(file);
                    }
                }
                if added > 0 {
                    self.push_toast(ToastKind::Success, format!("{added} audio file(s) added"));
                }
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.push_toast(ToastKind::Error, err);
            }
        }
    }

    /// Exports a job transcript via the bridge and clears its unsaved draft ONLY on success.
    pub fn export_job(
        &mut self,
        job_id: &str,
        format: ExportFormat,
        segments: Vec<Segment>,
    ) -> Result<Option<PathBuf>, String> {
        let result = self.bridge.export_job(job_id.to_string(), format, segments);
        match result {
            Ok(path) => {
                if let Some(ref p) = path {
                    self.drafts.remove(job_id);
                    self.push_toast(ToastKind::Success, format!("Exported {}", p.display()));
                }
                Ok(path)
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.push_toast(ToastKind::Error, err.clone());
                Err(err)
            }
        }
    }

    /// Requests switching to another engine via the bridge (blocked while busy except `api-models`).
    pub fn switch_engine(&mut self, id: &str) {
        self.engine_menu_open = false;
        if !self.can_switch_engine() {
            let msg = self.i18n.t("shell.engine_busy_hint").to_string();
            self.push_toast(ToastKind::Warning, msg);
            return;
        }
        if id == self.active_engine_id() {
            return;
        }
        if let Err(err) = self.bridge.switch_engine(id.to_string()) {
            self.error = Some(err.clone());
            self.push_toast(ToastKind::Error, err);
        }
    }

    /// Answers a pending confirmation prompt and clears it locally once accepted by the bridge.
    pub fn answer_confirmation(&mut self, accepted: bool) {
        let Some(req) = self.pending_confirmation.clone() else {
            return;
        };
        match self.bridge.answer_confirmation(req.id.clone(), accepted) {
            Ok(()) => {
                self.pending_confirmation = None;
            }
            Err(err) => {
                self.error = Some(err.clone());
                self.push_toast(ToastKind::Error, err);
            }
        }
    }

    /// Returns the total free VRAM across detected GPUs, if reported by telemetry/device discovery.
    pub fn available_gpu_vram(&self) -> Option<u64> {
        self.metrics
            .as_ref()
            .and_then(|m| {
                m.gpus
                    .iter()
                    .filter(|g| g.total > 0)
                    .map(|g| g.total.saturating_sub(g.used))
                    .max()
            })
            .or_else(|| {
                self.snapshot
                    .devices
                    .iter()
                    .filter_map(|d| d.vram_free)
                    .max()
            })
    }
}

/// Spawns a GPUI foreground task draining `bridge.subscribe_events()` into `state`.
pub fn start_event_pump<V: 'static>(
    state: Entity<AppState>,
    cx: &mut Context<V>,
) -> gpui::Task<()> {
    let rx = state.read(cx).bridge.subscribe_events();
    cx.spawn(async move |_view, cx| {
        loop {
            let mut batch = Vec::new();
            let mut disconnected = false;
            loop {
                match rx.try_recv() {
                    Ok(ev) => batch.push(ev),
                    Err(std::sync::mpsc::TryRecvError::Empty) => break,
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        disconnected = true;
                        break;
                    }
                }
            }
            if !batch.is_empty() {
                state.update(cx, |s, cx| {
                    for event in batch {
                        s.apply_event(event);
                    }
                    cx.notify();
                });
            }
            if disconnected {
                break;
            }
            cx.background_executor()
                .timer(Duration::from_millis(50))
                .await;
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bridge::{MockCoreBridge, empty_snapshot};
    use voztra_protocol::{AudioFile, ConfirmationRequest, ModelId};

    fn make_job(id: &str, status: JobStatus) -> Job {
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
            segments: vec![Segment {
                timing: None,
                start: 0.0,
                end: 1.0,
                text: "hello".to_string(),
                words: Vec::new(),
            }],
            status,
            created_at: "2026-12-19T00:00:00Z".to_string(),
            message: None,
            post_process_mode: None,
            post_processed_text: None,
        }
    }

    #[test]
    fn switching_pages_preserves_drafts_and_pending_files() {
        let bridge = Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge);
        state.pending_files.push(AudioFile {
            id: "f1".into(),
            name: "clip.wav".into(),
            path: "/tmp/clip.wav".into(),
        });
        assert!(state.set_draft("mock-job-1", "edited transcript"));

        for page in PageId::ALL {
            state.set_page(page);
            assert_eq!(state.draft("mock-job-1"), Some("edited transcript"));
            assert_eq!(state.pending_files.len(), 1);
        }
    }

    #[test]
    fn drafts_survive_snapshots_and_clear_only_on_export() {
        let bridge = Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge.clone());
        assert!(state.set_draft("mock-job-1", "unsaved edits"));

        // Incoming snapshot must preserve draft.
        let mut snap = bridge.snapshot();
        snap.cpu_name = "Updated CPU".to_string();
        state.apply_snapshot(snap);
        assert_eq!(state.draft("mock-job-1"), Some("unsaved edits"));

        // Successful export clears draft.
        let res = state.export_job("mock-job-1", ExportFormat::Srt, Vec::new());
        assert!(res.is_ok());
        assert_eq!(state.draft("mock-job-1"), None);
    }

    #[test]
    fn draft_editing_blocked_while_job_running_or_queued() {
        let mut snap = empty_snapshot();
        snap.jobs = vec![
            make_job("running-job", JobStatus::Running),
            make_job("queued-job", JobStatus::Queued),
            make_job("done-job", JobStatus::Complete),
        ];
        let bridge = Arc::new(MockCoreBridge::with_snapshot(snap));
        let mut state = AppState::new(bridge);

        assert!(!state.can_edit_job("running-job"));
        assert!(!state.set_draft("running-job", "blocked"));
        assert!(!state.can_edit_job("queued-job"));
        assert!(!state.set_draft("queued-job", "blocked"));
        assert!(state.can_edit_job("done-job"));
        assert!(state.set_draft("done-job", "allowed"));
    }

    #[test]
    fn active_job_steals_selection_only_when_none_or_previous_active_selected() {
        let mut snap1 = empty_snapshot();
        snap1.jobs = vec![
            make_job("job-a", JobStatus::Complete),
            make_job("job-b", JobStatus::Running),
        ];
        snap1.active_job_id = Some("job-b".into());
        let bridge = Arc::new(MockCoreBridge::with_snapshot(snap1.clone()));
        let mut state = AppState::new(bridge);
        assert_eq!(state.selected_job_id.as_deref(), Some("job-b"));

        // User inspects historical job-a: incoming job-c must NOT steal selection.
        state.selected_job_id = Some("job-a".into());
        let mut snap2 = snap1.clone();
        snap2.jobs.push(make_job("job-c", JobStatus::Running));
        snap2.active_job_id = Some("job-c".into());
        state.apply_snapshot(snap2);
        assert_eq!(state.selected_job_id.as_deref(), Some("job-a"));

        // If user WAS on active job-c, incoming job-d DOES steal selection.
        state.selected_job_id = Some("job-c".into());
        let mut snap3 = state.snapshot.clone();
        snap3.jobs.push(make_job("job-d", JobStatus::Running));
        snap3.active_job_id = Some("job-d".into());
        state.apply_snapshot(snap3);
        assert_eq!(state.selected_job_id.as_deref(), Some("job-d"));

        // If nothing was selected, incoming active job-e steals selection.
        state.selected_job_id = None;
        let mut snap4 = state.snapshot.clone();
        snap4.active_job_id = Some("job-e".into());
        state.apply_snapshot(snap4);
        assert_eq!(state.selected_job_id.as_deref(), Some("job-e"));
    }

    #[test]
    fn theme_and_locale_switching_persist_via_bridge() {
        let bridge = Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge.clone());

        state.set_theme_mode(ThemeMode::Light);
        assert_eq!(state.theme_mode, ThemeMode::Light);
        assert!(state.set_locale("en-US"));
        assert_eq!(state.i18n.locale(), "en-US");
        assert!(!state.set_locale("zz-ZZ"));

        bridge.inspect(|mock| {
            assert_eq!(
                mock.last_settings,
                Some((ThemeMode::Light, "en-US".to_string()))
            );
        });
    }

    #[test]
    fn mock_events_update_state_and_confirmations() {
        let bridge = Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge.clone());

        state.apply_event(BackendEvent::Metrics(MockCoreBridge::sample_metrics()));
        assert!(state.metrics.is_some());

        state.apply_event(BackendEvent::Confirmation(ConfirmationRequest {
            id: "c1".into(),
            title: "Switch engine?".into(),
            description: "Will restart worker.".into(),
            action: "switch".into(),
        }));
        assert!(state.pending_confirmation.is_some());

        state.answer_confirmation(true);
        assert!(state.pending_confirmation.is_none());
        bridge.inspect(|mock| {
            assert_eq!(mock.answered_confirmations, vec![("c1".into(), true)]);
        });
    }

    #[test]
    fn quantization_selection_syncs_compute_type() {
        let bridge = Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge);
        state.set_quantization(ModelQuantization::Q5_1);
        assert_eq!(state.selected_quantization(), ModelQuantization::Q5_1);
        assert_eq!(state.options.compute_type, "q5_1");
        assert_eq!(state.options.model, ModelId::Small);
    }

    #[test]
    fn cancelled_export_preserves_unsaved_draft() {
        struct CancelExportBridge(MockCoreBridge);
        impl CoreBridge for CancelExportBridge {
            fn snapshot(&self) -> Snapshot {
                self.0.snapshot()
            }
            fn subscribe_events(&self) -> std::sync::mpsc::Receiver<BackendEvent> {
                self.0.subscribe_events()
            }
            fn select_files(&self) -> Result<Vec<AudioFile>, String> {
                self.0.select_files()
            }
            fn import_paths(&self, paths: Vec<PathBuf>) -> Result<Vec<AudioFile>, String> {
                self.0.import_paths(paths)
            }
            fn start_request(&self, file_ids: Vec<String>, options: Options) -> Result<(), String> {
                self.0.start_request(file_ids, options)
            }
            fn cancel(&self) -> Result<(), String> {
                self.0.cancel()
            }
            fn rename(
                &self,
                kind: crate::bridge::RenameKind,
                id: String,
                title: String,
            ) -> Result<(), String> {
                self.0.rename(kind, id, title)
            }
            fn delete_job(&self, id: String) -> Result<(), String> {
                self.0.delete_job(id)
            }
            fn delete_request(&self, id: String) -> Result<(), String> {
                self.0.delete_request(id)
            }
            fn search_history(&self, query: String) -> Result<Vec<Job>, String> {
                self.0.search_history(query)
            }
            fn model_action(
                &self,
                action: voztra_protocol::ModelAction,
                model: Option<ModelId>,
                quant: Option<ModelQuantization>,
                options: Option<Options>,
            ) -> Result<(), String> {
                self.0.model_action(action, model, quant, options)
            }
            fn switch_engine(&self, id: String) -> Result<(), String> {
                self.0.switch_engine(id)
            }
            fn save_engine(
                &self,
                profile: voztra_protocol::EngineProfile,
                key: Option<String>,
                remember: bool,
            ) -> Result<voztra_protocol::EngineProfile, String> {
                self.0.save_engine(profile, key, remember)
            }
            fn apply_engine(
                &self,
                profile: voztra_protocol::EngineProfile,
                key: Option<String>,
            ) -> Result<(), String> {
                self.0.apply_engine(profile, key)
            }
            fn discard_engine_draft(&self, id: String) -> Result<(), String> {
                self.0.discard_engine_draft(id)
            }
            fn delete_engine(&self, id: String) -> Result<(), String> {
                self.0.delete_engine(id)
            }
            fn engine_models(
                &self,
                id: String,
            ) -> Result<Vec<voztra_protocol::RemoteModel>, String> {
                self.0.engine_models(id)
            }
            fn test_engine(&self, id: String) -> Result<voztra_protocol::EngineTest, String> {
                self.0.test_engine(id)
            }
            fn list_microphones(&self) -> Result<Vec<crate::bridge::MicrophoneDevice>, String> {
                self.0.list_microphones()
            }
            fn start_microphone(&self, device_id: Option<String>) -> Result<String, String> {
                self.0.start_microphone(device_id)
            }
            fn finish_microphone(&self, job_id: String) -> Result<(), String> {
                self.0.finish_microphone(job_id)
            }
            fn export_job(
                &self,
                _job_id: String,
                _format: ExportFormat,
                _segments: Vec<Segment>,
            ) -> Result<Option<PathBuf>, String> {
                Ok(None)
            }
            fn updates_snapshot(&self) -> UpdateState {
                self.0.updates_snapshot()
            }
            fn update_command(&self, cmd: voztra_protocol::UpdateCommand) -> Result<(), String> {
                self.0.update_command(cmd)
            }
            fn set_automatic_updates(&self, enabled: bool) -> Result<(), String> {
                self.0.set_automatic_updates(enabled)
            }
            fn answer_confirmation(&self, id: String, accepted: bool) -> Result<(), String> {
                self.0.answer_confirmation(id, accepted)
            }
            fn open_reference(&self, url: String) -> Result<(), String> {
                self.0.open_reference(url)
            }
            fn update_settings(&self, theme: ThemeMode, locale: String) -> Result<(), String> {
                self.0.update_settings(theme, locale)
            }
        }

        let bridge = Arc::new(CancelExportBridge(MockCoreBridge::new()));
        let mut state = AppState::new(bridge);
        assert!(state.set_draft("mock-job-1", "keep me"));

        let res = state.export_job("mock-job-1", ExportFormat::Txt, Vec::new());
        assert_eq!(res, Ok(None));
        assert_eq!(state.draft("mock-job-1"), Some("keep me"));
    }

    #[test]
    fn switch_engine_allowed_during_api_models_but_blocked_during_other_ops() {
        let bridge = Arc::new(MockCoreBridge::new());
        let mut state = AppState::new(bridge.clone());

        // Blocking op prevents switching.
        state.snapshot.operation = Some("download".to_string());
        assert!(state.is_busy());
        assert!(!state.can_switch_engine());
        state.switch_engine("openai-default");
        bridge.inspect(|mock| assert!(mock.switched_engines.is_empty()));

        // Read-only api-models allows switching even while busy.
        state.snapshot.operation = Some("api-models".to_string());
        assert!(state.is_busy());
        assert!(state.can_switch_engine());
        state.switch_engine("openai-default");
        bridge.inspect(|mock| assert_eq!(mock.switched_engines, vec!["openai-default"]));
    }
}
