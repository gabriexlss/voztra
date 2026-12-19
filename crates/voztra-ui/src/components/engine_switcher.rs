//! Header engine switcher trigger and dropdown menu (local Whisper + configured API profiles).

use gpui::{
    Context, ElementId, Entity, FontWeight, InteractiveElement, IntoElement, ParentElement,
    SharedString, StatefulInteractiveElement, Styled, div, px,
};

use crate::shell::VoztraApp;
use crate::state::{AppState, PageId};
use crate::theme::layout;

/// Entry rendered in the engine switcher dropdown.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EngineOption {
    pub id: String,
    pub label: String,
    pub subtitle: String,
    pub is_active: bool,
}

/// Builds the ordered list of switchable engines (local Whisper first, then configured API profiles).
pub fn engine_options(state: &AppState) -> Vec<EngineOption> {
    let active_id = state.active_engine_id();
    let mut items = vec![EngineOption {
        id: "whisper".to_string(),
        label: state.t("shell.engine_local").to_string(),
        subtitle: "GGML · Offline".to_string(),
        is_active: active_id == "whisper",
    }];

    if let Some(engines) = &state.snapshot.engines {
        for profile in &engines.profiles {
            if profile.id == "whisper" {
                continue;
            }
            let model_hint = if profile.model.trim().is_empty() {
                format!("{:?}", profile.protocol)
            } else {
                profile.model.clone()
            };
            items.push(EngineOption {
                id: profile.id.clone(),
                label: profile.name.clone(),
                subtitle: model_hint,
                is_active: active_id == profile.id,
            });
        }
    }

    items
}

/// Renders the compact header button that toggles the engine switcher popover.
pub fn render_engine_switcher(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let busy = !s.can_switch_engine();
    let is_local = s.is_local_engine();
    let active_label = s.active_engine_label();
    let open = s.engine_menu_open;
    let state_handle = state.clone();

    div()
        .id("header-engine-switcher")
        .cursor_pointer()
        .h(px(36.0))
        .px(px(12.0))
        .rounded(px(layout::RADIUS_PX))
        .bg(if open { palette.accent } else { palette.muted })
        .border_1()
        .border_color(if open { palette.primary } else { palette.border })
        .flex()
        .flex_row()
        .items_center()
        .gap(px(8.0))
        .when_busy_opacity(busy)
        .on_click(cx.listener(move |_view, _ev, _window, cx| {
            state_handle.update(cx, |s, cx| {
                s.engine_menu_open = !s.engine_menu_open;
                cx.notify();
            });
        }))
        .child(
            div()
                .size(px(8.0))
                .rounded_full()
                .bg(if is_local {
                    palette.primary
                } else {
                    palette.warning
                }),
        )
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.fg)
                .child(SharedString::from(active_label)),
        )
        .child(
            div()
                .text_xs()
                .text_color(palette.muted_fg)
                .child(if open { "▴" } else { "▾" }),
        )
}

/// Renders the anchored dropdown popover listing local Whisper, API profiles, and "Manage engines".
pub fn render_engine_switcher_menu(
    state: &Entity<AppState>,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let busy = !s.can_switch_engine();
    let options = engine_options(s);
    let switch_title = s.t("shell.switch_engine").to_string();
    let manage_label = s.t("shell.manage_engines").to_string();
    let busy_hint = s.t("shell.engine_busy_hint").to_string();

    let mut list = div().flex().flex_col().gap(px(4.0)).w_full();
    for opt in options {
        let target_id = opt.id.clone();
        let is_active = opt.is_active;
        let state_handle = state.clone();
        let item_id = ElementId::Name(SharedString::from(format!("engine-opt-{}", opt.id)));

        list = list.child(
            div()
                .id(item_id)
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .bg(if is_active {
                    palette.secondary
                } else {
                    palette.popover
                })
                .hover(|style| style.bg(palette.accent))
                .flex()
                .flex_row()
                .items_center()
                .justify_between()
                .gap(px(8.0))
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_handle.update(cx, |s, cx| {
                        s.switch_engine(&target_id);
                        cx.notify();
                    });
                }))
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.0))
                        .child(
                            div()
                                .text_sm()
                                .font_weight(if is_active {
                                    FontWeight::SEMIBOLD
                                } else {
                                    FontWeight::MEDIUM
                                })
                                .text_color(if is_active {
                                    palette.secondary_fg
                                } else {
                                    palette.fg
                                })
                                .child(SharedString::from(opt.label)),
                        )
                        .child(
                            div()
                                .text_xs()
                                .text_color(palette.muted_fg)
                                .child(SharedString::from(opt.subtitle)),
                        ),
                )
                .child(
                    div()
                        .text_xs()
                        .font_weight(FontWeight::BOLD)
                        .text_color(palette.primary)
                        .child(if is_active { "✓" } else { "" }),
                ),
        );
    }

    let state_manage = state.clone();
    let mut menu = div()
        .w(px(268.0))
        .p(px(10.0))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.popover)
        .border_1()
        .border_color(palette.border)
        .shadow_lg()
        .flex()
        .flex_col()
        .gap(px(8.0))
        .child(
            div()
                .px(px(6.0))
                .text_xs()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.muted_fg)
                .child(SharedString::from(switch_title)),
        )
        .child(list);

    if busy {
        menu = menu.child(
            div()
                .px(px(6.0))
                .text_xs()
                .text_color(palette.warning)
                .child(SharedString::from(busy_hint)),
        );
    }

    menu.child(div().h(px(1.0)).w_full().bg(palette.border))
        .child(
            div()
                .id("engine-switcher-manage")
                .w_full()
                .px(px(10.0))
                .py(px(8.0))
                .rounded(px(8.0))
                .cursor_pointer()
                .hover(|style| style.bg(palette.accent))
                .text_sm()
                .font_weight(FontWeight::MEDIUM)
                .text_color(palette.primary)
                .on_click(cx.listener(move |_view, _ev, _window, cx| {
                    state_manage.update(cx, |s, cx| {
                        s.set_page(PageId::Engines);
                        cx.notify();
                    });
                }))
                .child(SharedString::from(manage_label)),
        )
}

trait BusyOpacity: Styled {
    fn when_busy_opacity(self, busy: bool) -> Self {
        if busy { self.opacity(0.65) } else { self }
    }
}

impl<T: Styled> BusyOpacity for T {}
