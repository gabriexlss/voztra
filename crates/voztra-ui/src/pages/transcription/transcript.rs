//! Transcript Panel with Export (TXT/SRT/VTT/JSON), clipboard Copy All,
//! unsaved draft preservation banner, and v1.5-safe draft editing via `gpui-component` Textarea.

use gpui::{
    AppContext as _, ClipboardItem, Context, ElementId, Entity, FontWeight, InteractiveElement,
    IntoElement, ParentElement, SharedString, StatefulInteractiveElement, Styled, Subscription,
    Window, div, px,
};
use gpui_component::input::{InputEvent, Textarea, TextareaState};
use voztra_protocol::JobStatus;

use crate::bridge::ExportFormat;
use crate::pages::page_card;
use crate::pages::transcription::{
    TranscriptionGlobal, format_timestamp, job_engine_badge, job_status_colors, job_status_key,
    job_title, join_segment_text, segments_for_export, status_pill, tr,
};
use crate::shell::VoztraApp;
use crate::state::{AppState, ToastKind};
use crate::theme::layout;

/// Keyed editor wrapper synced into `AppState::drafts` on every `InputEvent::Change`.
struct DraftEditorState {
    textarea: Entity<TextareaState>,
    bound_job_id: Option<String>,
    _sub: Subscription,
}

/// Renders the transcript viewer/editor panel for `state.selected_job_id`.
pub(super) fn render_transcript_panel(
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let (palette, selected_job, draft_text, can_edit) = {
        let s = state.read(cx);
        let job = s.selected_job().cloned();
        let draft = job
            .as_ref()
            .and_then(|j| s.draft(&j.id).map(str::to_string));
        let editable = job.as_ref().is_some_and(|j| s.can_edit_job(&j.id));
        (s.palette(), job, draft, editable)
    };

    let Some(job) = selected_job else {
        let s = state.read(cx);
        return page_card(palette)
            .items_center()
            .py(px(28.0))
            .child(
                div()
                    .text_sm()
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(palette.fg)
                    .child(SharedString::from(tr(
                        &s.i18n,
                        "transcription.no_job_selected",
                        "Nenhuma transcrição selecionada.",
                        "No transcription selected.",
                    ))),
            )
            .child(
                div()
                    .text_xs()
                    .text_color(palette.muted_fg)
                    .child(SharedString::from(tr(
                        &s.i18n,
                        "transcription.no_job_hint",
                        "Inicie uma nova transcrição ou selecione um item do lote acima.",
                        "Start a new transcription or pick an item from the batch above.",
                    ))),
            )
            .into_any_element();
    };

    // If the job started running/queued, ensure edit mode is exited immediately (v1.5 invariant).
    if !can_edit
        && cx.global::<TranscriptionGlobal>().editing_job_id.as_deref() == Some(job.id.as_str())
    {
        cx.global_mut::<TranscriptionGlobal>().editing_job_id = None;
    }

    let is_editing = can_edit
        && cx.global::<TranscriptionGlobal>().editing_job_id.as_deref() == Some(job.id.as_str());
    let is_copied =
        cx.global::<TranscriptionGlobal>().copied_job_id.as_deref() == Some(job.id.as_str());

    let s = state.read(cx);
    let title = job_title(&job);
    let engine_tag = job_engine_badge(&job);
    let (badge_bg, badge_fg) = job_status_colors(job.status, palette);
    let badge_label = s.t(job_status_key(job.status)).to_string();
    let mic_badge = tr(&s.i18n, "transcription.mic_badge", "Mic", "Mic");
    let copy_label = if is_copied {
        s.t("common.copied").to_string()
    } else {
        tr(&s.i18n, "transcription.copy_all", "Copiar tudo", "Copy all")
    };
    let edit_label = s.t("common.edit").to_string();
    let done_label = tr(
        &s.i18n,
        "transcription.done_editing",
        "Concluir edição",
        "Done editing",
    );
    let discard_label = tr(
        &s.i18n,
        "transcription.discard_draft",
        "Descartar rascunho",
        "Discard draft",
    );
    let draft_banner_text = tr(
        &s.i18n,
        "transcription.unsaved_draft_banner",
        "Você tem alterações não salvas (rascunho preservado entre atualizações). Exporte para salvar e limpar o rascunho.",
        "You have unsaved edits (draft preserved across updates). Export to save and clear the draft.",
    );
    let edit_locked_hint = tr(
        &s.i18n,
        "transcription.edit_locked_running",
        "Edição bloqueada enquanto a transcrição está na fila ou em execução.",
        "Editing is locked while the transcription is queued or running.",
    );
    let draft_preview_badge = tr(
        &s.i18n,
        "transcription.draft_badge",
        "Rascunho não salvo",
        "Unsaved draft",
    );
    let waiting_segments = tr(
        &s.i18n,
        "transcription.waiting_segments",
        "Aguardando os primeiros segmentos...",
        "Waiting for the first segments...",
    );
    let empty_transcript = tr(
        &s.i18n,
        "transcription.empty_transcript",
        "Nenhum texto transcrito para este áudio.",
        "No transcribed text for this audio.",
    );

    let full_text = draft_text
        .clone()
        .unwrap_or_else(|| join_segment_text(&job.segments));

    // Header + metadata badges
    let mut meta_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(8.0))
        .child(status_pill(badge_label, badge_bg, badge_fg))
        .child(status_pill(engine_tag, palette.muted, palette.muted_fg));
    if job.microphone {
        meta_row = meta_row.child(status_pill(
            mic_badge,
            palette.secondary,
            palette.secondary_fg,
        ));
    }

    // Export buttons row (TXT, SRT, VTT, JSON)
    let mut export_row = div()
        .flex()
        .flex_row()
        .flex_wrap()
        .items_center()
        .gap(px(6.0));
    for fmt in ExportFormat::ALL {
        let state_exp = state.clone();
        let job_exp = job.clone();
        let draft_exp = draft_text.clone();
        let btn_id = ElementId::Name(SharedString::from(format!(
            "transcribe-export-{}",
            fmt.extension()
        )));
        export_row = export_row.child(
            div()
                .id(btn_id)
                .cursor_pointer()
                .h(px(30.0))
                .px(px(10.0))
                .rounded(px(8.0))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.border)
                .text_xs()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.fg)
                .flex()
                .items_center()
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    let segments = segments_for_export(&job_exp, draft_exp.as_deref());
                    state_exp.update(cx, |s, cx| {
                        let _ = s.export_job(&job_exp.id, fmt, segments);
                        cx.notify();
                    });
                }))
                .child(SharedString::from(fmt.label())),
        );
    }

    // Copy All button
    let copy_payload = full_text.clone();
    let copy_job_id = job.id.clone();
    let state_copy = state.clone();
    let copy_btn = div()
        .id("transcribe-copy-all")
        .cursor_pointer()
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(palette.secondary)
        .border_1()
        .border_color(palette.border)
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(palette.secondary_fg)
        .flex()
        .items_center()
        .on_click(cx.listener(move |_view, _ev, _window, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(copy_payload.clone()));
            cx.global_mut::<TranscriptionGlobal>().copied_job_id = Some(copy_job_id.clone());
            state_copy.update(cx, |s, cx| {
                s.push_toast(ToastKind::Success, s.t("common.copied").to_string());
                cx.notify();
            });
        }))
        .child(SharedString::from(copy_label));

    // Edit toggle button
    let edit_job_id = job.id.clone();
    let mut edit_btn = div()
        .id("transcribe-edit-toggle")
        .h(px(30.0))
        .px(px(10.0))
        .rounded(px(8.0))
        .bg(if is_editing {
            palette.primary
        } else {
            palette.muted
        })
        .border_1()
        .border_color(if is_editing {
            palette.primary
        } else {
            palette.border
        })
        .text_xs()
        .font_weight(FontWeight::MEDIUM)
        .text_color(if is_editing {
            palette.primary_fg
        } else {
            palette.fg
        })
        .flex()
        .items_center()
        .child(SharedString::from(if is_editing {
            done_label
        } else {
            edit_label
        }));

    if can_edit {
        edit_btn =
            edit_btn
                .cursor_pointer()
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    let g = cx.global_mut::<TranscriptionGlobal>();
                    if g.editing_job_id.as_deref() == Some(edit_job_id.as_str()) {
                        g.editing_job_id = None;
                    } else {
                        g.editing_job_id = Some(edit_job_id.clone());
                    }
                    cx.notify();
                }));
    } else {
        edit_btn = edit_btn.opacity(0.45);
    }

    let mut card = page_card(palette).child(
        div()
            .flex()
            .flex_row()
            .flex_wrap()
            .items_start()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(6.0))
                    .child(
                        div()
                            .text_base()
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(palette.fg)
                            .child(SharedString::from(title)),
                    )
                    .child(meta_row),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .flex_wrap()
                    .items_center()
                    .gap(px(6.0))
                    .child(copy_btn)
                    .child(edit_btn)
                    .child(export_row),
            ),
    );

    if let Some(ref err_msg) = job.message
        && (job.status == JobStatus::Error || job.status == JobStatus::Interrupted)
    {
        card = card.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.destructive)
                .text_xs()
                .text_color(palette.destructive)
                .child(SharedString::from(err_msg.clone())),
        );
    }

    if draft_text.is_some() {
        let state_discard = state.clone();
        let discard_job_id = job.id.clone();
        card = card.child(
            div()
                .w_full()
                .px(px(12.0))
                .py(px(8.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.secondary)
                .border_1()
                .border_color(palette.warning)
                .flex()
                .flex_row()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.warning)
                        .child(SharedString::from(draft_banner_text)),
                )
                .child(
                    div()
                        .id("transcribe-discard-draft")
                        .cursor_pointer()
                        .px(px(10.0))
                        .py(px(4.0))
                        .rounded(px(6.0))
                        .bg(palette.card)
                        .border_1()
                        .border_color(palette.border)
                        .text_xs()
                        .text_color(palette.fg)
                        .on_click(cx.listener(move |_view, _ev, _window, cx| {
                            state_discard.update(cx, |s, cx| {
                                s.drafts.remove(&discard_job_id);
                                cx.notify();
                            });
                            let g = cx.global_mut::<TranscriptionGlobal>();
                            if g.editing_job_id.as_deref() == Some(discard_job_id.as_str()) {
                                g.editing_job_id = None;
                            }
                        }))
                        .child(SharedString::from(discard_label)),
                ),
        );
    }

    if !can_edit {
        card = card.child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(edit_locked_hint)),
        );
    }

    if is_editing {
        let state_for_sub = state.clone();
        let editor_entity = window.use_keyed_state("transcribe-draft-editor", cx, |window, cx| {
            let textarea = cx.new(|cx| TextareaState::new(window, cx));
            let sub = cx.subscribe(
                &textarea,
                move |holder: &mut DraftEditorState, ta, ev: &InputEvent, cx| {
                    if !matches!(ev, InputEvent::Change) {
                        return;
                    }
                    let Some(ref jid) = holder.bound_job_id else {
                        return;
                    };
                    let value = ta.read(cx).value().to_string();
                    let jid_owned = jid.clone();
                    state_for_sub.update(cx, |s, cx| {
                        let original = s
                            .snapshot
                            .jobs
                            .iter()
                            .find(|j| j.id == jid_owned)
                            .map(|j| join_segment_text(&j.segments))
                            .unwrap_or_default();
                        if value == original {
                            s.drafts.remove(&jid_owned);
                        } else {
                            s.set_draft(jid_owned, value);
                        }
                        cx.notify();
                    });
                },
            );
            DraftEditorState {
                textarea,
                bound_job_id: None,
                _sub: sub,
            }
        });

        let needs_bind = editor_entity.read(cx).bound_job_id.as_deref() != Some(job.id.as_str());
        let textarea_handle = if needs_bind {
            let ta = editor_entity.read(cx).textarea.clone();
            let initial_value = full_text.clone();
            let target_id = job.id.clone();
            ta.update(cx, |t, cx| {
                t.set_value(initial_value, window, cx);
            });
            editor_entity.update(cx, |h, _cx| {
                h.bound_job_id = Some(target_id);
            });
            ta
        } else {
            editor_entity.read(cx).textarea.clone()
        };

        card = card.child(
            div()
                .w_full()
                .rounded(px(layout::RADIUS_PX))
                .border_1()
                .border_color(palette.input)
                .bg(palette.bg)
                .overflow_hidden()
                .child(Textarea::new(&textarea_handle).h(px(240.0))),
        );
    } else if let Some(draft) = draft_text {
        card = card.child(
            div()
                .w_full()
                .p(px(14.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.muted)
                .border_1()
                .border_color(palette.border)
                .flex()
                .flex_col()
                .gap(px(8.0))
                .child(status_pill(
                    draft_preview_badge,
                    palette.secondary,
                    palette.warning,
                ))
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.fg)
                        .child(SharedString::from(draft)),
                ),
        );
    } else if job.segments.is_empty() {
        let empty_msg = if matches!(job.status, JobStatus::Running | JobStatus::Queued) {
            waiting_segments
        } else {
            empty_transcript
        };
        card = card.child(
            div()
                .w_full()
                .py(px(20.0))
                .text_center()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(SharedString::from(empty_msg)),
        );
    } else {
        let mut seg_list = div().flex().flex_col().gap(px(8.0)).w_full();
        for seg in &job.segments {
            let ts = format_timestamp(seg.start);
            seg_list = seg_list.child(
                div()
                    .w_full()
                    .px(px(12.0))
                    .py(px(8.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(palette.muted)
                    .flex()
                    .flex_row()
                    .items_start()
                    .gap(px(12.0))
                    .child(
                        div()
                            .flex_shrink_0()
                            .px(px(8.0))
                            .py(px(2.0))
                            .rounded(px(6.0))
                            .bg(palette.card)
                            .border_1()
                            .border_color(palette.border)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.primary)
                            .child(SharedString::from(ts)),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(palette.fg)
                            .child(SharedString::from(seg.text.clone())),
                    ),
            );
        }
        card = card.child(seg_list);
    }

    card.into_any_element()
}
