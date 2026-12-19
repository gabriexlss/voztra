//! Persistent GPUI application shell (`VoztraApp`): sidebar, header, scrollable main pane,
//! overlays (`ConfirmationHost`, `Toasts`, `EngineSwitcher` menu), and OS file drag-and-drop.

use std::sync::Arc;

use gpui::{
    Context, ElementId, Entity, ExternalPaths, FontWeight, Image, ImageFormat,
    InteractiveElement, IntoElement, ParentElement, Render, SharedString,
    StatefulInteractiveElement, Styled, Task, Window, div, img, px,
};

use crate::components::confirmation_host::render_confirmation_host;
use crate::components::engine_switcher::{render_engine_switcher, render_engine_switcher_menu};
use crate::components::resource_bar::format_bytes_gib;
use crate::components::resource_monitor::render_resource_monitor;
use crate::components::toasts::render_toasts;
use crate::pages::render_active_page;
use crate::state::{AppState, PageId, start_event_pump};
use crate::theme::{ThemeMode, layout};

const BRAND_ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");

/// Root GPUI view hosting the persistent Voztra 2.0 shell.
pub struct VoztraApp {
    state: Entity<AppState>,
    brand_icon: Arc<Image>,
    _event_task: Task<()>,
}

impl VoztraApp {
    /// Creates the root shell view and starts the background event pump.
    pub fn new(state: Entity<AppState>, cx: &mut Context<Self>) -> Self {
        let brand_icon = Arc::new(Image::from_bytes(
            ImageFormat::Png,
            BRAND_ICON_PNG.to_vec(),
        ));
        let event_task = start_event_pump(state.clone(), cx);
        Self {
            state,
            brand_icon,
            _event_task: event_task,
        }
    }

    /// Returns a handle to the reactive [`AppState`] entity.
    pub fn state(&self) -> &Entity<AppState> {
        &self.state
    }

    fn render_sidebar(&self, narrow: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let palette = s.palette();
        let active_page = s.page;
        let ready = s.snapshot.ready;
        let busy = s.is_busy();
        let is_local = s.is_local_engine();
        let engine_label = s.active_engine_label();
        let app_name = s.t("app.name").to_string();
        let subtitle = s.t("shell.subtitle").to_string();
        let status_text = if !ready {
            s.t("shell.starting").to_string()
        } else if busy {
            s.t("shell.busy").to_string()
        } else {
            s.t("shell.ready").to_string()
        };
        let privacy_text = if is_local {
            s.t("shell.privacy_local").to_string()
        } else {
            s.t("shell.privacy_api").to_string()
        };
        let sidebar_width = if narrow {
            layout::SIDEBAR_COMPACT_WIDTH_PX
        } else {
            layout::SIDEBAR_WIDTH_PX
        };

        let mut nav = div().flex().flex_col().gap(px(4.0)).w_full();
        for page in PageId::ALL {
            let is_active = page == active_page;
            let state_handle = self.state.clone();
            let label = s.t(page.title_key()).to_string();
            let item_id = ElementId::Name(SharedString::from(format!("nav-{}", page.as_str())));

            nav = nav.child(
                div()
                    .id(item_id)
                    .cursor_pointer()
                    .w_full()
                    .h(px(layout::NAV_ITEM_HEIGHT_PX))
                    .px(px(12.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(if is_active {
                        palette.accent
                    } else {
                        palette.card
                    })
                    .hover(|st| st.bg(palette.accent))
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(10.0))
                    .on_click(cx.listener(move |_view, _ev, _window, cx| {
                        state_handle.update(cx, |s, cx| {
                            s.set_page(page);
                            cx.notify();
                        });
                    }))
                    .child(
                        div()
                            .w(px(3.0))
                            .h(px(18.0))
                            .rounded_full()
                            .bg(if is_active {
                                palette.primary
                            } else {
                                palette.card
                            }),
                    )
                    .child(
                        div()
                            .text_sm()
                            .font_weight(if is_active {
                                FontWeight::SEMIBOLD
                            } else {
                                FontWeight::MEDIUM
                            })
                            .text_color(if is_active {
                                palette.accent_fg
                            } else {
                                palette.fg
                            })
                            .child(SharedString::from(label)),
                    ),
            );
        }

        let status_dot_color = if !ready {
            palette.warning
        } else if busy {
            palette.primary
        } else {
            palette.success
        };

        div()
            .w(px(sidebar_width))
            .h_full()
            .flex_shrink_0()
            .bg(palette.card)
            .border_r_1()
            .border_color(palette.border)
            .p(px(14.0))
            .flex()
            .flex_col()
            .justify_between()
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(18.0))
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(10.0))
                            .px(px(4.0))
                            .child(
                                img(self.brand_icon.clone())
                                    .size(px(34.0))
                                    .rounded(px(8.0)),
                            )
                            .child(
                                div()
                                    .flex()
                                    .flex_col()
                                    .child(
                                        div()
                                            .text_base()
                                            .font_weight(FontWeight::BOLD)
                                            .text_color(palette.fg)
                                            .child(SharedString::from(app_name)),
                                    )
                                    .child(
                                        div()
                                            .text_xs()
                                            .text_color(palette.muted_fg)
                                            .child(SharedString::from(subtitle)),
                                    ),
                            ),
                    )
                    .child(nav),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.0))
                    .pt(px(12.0))
                    .border_t_1()
                    .border_color(palette.border)
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .gap(px(8.0))
                            .child(div().size(px(8.0)).rounded_full().bg(status_dot_color))
                            .child(
                                div()
                                    .text_xs()
                                    .font_weight(FontWeight::MEDIUM)
                                    .text_color(palette.fg)
                                    .child(SharedString::from(status_text)),
                            ),
                    )
                    .child(
                        div()
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(privacy_text)),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_row()
                            .items_center()
                            .justify_between()
                            .gap(px(4.0))
                            .text_xs()
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(engine_label))
                            .child(SharedString::from(concat!("v", env!("CARGO_PKG_VERSION")))),
                    ),
            )
    }

    fn render_header(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let s = self.state.read(cx);
        let palette = s.palette();
        let page_title = s.t(s.page.title_key()).to_string();
        let theme_label = match s.theme_mode {
            ThemeMode::Light => s.t("shell.theme_dark_short").to_string(),
            ThemeMode::Dark => s.t("shell.theme_light_short").to_string(),
        };
        let resources_open = s.resources_open;
        let metrics_summary = match &s.metrics {
            Some(m) => format!("CPU {:.0}%  |  RAM {}", m.cpu, format_bytes_gib(m.ram)),
            None => format!("CPU --  |  RAM {}", format_bytes_gib(s.snapshot.total_ram)),
        };

        let state_theme = self.state.clone();
        let state_monitor = self.state.clone();

        div()
            .w_full()
            .h(px(layout::HEADER_HEIGHT_PX))
            .flex_shrink_0()
            .px(px(20.0))
            .bg(palette.card)
            .border_b_1()
            .border_color(palette.border)
            .flex()
            .flex_row()
            .items_center()
            .justify_between()
            .gap(px(12.0))
            .child(
                div()
                    .text_lg()
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(palette.fg)
                    .child(SharedString::from(page_title)),
            )
            .child(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap(px(8.0))
                    .child(render_engine_switcher(&self.state, cx))
                    .child(
                        div()
                            .id("header-theme-toggle")
                            .cursor_pointer()
                            .h(px(36.0))
                            .px(px(12.0))
                            .rounded(px(layout::RADIUS_PX))
                            .bg(palette.muted)
                            .border_1()
                            .border_color(palette.border)
                            .hover(|st| st.bg(palette.accent))
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.fg)
                            .on_click(cx.listener(move |_view, _ev, window, cx| {
                                state_theme.update(cx, |s, cx| {
                                    s.toggle_theme(Some(window), cx);
                                    cx.notify();
                                });
                            }))
                            .child(SharedString::from(theme_label)),
                    )
                    .child(
                        div()
                            .id("header-resource-toggle")
                            .cursor_pointer()
                            .h(px(36.0))
                            .px(px(12.0))
                            .rounded(px(layout::RADIUS_PX))
                            .bg(if resources_open {
                                palette.accent
                            } else {
                                palette.muted
                            })
                            .border_1()
                            .border_color(if resources_open {
                                palette.primary
                            } else {
                                palette.border
                            })
                            .hover(|st| st.bg(palette.accent))
                            .flex()
                            .items_center()
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.fg)
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                state_monitor.update(cx, |s, cx| {
                                    s.resources_open = !s.resources_open;
                                    cx.notify();
                                });
                            }))
                            .child(SharedString::from(metrics_summary)),
                    ),
            )
    }
}

impl Render for VoztraApp {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let narrow = window.viewport_size().width <= px(layout::NARROW_BREAKPOINT_PX);
        let (palette, page, page_title, page_desc, error, resources_open, engine_menu_open) = {
            let s = self.state.read(cx);
            (
                s.palette(),
                s.page,
                s.t(s.page.title_key()).to_string(),
                s.t(s.page.description_key()).to_string(),
                s.error.clone(),
                s.resources_open,
                s.engine_menu_open,
            )
        };
        let dismiss_label = self.state.read(cx).t("shell.dismiss").to_string();

        let (pad_x, pad_y) = if narrow {
            (
                layout::CONTENT_PADDING_NARROW_X_PX,
                layout::CONTENT_PADDING_NARROW_Y_PX,
            )
        } else {
            (layout::CONTENT_PADDING_PX, layout::CONTENT_PADDING_PX)
        };

        let mut content_inner = div()
            .w_full()
            .max_w(px(layout::CONTENT_MAX_WIDTH_PX))
            .mx_auto()
            .px(px(pad_x))
            .py(px(pad_y))
            .flex()
            .flex_col()
            .gap(px(20.0));

        if let Some(err_msg) = error {
            let state_err = self.state.clone();
            content_inner = content_inner.child(
                div()
                    .w_full()
                    .px(px(14.0))
                    .py(px(10.0))
                    .rounded(px(layout::RADIUS_PX))
                    .bg(palette.card)
                    .border_1()
                    .border_color(palette.destructive)
                    .flex()
                    .flex_row()
                    .items_center()
                    .justify_between()
                    .gap(px(12.0))
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.destructive)
                            .child(SharedString::from(err_msg)),
                    )
                    .child(
                        div()
                            .id("shell-error-dismiss")
                            .cursor_pointer()
                            .px(px(8.0))
                            .py(px(4.0))
                            .rounded(px(6.0))
                            .bg(palette.muted)
                            .text_xs()
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(palette.fg)
                            .on_click(cx.listener(move |_view, _ev, _window, cx| {
                                state_err.update(cx, |s, cx| {
                                    s.clear_error();
                                    cx.notify();
                                });
                            }))
                            .child(SharedString::from(dismiss_label)),
                    ),
            );
        }

        content_inner = content_inner
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.0))
                    .child(
                        div()
                            .text_2xl()
                            .font_weight(FontWeight::BOLD)
                            .text_color(palette.fg)
                            .child(SharedString::from(page_title)),
                    )
                    .child(
                        div()
                            .text_sm()
                            .text_color(palette.muted_fg)
                            .child(SharedString::from(page_desc)),
                    ),
            )
            .child(render_active_page(page, &self.state, window, cx));

        let mut right_column = div()
            .flex_1()
            .h_full()
            .min_w_0()
            .flex()
            .flex_col()
            .child(self.render_header(cx));

        if resources_open {
            right_column = right_column.child(render_resource_monitor(&self.state, cx));
        }

        right_column = right_column.child(
            div()
                .id("main-content-scroll")
                .flex_1()
                .min_h_0()
                .w_full()
                .overflow_y_scroll()
                .bg(palette.bg)
                .child(content_inner),
        );

        let state_drop = self.state.clone();
        let mut root = div()
            .id("voztra-shell-root")
            .relative()
            .size_full()
            .bg(palette.bg)
            .text_color(palette.fg)
            .text_sm()
            .flex()
            .flex_row()
            .on_drop::<ExternalPaths>(cx.listener(move |_view, paths: &ExternalPaths, _window, cx| {
                let path_bufs = paths.paths().to_vec();
                state_drop.update(cx, |s, cx| {
                    s.import_paths(path_bufs);
                    cx.notify();
                });
            }))
            .child(self.render_sidebar(narrow, cx))
            .child(right_column);

        if engine_menu_open {
            root = root.child(
                div()
                    .absolute()
                    .top(px(layout::HEADER_HEIGHT_PX - 4.0))
                    .right(px(20.0))
                    .child(render_engine_switcher_menu(&self.state, cx)),
            );
        }

        if let Some(modal) = render_confirmation_host(&self.state, cx) {
            root = root.child(modal);
        }

        if let Some(toasts) = render_toasts(&self.state, cx) {
            root = root.child(toasts);
        }

        root
    }
}
