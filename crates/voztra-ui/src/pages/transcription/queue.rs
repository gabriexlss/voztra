//! File Queue & Dropzone Card, active batch jobs list, and honest monotonic Progress Card.

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px, relative,
};
use voztra_protocol::JobStatus;

use crate::pages::page_card;
use crate::pages::transcription::{
    ProgressView, TranscriptionGlobal, format_elapsed, format_speed, format_timestamp,
    job_status_colors, job_status_key, job_title, latest_batch_jobs, start_disabled_reason,
    status_pill, tr, update_monotonic_percent,
};
use crate::shell::VoztraApp;
use crate::state::{AppState, ToastKind};
use crate::theme::layout;

/// Renders the File Queue & Dropzone Card plus the latest request / active batch jobs.
pub(super) fn render_queue_card(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let (
        palette,
        pending,
        selected_job_id,
        disabled_reason,
        any_running,
        title,
        select_label,
        drop_hint,
        empty_hint,
        clear_label,
        start_label,
        cancel_label,
        mic_badge,
        batch_header,
        batch_jobs_owned,
    ) = {
        let s = state.read(cx);
        let batch_heading_fallback = tr(
            &s.i18n,
            "transcription.recent_jobs",
            "Lote atual / recentes",
            "Current batch / recent",
        );
        let (batch_title, batch_jobs) = latest_batch_jobs(&s.snapshot, 6);
        let batch_jobs_owned: Vec<_> = batch_jobs
            .into_iter()
            .map(|j| (j.clone(), s.t(job_status_key(j.status)).to_string()))
            .collect();
        let batch_header = batch_title
            .map(str::to_string)
            .unwrap_or(batch_heading_fallback);
        (
            s.palette(),
            s.pending_files.clone(),
            s.selected_job_id.clone(),
            start_disabled_reason(s),
            s.snapshot
                .jobs
                .iter()
                .any(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued))
                || s.mic_recording,
            tr(
                &s.i18n,
                "transcription.queue_title",
                "Fila de áudio",
                "Audio queue",
            ),
            tr(
                &s.i18n,
                "transcription.select_audios",
                "Selecionar áudios",
                "Select audio files",
            ),
            s.t("shell.drop_audio").to_string(),
            s.t("shell.no_audio").to_string(),
            tr(&s.i18n, "transcription.clear_queue", "Limpar", "Clear"),
            tr(
                &s.i18n,
                "transcription.start",
                "Iniciar transcrição",
                "Start transcription",
            ),
            s.t("common.cancel").to_string(),
            tr(&s.i18n, "transcription.mic_badge", "Mic", "Mic"),
            batch_header,
            batch_jobs_owned,
        )
    };
    let can_start = disabled_reason.is_none();

    let state_select = state.clone();
    let state_clear = state.clone();
    let state_start = state.clone();
    let state_cancel = state.clone();

    let mut header_actions = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0));
    header_actions = header_actions.child(
        div()
            .id("transcribe-select-files")
            .cursor_pointer()
            .h(px(34.0))
            .px(px(12.0))
            .rounded(px(layout::RADIUS_PX))
            .bg(palette.secondary)
            .border_1()
            .border_color(palette.border)
            .text_xs()
            .font_weight(FontWeight::MEDIUM)
            .text_color(palette.secondary_fg)
            .flex()
            .items_center()
            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                let res = state_select.read(cx).bridge.select_files();
                state_select.update(cx, |s, cx| {
                    match res {
                        Ok(files) => {
                            let mut added = 0usize;
                            for f in files {
                                if !s
                                    .pending_files
                                    .iter()
                                    .any(|existing| existing.path == f.path)
                                {
                                    s.pending_files.push(f);
                                    added += 1;
                                }
                            }
                            if added > 0 {
                                s.push_toast(
                                    ToastKind::Success,
                                    format!("{added} audio file(s) added"),
                                );
                            }
                        }
                        Err(err) => {
                            s.error = Some(err.clone());
                            s.push_toast(ToastKind::Error, err);
                        }
                    }
                    cx.notify();
                });
            }))
            .child(SharedString::from(select_label)),
    );

    if !pending.is_empty() {
        header_actions = header_actions.child(
            div()
                .id("transcribe-clear-queue")
                .cursor_pointer()
                .h(px(34.0))
                .px(px(10.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.border)
                .text_xs()
                .text_color(palette.muted_fg)
                .flex()
                .items_center()
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_clear.update(cx, |s, cx| {
                        s.pending_files.clear();
                        cx.notify();
                    });
                }))
                .child(SharedString::from(clear_label)),
        );
    }

    let mut queue_list = div()
        .w_full()
        .p(px(12.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.muted)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(6.0));

    if pending.is_empty() {
        queue_list = queue_list
            .items_center()
            .py(px(18.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.fg)
                    .child(SharedString::from(drop_hint)),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(empty_hint)),
            );
    } else {
        for file in pending {
            let state_rm = state.clone();
            let file_id = file.id.clone();
            let rm_id = ElementId::Name(SharedString::from(format!("transcribe-rm-{}", file.id)));
            queue_list = queue_list.child(
                div()
                    .w_full()
                    .px(px(10.0))
                    .py(px(7.0))
                    .rounded(px(8.0))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.border)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .flex()
                            .flex_col()
                            .gap(px(2.0))
                            .child(
                                div()
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.fg)
                                    .child(SharedString::from(file.name)),
                            )
                            .child(
                                div()
                                    .text_xs()
                                    .text_color(palette.muted_fg)
                                    .child(SharedString::from(file.path)),
                            ),
                    )
                    .child(
                        div()
                            .id(rm_id)
                            .cursor_pointer()
                            .size(px(26.0))
                            .rounded(px(6.0))
                            .bg(palette.muted)
                            .flex()
                            .items_center()
                            .justify_center()
                            .text_xs()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.muted_fg)
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                state_rm.update(cx, |s, cx| {
                                    s.pending_files.retain(|f| f.id != file_id);
                                    cx.notify();
                                });
                            }))
                            .child("✕"),
                    ),
            );
        }
    }

    let mut primary_btn = div()
        .id("transcribe-start-btn")
        .h(px(38.0))
        .px(px(18.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(palette.primary)
        .text_color(palette.primary_fg)
        .text_sm()
        .font_weight(FontWeight::SEMIBOLD)
        .flex()
        .items_center()
        .justify_center()
        .child(SharedString::from(start_label));

    if can_start {
        primary_btn =
            primary_btn
                .cursor_pointer()
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    let (file_ids, opts) = {
                        let s = state_start.read(cx);
                        if start_disabled_reason(s).is_some() {
                            return;
                        }
                        let ids: Vec<String> =
                            s.pending_files.iter().map(|f| f.id.clone()).collect();
                        (ids, s.options.clone())
                    };
                    let res = state_start.read(cx).bridge.start_request(file_ids, opts);
                    state_start.update(cx, |s, cx| {
                        match res {
                            Ok(()) => {
                                s.pending_files.clear();
                                let msg = tr(
                                    &s.i18n,
                                    "transcription.started_toast",
                                    "Transcrição iniciada.",
                                    "Transcription started.",
                                );
                                s.push_toast(ToastKind::Success, msg);
                            }
                            Err(err) => {
                                s.error = Some(err.clone());
                                s.push_toast(ToastKind::Error, err);
                            }
                        }
                        cx.notify();
                    });
                }));
    } else {
        primary_btn = primary_btn.opacity(0.5);
    }

    let mut action_bar = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .justify_between()
        .gap(px(10.0))
        .child(
            div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .child(primary_btn)
                .child(if any_running {
                    div()
                        .id("transcribe-cancel-btn")
                        .cursor_pointer()
                        .h(px(38.0))
                        .px(px(14.0))
                        .rounded(px(layout::RADIUS_PX))
                        .bg(palette.muted)
                        .border_1()
                        .border_color(palette.destructive)
                        .text_sm()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.destructive)
                        .flex()
                        .items_center()
                        .on_click(cx.listener(move |_view, _ev, _window, cx| {
                            let res = state_cancel.read(cx).bridge.cancel();
                            state_cancel.update(cx, |s, cx| {
                                s.mic_recording = false;
                                s.mic_starting = false;
                                if let Err(err) = res {
                                    s.error = Some(err.clone());
                                    s.push_toast(ToastKind::Error, err);
                                }
                                cx.notify();
                            });
                            cx.global_mut::<TranscriptionGlobal>().active_mic_job_id = None;
                        }))
                        .child(SharedString::from(cancel_label))
                        .into_any_element()
                } else {
                    div().into_any_element()
                }),
        );

    if let Some(reason) = disabled_reason {
        action_bar = action_bar.child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(reason)),
        );
    }

    let mut card = page_card(palette)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_base()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child(SharedString::from(title)),
                )
                .child(header_actions),
        )
        .child(queue_list)
        .child(action_bar);

    if !batch_jobs_owned.is_empty() {
        let mut list = div().flex().flex_col().gap(px(6.0)).w_full();
        for (job, badge_label) in batch_jobs_owned {
            let is_selected = selected_job_id.as_deref() == Some(job.id.as_str());
            let (badge_bg, badge_fg) = job_status_colors(job.status, palette);
            let row_id = ElementId::Name(SharedString::from(format!("transcribe-job-{}", job.id)));
            let jid = job.id.clone();
            let state_pick = state.clone();

            let mut left = div()
                .flex()
                .flex_row()
                .items_center()
                .gap(px(8.0))
                .min_w_0()
                .flex_1()
                .child(
                    div()
                        .text_sm()
                        .font_weight(if is_selected {
                            FontWeight::SEMIBOLD
                        } else {
                            FontWeight::MEDIUM
                        })
                        .text_color(if is_selected {
                            palette.accent_fg
                        } else {
                            palette.fg
                        })
                        .child(SharedString::from(job_title(&job))),
                );
            if job.microphone {
                left = left.child(status_pill(
                    mic_badge.clone(),
                    palette.secondary,
                    palette.secondary_fg,
                ));
            }

            list = list.child(
                div()
                    .id(row_id)
                    .cursor_pointer()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(if is_selected {
                        palette.accent
                    } else {
                        palette.muted
                    })
                    .border_1()
                    .border_color(if is_selected {
                        palette.primary
                    } else {
                        palette.border
                    })
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                        state_pick.update(cx, |s, cx| {
                            s.selected_job_id = Some(jid.clone());
                            cx.notify();
                        });
                    }))
                    .child(left)
                    .child(status_pill(badge_label, badge_bg, badge_fg)),
            );
        }

        card = card.child(
            div()
                .w_full()
                .pt(px(10.0))
                .border_t_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.muted_fg)
                        .child(SharedString::from(batch_header)),
                )
                .child(list),
        );
    }

    card
}

/// Renders the Progress Card while a job or backend operation is active.
///
/// Strictly avoids faking a percentage when backend progress is unavailable or in Live mode.
pub(super) fn render_progress_card(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let (palette, progress) = {
        let s = state.read(cx);
        let g = cx.global::<TranscriptionGlobal>();
        let pv = compute_progress_view(s, g);
        (s.palette(), pv)
    };

    // Keep monotonic percent watermark updated for the active job when present.
    if let Some(active_id) = state
        .read(cx)
        .snapshot
        .jobs
        .iter()
        .find(|j| matches!(j.status, JobStatus::Running))
        .map(|j| j.id.clone())
    {
        let g = cx.global_mut::<TranscriptionGlobal>();
        let prev = g.max_percent_by_job.get(&active_id).copied();
        if let Some(pct) = update_monotonic_percent(prev, progress.percent) {
            g.max_percent_by_job.insert(active_id, pct);
        }
    }

    let s = state.read(cx);
    let card_title = tr(
        &s.i18n,
        "transcription.progress_title",
        "Progresso",
        "Progress",
    );

    let bar = if let Some(pct) = progress.percent {
        let ratio = (pct as f32 / 100.0).clamp(0.0, 1.0);
        div()
            .w_full()
            .h(px(8.0))
            .rounded_full()
            .bg(palette.free_usage)
            .overflow_hidden()
            .child(
                div()
                    .h_full()
                    .w(relative(ratio))
                    .rounded_full()
                    .bg(palette.primary),
            )
    } else {
        // Honest indeterminate bar: neutral full track with muted centered pulse stripe (no fake %).
        div()
            .w_full()
            .h(px(8.0))
            .rounded_full()
            .bg(palette.free_usage)
            .overflow_hidden()
            .flex()
            .flex_row()
            .justify_center()
            .child(
                div()
                    .h_full()
                    .w(relative(0.28))
                    .rounded_full()
                    .bg(palette.primary.opacity(0.6)),
            )
    };

    let mut clean_parts: Vec<String> = Vec::new();
    if let Some(pct) = progress.percent {
        clean_parts.push(format!("{:.0}%", pct.clamp(0.0, 100.0)));
    } else if progress.indeterminate {
        clean_parts.push(tr(
            &s.i18n,
            "transcription.progress_live_no_pct",
            "Processando...",
            "Processing...",
        ));
    }
    if let Some(elapsed) = progress.elapsed_secs {
        clean_parts.push(format_elapsed(elapsed));
    }
    if let Some(proc_s) = progress.processed_secs {
        if let Some(dur_s) = progress.duration_secs {
            clean_parts.push(format!(
                "{} / {}",
                format_timestamp(proc_s),
                format_timestamp(dur_s)
            ));
        } else {
            clean_parts.push(format_timestamp(proc_s));
        }
    }
    if let Some(speed) = progress.speed {
        clean_parts.push(format_speed(speed));
    }
    if let Some(eta) = progress.eta_secs {
        clean_parts.push(s.t_args("status.eta", &[("eta", &format!("{:.0}", eta))]));
    }

    page_card(palette)
        .child(
            div()
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_sm()
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(palette.fg)
                        .child(SharedString::from(card_title)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted_fg)
                        .child(SharedString::from(clean_parts.join(" · "))),
                ),
        )
        .child(bar)
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(progress.stage)),
        )
}

fn compute_progress_view(state: &AppState, g: &TranscriptionGlobal) -> ProgressView {
    let active_job = state
        .snapshot
        .active_job_id
        .as_deref()
        .and_then(|id| state.snapshot.jobs.iter().find(|j| j.id == id))
        .filter(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued))
        .or_else(|| {
            state
                .snapshot
                .jobs
                .iter()
                .find(|j| matches!(j.status, JobStatus::Running | JobStatus::Queued))
        });

    if let Some(job) = active_job {
        let elapsed_secs = g
            .job_started_at
            .get(&job.id)
            .map(|t| t.elapsed().as_secs_f64());
        let processed_secs = job.segments.last().map(|seg| seg.end);
        // Voztra's `AppState` Snapshot doesn't yet carry numeric `percent`, `speed`, or `eta`
        // (forwarded in Stage B bridge integration), so we never fabricate a %.
        let raw_percent = if job.microphone {
            None
        } else {
            g.max_percent_by_job.get(&job.id).copied()
        };
        let stage = job
            .message
            .clone()
            .filter(|m| !m.trim().is_empty())
            .unwrap_or_else(|| {
                if job.microphone {
                    tr(
                        &state.i18n,
                        "transcription.stage_mic",
                        "Gravando e transcrevendo áudio do microfone...",
                        "Recording and transcribing microphone audio...",
                    )
                } else {
                    state.t(job_status_key(job.status)).to_string()
                }
            });

        return ProgressView {
            percent: raw_percent,
            stage,
            elapsed_secs,
            processed_secs,
            duration_secs: None,
            speed: None,
            eta_secs: None,
            indeterminate: raw_percent.is_none(),
        };
    }

    if let Some(op) = state.snapshot.operation.as_deref() {
        let elapsed_secs = g
            .operation_started_at
            .as_ref()
            .filter(|(name, _)| name == op)
            .map(|(_, t)| t.elapsed().as_secs_f64());
        let stage = match op {
            "load" => state.t("status.model_loading").to_string(),
            "unload" => state.t("status.model_unloading").to_string(),
            "download" => tr(
                &state.i18n,
                "transcription.stage_download",
                "Baixando modelo...",
                "Downloading model...",
            ),
            "benchmark" => tr(
                &state.i18n,
                "transcription.stage_benchmark",
                "Executando benchmark...",
                "Running benchmark...",
            ),
            other => other.to_string(),
        };
        return ProgressView {
            percent: None,
            stage,
            elapsed_secs,
            processed_secs: None,
            duration_secs: None,
            speed: None,
            eta_secs: None,
            indeterminate: true,
        };
    }

    ProgressView {
        percent: None,
        stage: tr(
            &state.i18n,
            "transcription.stage_mic",
            "Gravando e transcrevendo áudio do microfone...",
            "Recording and transcribing microphone audio...",
        ),
        elapsed_secs: None,
        processed_secs: None,
        duration_secs: None,
        speed: None,
        eta_secs: None,
        indeterminate: true,
    }
}
