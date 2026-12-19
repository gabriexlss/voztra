//! Release notes and updater status page (owned by `ui-meta` in Wave 3).

use gpui::{Context, Entity, IntoElement, Window};

use crate::pages::render_placeholder_panel;
use crate::shell::VoztraApp;
use crate::state::AppState;

/// Renders the news and updates page.
pub fn render_news(
    state: &Entity<AppState>,
    _window: &mut Window,
    cx: &mut Context<VoztraApp>,
) -> impl IntoElement {
    let s = state.read(cx);
    render_placeholder_panel(
        s.t("nav.updates").to_string(),
        s.t("shell.placeholder_ready").to_string(),
        s.palette(),
    )
}
