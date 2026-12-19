//! Lightweight floating toast notification overlay.

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};

use crate::shell::VoztraApp;
use crate::state::{AppState, ToastKind};
use crate::theme::layout;

/// Renders active floating toast notifications anchored at the bottom-right of the shell.
pub fn render_toasts(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> Option<impl IntoElement> {
    let s = state.read(cx);
    if s.toast_messages.is_empty() {
        return None;
    }
    let palette = s.palette();
    let dismiss_label = s.t("shell.dismiss").to_string();
    let toasts = s.toast_messages.clone();

    let mut stack = div()
        .absolute()
        .bottom(px(20.0))
        .right(px(20.0))
        .w(px(340.0))
        .max_w_full()
        .flex()
        .flex_col()
        .gap(px(8.0));

    for toast in toasts {
        let accent = match toast.kind {
            ToastKind::Info => palette.primary,
            ToastKind::Success => palette.success,
            ToastKind::Warning => palette.warning,
            ToastKind::Error => palette.destructive,
        };
        let state_handle = state.clone();
        let toast_id = toast.id;
        let btn_id = ElementId::Name(SharedString::from(format!("toast-dismiss-{toast_id}")));

        stack = stack.child(
            div()
                .w_full()
                .px(px(14.0))
                .py(px(10.0))
                .rounded(px(layout::RADIUS_PX))
                .bg(palette.popover)
                .border_1()
                .border_color(accent)
                .shadow_md()
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(10.0))
                .child(
                    div()
                        .flex()
                        .flex_row()
                        .items_center()
                        .gap(px(8.0))
                        .flex_1()
                        .child(div().size(px(8.0)).rounded_full().bg(accent))
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.fg)
                                .child(SharedString::from(toast.message)),
                        ),
                )
                .child(
                    div()
                        .id(btn_id)
                        .cursor_pointer()
                        .px(px(6.0))
                        .py(px(2.0))
                        .rounded(px(6.0))
                        .text_xs()
                        .font_weight(FontWeight::MEDIUM)
                        .text_color(palette.muted_fg)
                        .hover(|st| st.bg(palette.muted))
                        .on_click(cx.listener(move |_view, _ev, _window, cx| {
                            state_handle.update(cx, |s, cx| {
                                s.dismiss_toast(toast_id);
                                cx.notify();
                            });
                        }))
                        .child(SharedString::from(dismiss_label.clone())),
                ),
        );
    }

    Some(stack)
}
