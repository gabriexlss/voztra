//! Models catalog, download, load/unload, and quantization page (owned by `ui-models` in Wave 3).

use gpui::{Context, Entity, IntoElement, ParentElement, Styled, Window, div, px};

use crate::components::render_quant_slider;
use crate::pages::render_placeholder_panel;
use crate::shell::VoztraApp;
use crate::state::AppState;

/// Renders the local Whisper model catalog and discrete quantization slider.
pub fn render_models(
    state: &Entity<AppState>,
    _window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    let palette = s.palette();
    let selected_model = s.options.model.clone();
    let title = s.t("nav.models").to_string();
    let placeholder = s.t("shell.placeholder_ready").to_string();

    div()
        .flex()
        .flex_col()
        .gap(px(16.0))
        .w_full()
        .child(render_quant_slider(state, &selected_model, "models-page-quant", cx))
        .child(render_placeholder_panel(title, placeholder, palette))
}
