//! Transcription workspace page (owned by `ui-transcribe` in Wave 3).

use gpui::{Context, Entity, IntoElement, ParentElement, SharedString, Styled, Window, div, px};

use crate::pages::{page_card, render_placeholder_panel};
use crate::shell::VoztraApp;
use crate::state::AppState;

/// Renders the primary transcription workspace page.
pub fn render_transcription(
    state: &Entity<AppState>,
    _window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let drop_hint = s.t("shell.drop_audio").to_string();
    let placeholder = s.t("shell.placeholder_ready").to_string();
    let pending_count = s.pending_files.len();
    let job_count = s.snapshot.jobs.len();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(
            page_card(palette)
                .child(
                    div()
                        .text_sm()
                        .text_color(palette.fg)
                        .child(SharedString::from(drop_hint)),
                )
                .child(
                    div()
                        .text_xs()
                        .text_color(palette.muted_fg)
                        .child(SharedString::from(format!(
                            "Queued files: {pending_count} · Jobs in history: {job_count}"
                        ))),
                ),
        )
        .child(render_placeholder_panel(
            s.t("nav.transcription").to_string(),
            placeholder,
            palette,
        ))
}
