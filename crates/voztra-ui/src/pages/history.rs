//! SQLite FTS5 searchable transcription history page (owned by `ui-meta`).
//!
//! Features:
//! - Instant full-text search via `bridge.search_history(query)` (SQLite FTS5).
//! - Status filter chips (`Todos`, `Concluídos`, `Em andamento`, `Erro/Cancelado`).
//! - Requests grouped with their child jobs, plus orphan jobs.
//! - Inline rename for both requests and jobs, inline delete confirmation, quick
//!   export (`TXT` / `SRT` / `VTT` / `JSON`), and **Abrir na Transcrição**.

use std::cell::RefCell;
use std::collections::hash_map::DefaultHasher;
use std::collections::{HashMap, HashSet};
use std::hash::{Hash, Hasher};

use gpui::{
    AppContext as _, Context, ElementId, Entity, EntityId, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px,
};
use gpui_component::input::{Input, InputEvent, InputState};
use voztra_protocol::{Job, JobStatus, TranscriptionRequest};

use crate::bridge::{ExportFormat, RenameKind};
use crate::pages::page_card;
use crate::shell::VoztraApp;
use crate::state::{AppState, PageId, ToastKind};
use crate::theme::{VoztraTheme, layout};

/// Status filter chips rendered above the history list.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum HistoryStatusFilter {
    #[default]
    All,
    Complete,
    InProgress,
    ErrorOrCancelled,
}

impl HistoryStatusFilter {
    pub const ALL: [HistoryStatusFilter; 4] = [
        Self::All,
        Self::Complete,
        Self::InProgress,
        Self::ErrorOrCancelled,
    ];

    pub fn matches(self, status: JobStatus) -> bool {
        match self {
            Self::All => true,
            Self::Complete => matches!(status, JobStatus::Complete),
            Self::InProgress => matches!(status, JobStatus::Queued | JobStatus::Running),
            Self::ErrorOrCancelled => matches!(
                status,
                JobStatus::Error | JobStatus::Cancelled | JobStatus::Interrupted
            ),
        }
    }

    pub fn as_str(self) -> &'static str {
        match self {
            Self::All => "all",
            Self::Complete => "complete",
            Self::InProgress => "in-progress",
            Self::ErrorOrCancelled => "error-cancelled",
        }
    }
}

/// Grouped history view model: request groups paired with their matched child jobs,
/// plus any standalone/orphan jobs that do not belong to a known request.
#[derive(Debug, Clone, PartialEq)]
pub struct GroupedHistory {
    pub requests: Vec<(TranscriptionRequest, Vec<Job>)>,
    pub orphans: Vec<Job>,
}

/// Groups `jobs` under their parent `requests` (by `job.request_id` or `req.job_ids`),
/// filtering by `status_filter`, avoiding duplicate job entries, and sorting newest first.
pub fn group_history_items(
    requests: &[TranscriptionRequest],
    jobs: &[Job],
    status_filter: HistoryStatusFilter,
    hide_empty_requests: bool,
) -> GroupedHistory {
    let job_map: HashMap<&str, &Job> = jobs.iter().map(|j| (j.id.as_str(), j)).collect();
    let mut assigned = HashSet::<String>::new();

    let mut ordered_requests: Vec<&TranscriptionRequest> = requests.iter().collect();
    ordered_requests.sort_by(|a, b| b.created_at.cmp(&a.created_at));

    let mut grouped_requests = Vec::new();
    for req in ordered_requests {
        let mut children = Vec::new();
        let mut seen_in_req = HashSet::<String>::new();

        for job_id in &req.job_ids {
            if let Some(job) = job_map.get(job_id.as_str())
                && seen_in_req.insert(job.id.clone())
            {
                assigned.insert(job.id.clone());
                if status_filter.matches(job.status) {
                    children.push((*job).clone());
                }
            }
        }

        for job in jobs {
            if job.request_id.as_deref() == Some(req.id.as_str())
                && seen_in_req.insert(job.id.clone())
            {
                assigned.insert(job.id.clone());
                if status_filter.matches(job.status) {
                    children.push(job.clone());
                }
            }
        }

        children.sort_by(|a, b| b.created_at.cmp(&a.created_at));

        if !children.is_empty()
            || (!hide_empty_requests && status_filter == HistoryStatusFilter::All)
        {
            grouped_requests.push((req.clone(), children));
        }
    }

    let mut orphans: Vec<Job> = jobs
        .iter()
        .filter(|job| !assigned.contains(&job.id) && status_filter.matches(job.status))
        .cloned()
        .collect();
    orphans.sort_by(|a, b| b.created_at.cmp(&a.created_at));

    GroupedHistory {
        requests: grouped_requests,
        orphans,
    }
}

/// Counts jobs matching each status filter chip.
pub fn count_by_filter(jobs: &[Job]) -> [usize; 4] {
    let mut counts = [0usize; 4];
    for job in jobs {
        counts[0] += 1;
        if HistoryStatusFilter::Complete.matches(job.status) {
            counts[1] += 1;
        } else if HistoryStatusFilter::InProgress.matches(job.status) {
            counts[2] += 1;
        } else if HistoryStatusFilter::ErrorOrCancelled.matches(job.status) {
            counts[3] += 1;
        }
    }
    counts
}

/// Builds a concise UTF-8-safe preview snippet from a job's segments or status message.
pub fn job_preview_snippet(job: &Job, max_chars: usize) -> Option<String> {
    let joined: String = job
        .segments
        .iter()
        .map(|s| s.text.trim())
        .filter(|t| !t.is_empty())
        .collect::<Vec<_>>()
        .join(" ");

    let source = if !joined.is_empty() {
        joined
    } else {
        job.message
            .as_deref()
            .map(str::trim)
            .filter(|m| !m.is_empty())?
            .to_string()
    };

    if source.chars().count() <= max_chars {
        Some(source)
    } else {
        let mut truncated: String = source.chars().take(max_chars.saturating_sub(1)).collect();
        truncated.push('…');
        Some(truncated)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct RenameTarget {
    kind: RenameKind,
    id: String,
}

struct HistoryUiState {
    search_input: Entity<InputState>,
    _search_sub: Subscription,
    last_query: String,
    last_fingerprint: u64,
    search_hits: Option<Vec<Job>>,
    search_error: Option<String>,
    status_filter: HistoryStatusFilter,
    editing: Option<RenameTarget>,
    rename_input: Option<Entity<InputState>>,
    _rename_sub: Option<Subscription>,
    confirm_delete: Option<RenameTarget>,
}

thread_local! {
    static HISTORY_UI: RefCell<HashMap<EntityId, HistoryUiState>> = RefCell::new(HashMap::new());
}

fn snapshot_fingerprint(requests: &[TranscriptionRequest], jobs: &[Job]) -> u64 {
    let mut hasher = DefaultHasher::new();
    requests.len().hash(&mut hasher);
    for req in requests {
        req.id.hash(&mut hasher);
        req.title.hash(&mut hasher);
        req.job_ids.len().hash(&mut hasher);
    }
    jobs.len().hash(&mut hasher);
    for job in jobs {
        job.id.hash(&mut hasher);
        job.display_name.hash(&mut hasher);
        job.request_id.hash(&mut hasher);
        (job.status as u8).hash(&mut hasher);
        job.segments.len().hash(&mut hasher);
    }
    hasher.finish()
}

fn ensure_history_ui(state: &Entity<AppState>, window: &mut Window, cx: &mut Context<VoztraApp>) {
    let key = state.entity_id();
    let needs_init = HISTORY_UI.with(|map| !map.borrow().contains_key(&key));
    if !needs_init {
        return;
    }

    let is_en = state.read(cx).i18n.locale().starts_with("en");
    let placeholder = if is_en {
        "Search transcriptions (full-text FTS5)..."
    } else {
        "Pesquisar transcrições (texto completo FTS5)..."
    };
    let search_input = cx.new(|cx| InputState::new(window, cx).placeholder(placeholder));
    let state_for_sub = state.clone();
    let search_sub = cx.subscribe(
        &search_input,
        move |_view, input, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change | InputEvent::PressEnter { .. }) {
                let query = input.read(cx).value().to_string();
                let trimmed = query.trim().to_string();
                let result = if trimmed.is_empty() {
                    None
                } else {
                    Some(
                        state_for_sub
                            .read(cx)
                            .bridge
                            .search_history(trimmed.clone()),
                    )
                };
                HISTORY_UI.with(|map| {
                    if let Some(ui) = map.borrow_mut().get_mut(&key) {
                        ui.last_query = query;
                        match result {
                            None => {
                                ui.search_hits = None;
                                ui.search_error = None;
                            }
                            Some(Ok(hits)) => {
                                ui.search_hits = Some(hits);
                                ui.search_error = None;
                            }
                            Some(Err(err)) => {
                                ui.search_hits = Some(Vec::new());
                                ui.search_error = Some(err);
                            }
                        }
                    }
                });
                cx.notify();
            }
        },
    );

    let fingerprint = {
        let s = state.read(cx);
        snapshot_fingerprint(&s.snapshot.requests, &s.snapshot.jobs)
    };

    HISTORY_UI.with(|map| {
        map.borrow_mut().insert(
            key,
            HistoryUiState {
                search_input,
                _search_sub: search_sub,
                last_query: String::new(),
                last_fingerprint: fingerprint,
                search_hits: None,
                search_error: None,
                status_filter: HistoryStatusFilter::All,
                editing: None,
                rename_input: None,
                _rename_sub: None,
                confirm_delete: None,
            },
        );
    });
}

fn refresh_search_now(state: &AppState, key: EntityId) {
    let query = HISTORY_UI.with(|map| {
        map.borrow()
            .get(&key)
            .map(|ui| ui.last_query.trim().to_string())
            .unwrap_or_default()
    });
    let fingerprint = snapshot_fingerprint(&state.snapshot.requests, &state.snapshot.jobs);

    let result = if query.is_empty() {
        None
    } else {
        Some(state.bridge.search_history(query))
    };

    HISTORY_UI.with(|map| {
        if let Some(ui) = map.borrow_mut().get_mut(&key) {
            ui.last_fingerprint = fingerprint;
            match result {
                None => {
                    ui.search_hits = None;
                    ui.search_error = None;
                }
                Some(Ok(hits)) => {
                    ui.search_hits = Some(hits);
                    ui.search_error = None;
                }
                Some(Err(err)) => {
                    ui.search_hits = Some(Vec::new());
                    ui.search_error = Some(err);
                }
            }
        }
    });
}

fn start_inline_rename(
    key: EntityId,
    kind: RenameKind,
    id: String,
    initial_value: String,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) {
    let input = cx.new(|cx| {
        let mut st = InputState::new(window, cx);
        st.set_value(initial_value, window, cx);
        st
    });

    let state_sub = state.clone();
    let id_sub = id.clone();
    let sub = cx.subscribe(&input, move |_view, inp, event: &InputEvent, cx| {
        if matches!(event, InputEvent::PressEnter { .. }) {
            let new_title = inp.read(cx).value().trim().to_string();
            if !new_title.is_empty() {
                state_sub.update(cx, |s, cx| {
                    match s.bridge.rename(kind, id_sub.clone(), new_title) {
                        Ok(()) => {
                            s.push_toast(
                                ToastKind::Success,
                                if s.i18n.locale().starts_with("en") {
                                    "Renamed successfully"
                                } else {
                                    "Renomeado com sucesso"
                                },
                            );
                        }
                        Err(err) => {
                            s.push_toast(ToastKind::Error, err);
                        }
                    }
                    refresh_search_now(s, key);
                    cx.notify();
                });
            }
            HISTORY_UI.with(|map| {
                if let Some(ui) = map.borrow_mut().get_mut(&key) {
                    ui.editing = None;
                    ui.rename_input = None;
                    ui._rename_sub = None;
                }
            });
            cx.notify();
        }
    });

    HISTORY_UI.with(|map| {
        if let Some(ui) = map.borrow_mut().get_mut(&key) {
            ui.editing = Some(RenameTarget { kind, id });
            ui.rename_input = Some(input);
            ui._rename_sub = Some(sub);
            ui.confirm_delete = None;
        }
    });
}

/// Renders the History page.
pub fn render_history(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    ensure_history_ui(state, window, cx);
    let key = state.entity_id();

    // Keep FTS5 results fresh if the backend snapshot mutated while a search query is active.
    let (current_fp, need_refresh) = {
        let s = state.read(cx);
        let fp = snapshot_fingerprint(&s.snapshot.requests, &s.snapshot.jobs);
        let need = HISTORY_UI.with(|map| {
            map.borrow()
                .get(&key)
                .is_some_and(|ui| ui.last_fingerprint != fp && !ui.last_query.trim().is_empty())
        });
        (fp, need)
    };
    if need_refresh {
        refresh_search_now(state.read(cx), key);
    } else {
        HISTORY_UI.with(|map| {
            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                ui.last_fingerprint = current_fp;
            }
        });
    }

    let (
        search_input,
        last_query,
        search_hits,
        search_error,
        status_filter,
        editing,
        rename_input,
        confirm_delete,
    ) = HISTORY_UI.with(|map| {
        let ui = map.borrow();
        let entry = ui.get(&key).expect("history UI initialized");
        (
            entry.search_input.clone(),
            entry.last_query.clone(),
            entry.search_hits.clone(),
            entry.search_error.clone(),
            entry.status_filter,
            entry.editing.clone(),
            entry.rename_input.clone(),
            entry.confirm_delete.clone(),
        )
    });

    let (palette, is_en, requests, all_jobs) = {
        let s = state.read(cx);
        (
            s.palette(),
            s.i18n.locale().starts_with("en"),
            s.snapshot.requests.clone(),
            s.snapshot.jobs.clone(),
        )
    };

    let has_query = !last_query.trim().is_empty();
    let base_jobs = match (has_query, search_hits) {
        (true, Some(hits)) => hits,
        _ => all_jobs.clone(),
    };
    let counts = count_by_filter(&base_jobs);
    let grouped = group_history_items(&requests, &base_jobs, status_filter, has_query);

    let toolbar = render_toolbar(
        key,
        &search_input,
        &last_query,
        search_error.as_deref(),
        status_filter,
        counts,
        base_jobs.len(),
        palette,
        is_en,
        cx,
    );

    let mut content = div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(toolbar);

    let total_visible_jobs: usize =
        grouped.requests.iter().map(|(_, j)| j.len()).sum::<usize>() + grouped.orphans.len();

    if grouped.requests.is_empty() && grouped.orphans.is_empty() {
        let is_empty_history = all_jobs.is_empty() && requests.is_empty();
        content = content.child(render_empty_state(
            state,
            key,
            &search_input,
            is_empty_history,
            palette,
            is_en,
            cx,
        ));
        return content;
    }

    if total_visible_jobs == 0 && (has_query || status_filter != HistoryStatusFilter::All) {
        content = content.child(render_empty_state(
            state,
            key,
            &search_input,
            false,
            palette,
            is_en,
            cx,
        ));
        return content;
    }

    for (req, child_jobs) in grouped.requests {
        content = content.child(render_request_group(
            state,
            key,
            req,
            child_jobs,
            editing.as_ref(),
            rename_input.as_ref(),
            confirm_delete.as_ref(),
            palette,
            is_en,
            cx,
        ));
    }

    if !grouped.orphans.is_empty() {
        let show_orphan_heading = !requests.is_empty();
        if show_orphan_heading {
            content = content.child(
                div()
                    .pt(px(4.0))
                    .text_xs()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(if is_en {
                        format!("Individual transcriptions ({})", grouped.orphans.len())
                    } else {
                        format!("Transcrições individuais ({})", grouped.orphans.len())
                    })),
            );
        }

        let mut orphan_stack = div().flex().flex_col().gap(px(12.0)).w_full();
        for job in grouped.orphans {
            orphan_stack = orphan_stack.child(render_job_card(
                state,
                key,
                job,
                editing.as_ref(),
                rename_input.as_ref(),
                confirm_delete.as_ref(),
                palette,
                is_en,
                cx,
            ));
        }
        content = content.child(orphan_stack);
    }

    content
}

#[allow(clippy::too_many_arguments)]
fn render_toolbar(
    key: EntityId,
    search_input: &Entity<InputState>,
    last_query: &str,
    search_error: Option<&str>,
    status_filter: HistoryStatusFilter,
    counts: [usize; 4],
    match_count: usize,
    palette: VoztraTheme,
    is_en: bool,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let has_query = !last_query.trim().is_empty();
    let search_input_clear = search_input.clone();

    let mut chips = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0));

    for (idx, filter) in HistoryStatusFilter::ALL.into_iter().enumerate() {
        let active = filter == status_filter;
        let label = match (filter, is_en) {
            (HistoryStatusFilter::All, false) => "Todos",
            (HistoryStatusFilter::All, true) => "All",
            (HistoryStatusFilter::Complete, false) => "Concluídos",
            (HistoryStatusFilter::Complete, true) => "Completed",
            (HistoryStatusFilter::InProgress, false) => "Em andamento",
            (HistoryStatusFilter::InProgress, true) => "In progress",
            (HistoryStatusFilter::ErrorOrCancelled, false) => "Erro/Cancelado",
            (HistoryStatusFilter::ErrorOrCancelled, true) => "Error/Cancelled",
        };
        let chip_id = ElementId::Name(SharedString::from(format!(
            "history-filter-{}",
            filter.as_str()
        )));

        chips = chips.child(
            div()
                .id(chip_id)
                .cursor_pointer()
                .h(px(32.0))
                .px(px(12.0))
                .rounded_full()
                .bg(if active {
                    palette.primary
                } else {
                    palette.muted
                })
                .text_color(if active {
                    palette.primary_fg
                } else {
                    palette.fg
                })
                .border_1()
                .border_color(if active {
                    palette.primary
                } else {
                    palette.border
                })
                .hover(|st| if active { st } else { st.bg(palette.accent) })
                .flex()
                .flex_row()
                .items_center()
                .gap(px(6.0))
                .text_xs()
                .font_weight(if active {
                    FontWeight::SEMIBOLD
                } else {
                    FontWeight::MEDIUM
                })
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    HISTORY_UI.with(|map| {
                        if let Some(ui) = map.borrow_mut().get_mut(&key) {
                            ui.status_filter = filter;
                        }
                    });
                    cx.notify();
                }))
                .child(SharedString::from(label))
                .child(
                    div()
                        .px(px(6.0))
                        .py(px(1.0))
                        .rounded_full()
                        .bg(if active {
                            palette.primary_fg
                        } else {
                            palette.card
                        })
                        .text_color(if active {
                            palette.primary
                        } else {
                            palette.muted_fg
                        })
                        .text_xs()
                        .child(SharedString::from(counts[idx].to_string())),
                ),
        );
    }

    let mut search_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .w_full()
        .child(
            div()
                .flex_1()
                .min_w(px(240.0))
                .child(Input::new(search_input).cleanable(true)),
        );

    if has_query {
        search_row = search_row
            .child(
                div()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded_full()
                    .bg(palette.secondary)
                    .text_color(palette.secondary_fg)
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .child(SharedString::from(if is_en {
                        format!("{match_count} match(es)")
                    } else {
                        format!("{match_count} resultado(s)")
                    })),
            )
            .child(
                div()
                    .id("history-clear-search")
                    .cursor_pointer()
                    .h(px(34.0))
                    .px(px(12.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(palette.muted)
                    .border_1()
                    .border_color(palette.border)
                    .text_color(palette.fg)
                    .hover(|st| st.bg(palette.accent))
                    .flex()
                    .items_center()
                    .text_xs()
                    .font_weight(FontWeight::MEDIUM)
                    .on_click(cx.listener(move |_view, _ev, window, cx| {
                        search_input_clear.update(cx, |inp, cx| {
                            inp.set_value("", window, cx);
                        });
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.last_query.clear();
                                ui.search_hits = None;
                                ui.search_error = None;
                            }
                        });
                        cx.notify();
                    }))
                    .child(SharedString::from(if is_en { "Clear" } else { "Limpar" })),
            );
    }

    let mut card = page_card(palette).child(search_row).child(chips);

    if let Some(err) = search_error {
        card = card.child(div().text_xs().text_color(palette.destructive).child(
            SharedString::from(format!(
                "{}: {err}",
                if is_en {
                    "Search error"
                } else {
                    "Erro na busca"
                }
            )),
        ));
    }

    card
}

#[allow(clippy::too_many_arguments)]
fn render_request_group(
    state: &Entity<AppState>,
    key: EntityId,
    req: TranscriptionRequest,
    child_jobs: Vec<Job>,
    editing: Option<&RenameTarget>,
    rename_input: Option<&Entity<InputState>>,
    confirm_delete: Option<&RenameTarget>,
    palette: VoztraTheme,
    is_en: bool,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let req_id = req.id.clone();
    let req_title = req.title.clone();
    let is_editing = editing.is_some_and(|t| t.kind == RenameKind::Request && t.id == req_id);
    let is_confirming_delete =
        confirm_delete.is_some_and(|t| t.kind == RenameKind::Request && t.id == req_id);

    let job_count_label = if is_en {
        if child_jobs.len() == 1 {
            "1 audio".to_string()
        } else {
            format!("{} audios", child_jobs.len())
        }
    } else if child_jobs.len() == 1 {
        "1 áudio".to_string()
    } else {
        format!("{} áudios", child_jobs.len())
    };

    let state_rename = state.clone();
    let req_id_rename = req_id.clone();
    let req_title_rename = req_title.clone();

    let header = if is_editing {
        if let Some(inp) = rename_input {
            let inp_save = inp.clone();
            let state_save = state.clone();
            let req_id_save = req_id.clone();
            let save_id = ElementId::Name(SharedString::from(format!("req-save-{req_id}")));
            let cancel_id = ElementId::Name(SharedString::from(format!("req-cancel-{req_id}")));

            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .w_full()
                .child(div().flex_1().min_w(px(200.0)).child(Input::new(inp)))
                .child(action_btn(
                    save_id,
                    if is_en { "Save" } else { "Salvar" },
                    palette.primary,
                    palette.primary_fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        let new_title = inp_save.read(cx).value().trim().to_string();
                        if !new_title.is_empty() {
                            state_save.update(cx, |s, cx| {
                                if let Err(err) = s.bridge.rename(
                                    RenameKind::Request,
                                    req_id_save.clone(),
                                    new_title,
                                ) {
                                    s.push_toast(ToastKind::Error, err);
                                }
                                refresh_search_now(s, key);
                                cx.notify();
                            });
                        }
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.editing = None;
                                ui.rename_input = None;
                                ui._rename_sub = None;
                            }
                        });
                        cx.notify();
                    }),
                ))
                .child(action_btn(
                    cancel_id,
                    if is_en { "Cancel" } else { "Cancelar" },
                    palette.muted,
                    palette.fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.editing = None;
                                ui.rename_input = None;
                                ui._rename_sub = None;
                            }
                        });
                        cx.notify();
                    }),
                ))
        } else {
            div()
        }
    } else {
        let rename_id = ElementId::Name(SharedString::from(format!("req-rename-{req_id}")));
        let mut right_actions = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .gap(px(6.0))
            .child(action_btn(
                rename_id,
                if is_en { "Rename" } else { "Renomear" },
                palette.muted,
                palette.fg,
                cx.listener(move |_view, _ev, window, cx| {
                    start_inline_rename(
                        key,
                        RenameKind::Request,
                        req_id_rename.clone(),
                        req_title_rename.clone(),
                        &state_rename,
                        window,
                        cx,
                    );
                    cx.notify();
                }),
            ));

        if is_confirming_delete {
            let state_del = state.clone();
            let req_id_del = req_id.clone();
            let confirm_id =
                ElementId::Name(SharedString::from(format!("req-del-confirm-{req_id}")));
            let cancel_id = ElementId::Name(SharedString::from(format!("req-del-cancel-{req_id}")));
            right_actions = right_actions
                .child(action_btn(
                    confirm_id,
                    if is_en { "Confirm delete" } else { "Confirmar" },
                    palette.destructive,
                    palette.destructive_fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        state_del.update(cx, |s, cx| {
                            if let Err(err) = s.bridge.delete_request(req_id_del.clone()) {
                                s.push_toast(ToastKind::Error, err);
                            }
                            refresh_search_now(s, key);
                            cx.notify();
                        });
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.confirm_delete = None;
                            }
                        });
                        cx.notify();
                    }),
                ))
                .child(action_btn(
                    cancel_id,
                    if is_en { "Cancel" } else { "Cancelar" },
                    palette.muted,
                    palette.fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.confirm_delete = None;
                            }
                        });
                        cx.notify();
                    }),
                ));
        } else {
            let req_id_ask = req_id.clone();
            let del_id = ElementId::Name(SharedString::from(format!("req-del-{req_id}")));
            right_actions = right_actions.child(action_btn(
                del_id,
                if is_en { "Delete" } else { "Excluir" },
                palette.muted,
                palette.destructive,
                cx.listener(move |_view, _ev, _window, cx| {
                    HISTORY_UI.with(|map| {
                        if let Some(ui) = map.borrow_mut().get_mut(&key) {
                            ui.confirm_delete = Some(RenameTarget {
                                kind: RenameKind::Request,
                                id: req_id_ask.clone(),
                            });
                        }
                    });
                    cx.notify();
                }),
            ));
        }

        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(10.0))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .text_base()
                                    .font_weight(FontWeight::SEMIBOLD)
                                    .text_color(palette.fg)
                                    .child(SharedString::from(req_title)),
                            )
                            .child(
                                div()
                                    .px(px(8.0))
                                    .py(px(2.0))
                                    .rounded_full()
                                    .bg(palette.secondary)
                                    .text_color(palette.secondary_fg)
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(SharedString::from(job_count_label)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(format_timestamp(&req.created_at))),
                    ),
            )
            .child(right_actions)
    };

    let mut children_col = div().flex().flex_col().gap(px(10.0)).w_full();
    for job in child_jobs {
        children_col = children_col.child(render_job_card(
            state,
            key,
            job,
            editing,
            rename_input,
            confirm_delete,
            palette,
            is_en,
            cx,
        ));
    }

    div()
        .w_full()
        .p(px(16.0))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.card)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(12.0))
        .child(header)
        .child(children_col)
}

#[allow(clippy::too_many_arguments)]
fn render_job_card(
    state: &Entity<AppState>,
    key: EntityId,
    job: Job,
    editing: Option<&RenameTarget>,
    rename_input: Option<&Entity<InputState>>,
    confirm_delete: Option<&RenameTarget>,
    palette: VoztraTheme,
    is_en: bool,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let job_id = job.id.clone();
    let title = job
        .display_name
        .clone()
        .filter(|n| !n.trim().is_empty())
        .unwrap_or_else(|| job.file.name.clone());
    let is_editing = editing.is_some_and(|t| t.kind == RenameKind::Job && t.id == job_id);
    let is_confirming_delete =
        confirm_delete.is_some_and(|t| t.kind == RenameKind::Job && t.id == job_id);

    let (status_label, status_bg, status_fg) = job_status_badge(job.status, palette, is_en);
    let engine_tag = format_engine_tag(&job, is_en);
    let seg_count = job.segments.len();
    let seg_label = if is_en {
        if seg_count == 1 {
            "1 segment".to_string()
        } else {
            format!("{seg_count} segments")
        }
    } else if seg_count == 1 {
        "1 segmento".to_string()
    } else {
        format!("{seg_count} segmentos")
    };
    let preview = job_preview_snippet(&job, 220);

    let title_row = if is_editing {
        if let Some(inp) = rename_input {
            let inp_save = inp.clone();
            let state_save = state.clone();
            let job_id_save = job_id.clone();
            let save_id = ElementId::Name(SharedString::from(format!("job-save-{job_id}")));
            let cancel_id = ElementId::Name(SharedString::from(format!("job-cancel-{job_id}")));
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(8.0))
                .w_full()
                .child(div().flex_1().min_w(px(200.0)).child(Input::new(inp)))
                .child(action_btn(
                    save_id,
                    if is_en { "Save" } else { "Salvar" },
                    palette.primary,
                    palette.primary_fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        let new_title = inp_save.read(cx).value().trim().to_string();
                        if !new_title.is_empty() {
                            state_save.update(cx, |s, cx| {
                                if let Err(err) =
                                    s.bridge
                                        .rename(RenameKind::Job, job_id_save.clone(), new_title)
                                {
                                    s.push_toast(ToastKind::Error, err);
                                }
                                refresh_search_now(s, key);
                                cx.notify();
                            });
                        }
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.editing = None;
                                ui.rename_input = None;
                                ui._rename_sub = None;
                            }
                        });
                        cx.notify();
                    }),
                ))
                .child(action_btn(
                    cancel_id,
                    if is_en { "Cancel" } else { "Cancelar" },
                    palette.muted,
                    palette.fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        HISTORY_UI.with(|map| {
                            if let Some(ui) = map.borrow_mut().get_mut(&key) {
                                ui.editing = None;
                                ui.rename_input = None;
                                ui._rename_sub = None;
                            }
                        });
                        cx.notify();
                    }),
                ))
        } else {
            div()
        }
    } else {
        let mut head = div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_center()
            .justify_between()
            .gap(px(8.0))
            .w_full()
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(8.0))
                    .child(
                        div()
                            .text_sm()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.fg)
                            .child(SharedString::from(title.clone())),
                    )
                    .child(
                        div()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded_full()
                            .bg(status_bg)
                            .text_color(status_fg)
                            .text_xs()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(status_label)),
                    ),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(format_timestamp(&job.created_at))),
            );
        if job.microphone {
            head = head.child(
                div()
                    .px(px(7.0))
                    .py(px(2.0))
                    .rounded_full()
                    .bg(palette.accent)
                    .text_color(palette.accent_fg)
                    .text_xs()
                    .child(SharedString::from(if is_en { "Mic" } else { "Microfone" })),
            );
        }
        head
    };

    let meta_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded_full()
                .bg(palette.secondary)
                .text_color(palette.secondary_fg)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .child(SharedString::from(engine_tag)),
        )
        .child(
            div()
                .px(px(8.0))
                .py(px(2.0))
                .rounded_full()
                .bg(palette.muted)
                .text_color(palette.muted_fg)
                .text_xs()
                .child(SharedString::from(seg_label)),
        );

    let state_open = state.clone();
    let job_id_open = job_id.clone();
    let state_rename = state.clone();
    let job_id_rename = job_id.clone();
    let title_rename = title;

    let mut actions_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(8.0))
        .pt(px(4.0))
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .gap(px(6.0))
                .child(action_btn(
                    ElementId::Name(SharedString::from(format!("job-open-{job_id}"))),
                    if is_en {
                        "Open in Transcription"
                    } else {
                        "Abrir na Transcrição"
                    },
                    palette.primary,
                    palette.primary_fg,
                    cx.listener(move |_view, _ev, _window, cx| {
                        state_open.update(cx, |s, cx| {
                            s.selected_job_id = Some(job_id_open.clone());
                            s.set_page(PageId::Transcription);
                            cx.notify();
                        });
                    }),
                ))
                .child(action_btn(
                    ElementId::Name(SharedString::from(format!("job-rename-{job_id}"))),
                    if is_en { "Rename" } else { "Renomear" },
                    palette.muted,
                    palette.fg,
                    cx.listener(move |_view, _ev, window, cx| {
                        start_inline_rename(
                            key,
                            RenameKind::Job,
                            job_id_rename.clone(),
                            title_rename.clone(),
                            &state_rename,
                            window,
                            cx,
                        );
                        cx.notify();
                    }),
                )),
        );

    let mut right_tools = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(4.0));

    for format in ExportFormat::ALL {
        let state_exp = state.clone();
        let job_id_exp = job_id.clone();
        let segments_exp = job.segments.clone();
        let exp_id = ElementId::Name(SharedString::from(format!(
            "job-export-{job_id}-{}",
            format.extension()
        )));
        right_tools = right_tools.child(action_btn(
            exp_id,
            format.label(),
            palette.secondary,
            palette.secondary_fg,
            cx.listener(move |_view, _ev, _window, cx| {
                state_exp.update(cx, |s, cx| {
                    let _ = s.export_job(&job_id_exp, format, segments_exp.clone());
                    cx.notify();
                });
            }),
        ));
    }

    if is_confirming_delete {
        let state_del = state.clone();
        let job_id_del = job_id.clone();
        right_tools = right_tools
            .child(action_btn(
                ElementId::Name(SharedString::from(format!("job-del-confirm-{job_id}"))),
                if is_en { "Confirm" } else { "Confirmar" },
                palette.destructive,
                palette.destructive_fg,
                cx.listener(move |_view, _ev, _window, cx| {
                    state_del.update(cx, |s, cx| {
                        match s.bridge.delete_job(job_id_del.clone()) {
                            Ok(()) => {
                                if s.selected_job_id.as_deref() == Some(job_id_del.as_str()) {
                                    s.selected_job_id = None;
                                }
                                s.drafts.remove(&job_id_del);
                            }
                            Err(err) => {
                                s.push_toast(ToastKind::Error, err);
                            }
                        }
                        refresh_search_now(s, key);
                        cx.notify();
                    });
                    HISTORY_UI.with(|map| {
                        if let Some(ui) = map.borrow_mut().get_mut(&key) {
                            ui.confirm_delete = None;
                        }
                    });
                    cx.notify();
                }),
            ))
            .child(action_btn(
                ElementId::Name(SharedString::from(format!("job-del-cancel-{job_id}"))),
                if is_en { "Cancel" } else { "Cancelar" },
                palette.muted,
                palette.fg,
                cx.listener(move |_view, _ev, _window, cx| {
                    HISTORY_UI.with(|map| {
                        if let Some(ui) = map.borrow_mut().get_mut(&key) {
                            ui.confirm_delete = None;
                        }
                    });
                    cx.notify();
                }),
            ));
    } else {
        let job_id_ask = job_id.clone();
        right_tools = right_tools.child(action_btn(
            ElementId::Name(SharedString::from(format!("job-del-{job_id}"))),
            if is_en { "Delete" } else { "Excluir" },
            palette.muted,
            palette.destructive,
            cx.listener(move |_view, _ev, _window, cx| {
                HISTORY_UI.with(|map| {
                    if let Some(ui) = map.borrow_mut().get_mut(&key) {
                        ui.confirm_delete = Some(RenameTarget {
                            kind: RenameKind::Job,
                            id: job_id_ask.clone(),
                        });
                    }
                });
                cx.notify();
            }),
        ));
    }

    actions_row = actions_row.child(right_tools);

    let mut card = div()
        .id(ElementId::Name(SharedString::from(format!(
            "history-job-{job_id}"
        ))))
        .w_full()
        .p(px(14.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.bg)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(title_row)
        .child(meta_row);

    if let Some(snippet) = preview {
        card = card.child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(snippet)),
        );
    }

    card.child(actions_row)
}

fn render_empty_state(
    state: &Entity<AppState>,
    key: EntityId,
    search_input: &Entity<InputState>,
    no_history_at_all: bool,
    palette: VoztraTheme,
    is_en: bool,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let title = if no_history_at_all {
        if is_en {
            "No transcriptions yet"
        } else {
            "Nenhuma transcrição ainda"
        }
    } else if is_en {
        "No matching transcriptions"
    } else {
        "Nenhuma transcrição encontrada"
    };

    let body = if no_history_at_all {
        if is_en {
            "Import audio files or record from your microphone to build your searchable local history."
        } else {
            "Importe arquivos de áudio ou grave pelo microfone para começar seu histórico pesquisável."
        }
    } else if is_en {
        "Try another search query or reset the active status filter."
    } else {
        "Tente outro termo de busca ou limpe o filtro de status ativo."
    };

    let state_go = state.clone();
    let search_input_reset = search_input.clone();

    let action = if no_history_at_all {
        action_btn(
            ElementId::Name(SharedString::from("history-empty-start")),
            if is_en {
                "New transcription"
            } else {
                "Nova transcrição"
            },
            palette.primary,
            palette.primary_fg,
            cx.listener(move |_view, _ev, _window, cx| {
                state_go.update(cx, |s, cx| {
                    s.set_page(PageId::Transcription);
                    cx.notify();
                });
            }),
        )
        .into_any_element()
    } else {
        action_btn(
            ElementId::Name(SharedString::from("history-empty-reset")),
            if is_en {
                "Clear search & filters"
            } else {
                "Limpar busca e filtros"
            },
            palette.secondary,
            palette.secondary_fg,
            cx.listener(move |_view, _ev, window, cx| {
                search_input_reset.update(cx, |inp, cx| {
                    inp.set_value("", window, cx);
                });
                HISTORY_UI.with(|map| {
                    if let Some(ui) = map.borrow_mut().get_mut(&key) {
                        ui.last_query.clear();
                        ui.search_hits = None;
                        ui.search_error = None;
                        ui.status_filter = HistoryStatusFilter::All;
                    }
                });
                cx.notify();
            }),
        )
        .into_any_element()
    };

    page_card(palette)
        .items_center()
        .py(px(36.0))
        .child(
            div()
                .text_base()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.fg)
                .child(SharedString::from(title)),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.muted_fg)
                .child(SharedString::from(body)),
        )
        .child(div().pt(px(6.0)).child(action))
}

fn action_btn(
    id: ElementId,
    label: impl Into<SharedString>,
    bg: gpui::Hsla,
    fg: gpui::Hsla,
    on_click: impl Fn(&gpui::ClickEvent, &mut Window, &mut gpui::App) + 'static,
) -> impl IntoElement {
    div()
        .id(id)
        .cursor_pointer()
        .h(px(28.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(bg)
        .text_color(fg)
        .hover(|st| st.opacity(0.9))
        .flex()
        .items_center()
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .on_click(on_click)
        .child(label.into())
}

fn job_status_badge(
    status: JobStatus,
    palette: VoztraTheme,
    is_en: bool,
) -> (&'static str, gpui::Hsla, gpui::Hsla) {
    match status {
        JobStatus::Queued => (
            if is_en { "Queued" } else { "Na fila" },
            palette.muted,
            palette.muted_fg,
        ),
        JobStatus::Running => (
            if is_en {
                "Transcribing"
            } else {
                "Transcrevendo"
            },
            palette.accent,
            palette.primary,
        ),
        JobStatus::Complete => (
            if is_en { "Complete" } else { "Concluído" },
            palette.secondary,
            palette.success,
        ),
        JobStatus::Cancelled => (
            if is_en { "Cancelled" } else { "Cancelado" },
            palette.muted,
            palette.muted_fg,
        ),
        JobStatus::Error => (
            if is_en { "Error" } else { "Erro" },
            palette.muted,
            palette.destructive,
        ),
        JobStatus::Interrupted => (
            if is_en { "Interrupted" } else { "Interrompido" },
            palette.muted,
            palette.warning,
        ),
    }
}

fn format_engine_tag(job: &Job, is_en: bool) -> String {
    if let Some(engine) = &job.engine {
        let model = engine.model.trim();
        if model.is_empty() {
            engine.name.clone()
        } else {
            format!("{} · {model}", engine.name)
        }
    } else {
        let quant = job
            .options
            .quantization
            .map(|q| q.label().to_string())
            .unwrap_or_else(|| job.options.compute_type.to_uppercase());
        let prefix = if is_en {
            "Local Whisper"
        } else {
            "Whisper local"
        };
        format!("{prefix} · {} · {quant}", job.options.model)
    }
}

fn format_timestamp(raw: &str) -> String {
    if raw.len() >= 16 && raw.is_char_boundary(16) && raw.contains('T') {
        raw[..16].replace('T', " ")
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use voztra_protocol::{AudioFile, ModelId, ModelQuantization, Options, Segment};

    fn make_job(id: &str, req_id: Option<&str>, status: JobStatus, created_at: &str) -> Job {
        Job {
            id: id.to_string(),
            request_id: req_id.map(str::to_string),
            display_name: Some(format!("{id}.wav")),
            engine: None,
            usage: None,
            microphone: false,
            file: AudioFile {
                id: format!("f-{id}"),
                name: format!("{id}.wav"),
                path: format!("/tmp/{id}.wav"),
            },
            options: Options {
                model: ModelId::Small,
                quantization: Some(ModelQuantization::Q8_0),
                ..Options::default()
            },
            segments: vec![Segment {
                timing: None,
                start: 0.0,
                end: 2.0,
                text: format!("Texto do job {id}"),
                words: Vec::new(),
            }],
            status,
            created_at: created_at.to_string(),
            message: None,
            post_process_mode: None,
            post_processed_text: None,
        }
    }

    #[test]
    fn groups_requests_with_children_and_orphans_without_duplicates() {
        let requests = vec![
            TranscriptionRequest {
                id: "req-1".into(),
                title: "Reunião antiga".into(),
                created_at: "2026-12-18T10:00:00Z".into(),
                job_ids: vec!["j1".into()],
            },
            TranscriptionRequest {
                id: "req-2".into(),
                title: "Podcast novo".into(),
                created_at: "2026-12-19T12:00:00Z".into(),
                job_ids: vec!["j2".into(), "j3".into()],
            },
        ];
        let jobs = vec![
            make_job(
                "j1",
                Some("req-1"),
                JobStatus::Complete,
                "2026-12-18T10:01:00Z",
            ),
            make_job(
                "j2",
                Some("req-2"),
                JobStatus::Running,
                "2026-12-19T12:01:00Z",
            ),
            make_job("j3", None, JobStatus::Error, "2026-12-19T12:02:00Z"),
            make_job("orphan", None, JobStatus::Cancelled, "2026-12-19T13:00:00Z"),
        ];

        let grouped = group_history_items(&requests, &jobs, HistoryStatusFilter::All, false);
        assert_eq!(grouped.requests.len(), 2);
        // Newest request first.
        assert_eq!(grouped.requests[0].0.id, "req-2");
        assert_eq!(grouped.requests[0].1.len(), 2);
        assert_eq!(grouped.requests[0].1[0].id, "j3");
        assert_eq!(grouped.requests[0].1[1].id, "j2");
        assert_eq!(grouped.requests[1].0.id, "req-1");
        assert_eq!(grouped.requests[1].1.len(), 1);
        assert_eq!(grouped.orphans.len(), 1);
        assert_eq!(grouped.orphans[0].id, "orphan");

        // Status filter hides empty requests.
        let errs = group_history_items(
            &requests,
            &jobs,
            HistoryStatusFilter::ErrorOrCancelled,
            false,
        );
        assert_eq!(errs.requests.len(), 1);
        assert_eq!(errs.requests[0].0.id, "req-2");
        assert_eq!(errs.requests[0].1.len(), 1);
        assert_eq!(errs.requests[0].1[0].id, "j3");
        assert_eq!(errs.orphans.len(), 1);
        assert_eq!(errs.orphans[0].id, "orphan");
    }

    #[test]
    fn counts_and_filters_match_every_status() {
        let jobs = vec![
            make_job("a", None, JobStatus::Complete, ""),
            make_job("b", None, JobStatus::Running, ""),
            make_job("c", None, JobStatus::Queued, ""),
            make_job("d", None, JobStatus::Error, ""),
            make_job("e", None, JobStatus::Cancelled, ""),
            make_job("f", None, JobStatus::Interrupted, ""),
        ];
        assert_eq!(count_by_filter(&jobs), [6, 1, 2, 3]);
    }

    #[test]
    fn preview_snippet_truncates_utf8_safely() {
        let mut job = make_job("utf8", None, JobStatus::Complete, "");
        job.segments[0].text = "áéíóú çãõ ".repeat(10);
        let snippet = job_preview_snippet(&job, 25).unwrap();
        assert!(snippet.ends_with('…'));
        assert!(snippet.chars().count() <= 25);
    }

    #[test]
    fn formats_engine_tag_for_local_and_remote() {
        let local = make_job("l", None, JobStatus::Complete, "");
        assert_eq!(
            format_engine_tag(&local, false),
            "Whisper local · small · Q8_0"
        );
        assert_eq!(
            format_engine_tag(&local, true),
            "Local Whisper · small · Q8_0"
        );
    }
}
