//! Centered confirmation AlertDialog modal for engine switches, deletions, and guarded actions.

use gpui::{
    Context, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement, SharedString,
    StatefulInteractiveElement, Styled, div, hsla, px,
};

use crate::shell::VoztraApp;
use crate::state::AppState;
use crate::theme::layout;

/// Renders a centered modal dialog when `AppState::pending_confirmation` is `Some`.
pub fn render_confirmation_host(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> Option<impl IntoElement> {
    let s = state.read(cx);
    let req = s.pending_confirmation.clone()?;
    let palette = s.palette();
    let cancel_label = s.t("common.cancel").to_string();
    let confirm_label = s.t("common.confirm").to_string();

    let state_cancel = state.clone();
    let state_confirm = state.clone();

    Some(
        div()
            .id("confirmation-backdrop")
            .absolute()
            .top_0()
            .left_0()
            .size_full()
            .bg(hsla(0.0, 0.0, 0.0, 0.45))
            .flex()
            .items_center()
            .justify_center()
            .p(px(24.0))
            .child(
                div()
                    .id("confirmation-dialog")
                    .w(px(420.0))
                    .max_w_full()
                    .p(px(layout::PANEL_PADDING_PX))
                    .rounded(px(layout::RADIUS_XL_PX))
                    .bg(palette.popover)
                    .border_1()
                    .border_color(palette.border)
                    .shadow_lg()
                    .flex()
                    .flex_col()
                    .gap(px(14.0))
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
                                    .child(SharedString::from(req.title)),
                            )
                            .child(
                                div()
                                    .text_sm()
                                    .text_color(palette.muted_fg)
                                    .child(SharedString::from(req.description)),
                            ),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_end()
                            .gap(px(8.0))
                            .child(
                                div()
                                    .id("confirmation-cancel")
                                    .cursor_pointer()
                                    .h(px(36.0))
                                    .px(px(14.0))
                                    .rounded(px(layout::RADIUS_PX))
                                    .bg(palette.secondary)
                                    .text_color(palette.secondary_fg)
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                        state_cancel.update(cx, |s, cx| {
                                            s.answer_confirmation(false);
                                            cx.notify();
                                        });
                                    }))
                                    .child(SharedString::from(cancel_label)),
                            )
                            .child(
                                div()
                                    .id("confirmation-confirm")
                                    .cursor_pointer()
                                    .h(px(36.0))
                                    .px(px(14.0))
                                    .rounded(px(layout::RADIUS_PX))
                                    .bg(palette.primary)
                                    .text_color(palette.primary_fg)
                                    .text_sm()
                                    .font_weight(FontWeight::MEDIUM)
                                    .flex()
                                    .items_center()
                                    .justify_center()
                                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                        state_confirm.update(cx, |s, cx| {
                                            s.answer_confirmation(true);
                                            cx.notify();
                                        });
                                    }))
                                    .child(SharedString::from(confirm_label)),
                            ),
                    ),
            ),
    )
}
