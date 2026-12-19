//! GPUI desktop interface and design system for Voztra 2.0.
//!
//! Entry points:
//! - [`open_main_window`] initializes `gpui-component`, syncs Voztra's brand palette,
//!   and opens the 1280×800 main window wrapped in [`gpui_component::Root`].
//! - [`launch_with_application`] runs the GPUI application event loop for a caller-provided
//!   [`gpui::Application`] (e.g. from `gpui_platform::application()` during app integration).

pub mod bridge;
pub mod components;
pub mod pages;
pub mod shell;
pub mod state;
pub mod theme;

use std::sync::Arc;

use gpui::{
    App, AppContext as _, Application, Bounds, Result, Task, TitlebarOptions, WindowBounds,
    WindowHandle, WindowOptions, px, size,
};
use gpui_component::Root;

pub use bridge::{
    BackendEvent, CoreBridge, ExportFormat, MicrophoneDevice, MockCoreBridge, RenameKind,
};
pub use shell::VoztraApp;
pub use state::{AppState, PageId, ToastKind, ToastNotice};
pub use theme::{ThemeMode, VoztraTheme, sync_gpui_theme};

/// Default main window size matching the desktop shell layout.
pub const DEFAULT_WINDOW_WIDTH: f32 = 1280.0;
pub const DEFAULT_WINDOW_HEIGHT: f32 = 800.0;

/// Initializes `gpui-component`, applies the Voztra theme, and opens the main 1280×800 window.
///
/// In GPUI 0.3.0 `App::open_window` returns a `Task<Result<WindowHandle<Root>>>`.
pub fn open_main_window(
    bridge: Arc<dyn CoreBridge>,
    cx: &mut App,
) -> Task<Result<WindowHandle<Root>>> {
    gpui_component::init(cx);
    let initial_theme = ThemeMode::Dark;
    sync_gpui_theme(initial_theme, None, cx);

    let bounds = Bounds::centered(
        None,
        size(px(DEFAULT_WINDOW_WIDTH), px(DEFAULT_WINDOW_HEIGHT)),
        cx,
    );

    cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            titlebar: Some(TitlebarOptions {
                title: Some("Voztra".into()),
                ..Default::default()
            }),
            window_min_size: Some(size(px(820.0), px(560.0))),
            ..Default::default()
        },
        move |window, cx| {
            let state = cx.new(|_| AppState::new(bridge.clone()));
            sync_gpui_theme(state.read(cx).theme_mode, Some(window), cx);
            let app_view = cx.new(|cx| VoztraApp::new(state, cx));
            cx.new(|cx| Root::new(app_view, window, cx))
        },
    )
}

/// Launches the Voztra desktop UI using a caller-supplied [`gpui::Application`].
///
/// During integration (`voztra-app`), pass `gpui_platform::application()` here once
/// `gpui_platform` is locked in `Cargo.lock`.
pub fn launch_with_application(app: Application, bridge: Arc<dyn CoreBridge>) {
    app.run(move |cx| {
        let task = open_main_window(bridge.clone(), cx);
        cx.spawn(async move |cx| {
            if let Err(err) = task.await {
                eprintln!("Failed to open Voztra window: {err}");
                cx.update(|cx| cx.quit());
            }
        })
        .detach();
    });
}
