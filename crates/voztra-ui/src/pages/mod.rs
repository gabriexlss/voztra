//! Page modules for the 7 persistent Voztra screens.
//!
//! Each Wave 3 page builder owns its individual file(s) under `src/pages/`
//! without touching `shell.rs` or other pages.

pub mod engines;
pub mod gpu;
pub mod history;
pub mod models;
pub mod news;
pub mod settings;
pub mod transcription;

use gpui::{
    AnyElement, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled,
    Window, div, px,
};

use crate::shell::VoztraApp;
use crate::state::{AppState, PageId};
use crate::theme::{VoztraTheme, layout};

/// Dispatches rendering to the active page module.
pub fn render_active_page(
    page: PageId,
    state: &Entity<AppState>,
    window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> AnyElement {
    match page {
        PageId::Transcription => {
            transcription::render_transcription(state, window, cx).into_any_element()
        }
        PageId::Engines => engines::render_engines(state, window, cx).into_any_element(),
        PageId::Models => models::render_models(state, window, cx).into_any_element(),
        PageId::Gpu => gpu::render_gpu(state, window, cx).into_any_element(),
        PageId::History => history::render_history(state, window, cx).into_any_element(),
        PageId::Settings => settings::render_settings(state, window, cx).into_any_element(),
        PageId::News => news::render_news(state, window, cx).into_any_element(),
    }
}

/// Shared card panel container (`rounded-xl`, `20px` padding, bordered surface).
pub fn page_card(palette: VoztraTheme) -> gpui::Div {
    div()
        .w_full()
        .p(px(layout::PANEL_PADDING_PX))
        .rounded(px(layout::RADIUS_XL_PX))
        .bg(palette.card)
        .border_1()
        .border_color(palette.border)
        .flex()
        .flex_col()
        .gap(px(12.0))
}

/// Shared styled placeholder panel rendered until a Wave 3 page builder fills in the module.
pub fn render_placeholder_panel(
    title: impl Into<SharedString>,
    body: impl Into<SharedString>,
    palette: VoztraTheme,
) -> impl IntoElement {
    page_card(palette)
        .child(
            div()
                .text_sm()
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(palette.fg)
                .child(title.into()),
        )
        .child(
            div()
                .text_sm()
                .text_color(palette.muted_fg)
                .child(body.into()),
        )
}
