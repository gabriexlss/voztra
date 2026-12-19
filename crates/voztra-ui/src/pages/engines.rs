//! Remote API and local Whisper engine management page (owned by `ui-engines` in Wave 3).

use gpui::{Context, Entity, IntoElement, Window};

use crate::pages::render_placeholder_panel;
use crate::shell::VoztraApp;
use crate::state::AppState;

/// Renders the engines configuration page.
pub fn render_engines(
    state: &Entity<AppState>,
    _window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    render_placeholder_panel(
        s.t("nav.engines").to_string(),
        s.t("shell.placeholder_ready").to_string(),
        s.palette(),
    )
}
