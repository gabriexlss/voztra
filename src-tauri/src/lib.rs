//! Voztra 2.0 Tauri v2 desktop application bootstrap.

mod commands;

use std::path::PathBuf;

use anyhow::Result;
use serde_json::json;
use tauri::{Emitter, Manager, RunEvent};
use tracing::error;
use voztra_core::{CoreConfig, VoztraCore};

use crate::commands::{CoreState, EVENT_CORE, spawn_event_bridge};

/// Optional `--data-dir` override passed from `main.rs` before Tauri startup.
#[derive(Debug, Clone)]
pub struct AppDataDir(pub Option<PathBuf>);

/// Launches the Tauri v2 desktop window with core plugins, async `VoztraCore`, and commands.
pub fn run(data_dir: Option<PathBuf>) -> Result<()> {
    let app = tauri::Builder::default()
        .manage(AppDataDir(data_dir.clone()))
        .manage(CoreState::new())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .invoke_handler(tauri::generate_handler![
            commands::snapshot,
            commands::select_files,
            commands::import_paths,
            commands::start_request,
            commands::start_single,
            commands::cancel,
            commands::rename_entry,
            commands::delete_job,
            commands::delete_request,
            commands::search_history,
            commands::model_action,
            commands::switch_engine,
            commands::save_engine,
            commands::apply_engine,
            commands::discard_engine_draft,
            commands::delete_engine,
            commands::engine_models,
            commands::test_engine,
            commands::list_microphones,
            commands::start_microphone,
            commands::finish_microphone,
            commands::export_job,
            commands::updates_snapshot,
            commands::update_command,
            commands::set_automatic_updates,
            commands::answer_confirmation,
            commands::open_reference,
            commands::get_settings,
            commands::update_settings,
            commands::i18n_snapshot,
            commands::set_locale,
        ])
        .setup(move |app| {
            let handle = app.handle().clone();
            let core_state = app.state::<CoreState>().inner().clone();
            let config = CoreConfig {
                data_dir: data_dir.clone(),
                ..CoreConfig::default()
            };

            // Boot VoztraCore asynchronously so the GTK/WebView2 main thread never blocks.
            tauri::async_runtime::spawn(async move {
                match VoztraCore::boot(config).await {
                    Ok(core) => {
                        spawn_event_bridge(handle, core.clone());
                        core_state.set_core(core);
                    }
                    Err(err) => {
                        let msg = err.to_string();
                        error!("failed to boot VoztraCore: {msg}");
                        core_state.set_error(msg.clone());
                        let _ = handle.emit(
                            EVENT_CORE,
                            json!({
                                "type": "fatal",
                                "message": msg,
                            }),
                        );
                    }
                }
            });
            Ok(())
        })
        .build(tauri::generate_context!())
        .map_err(|err| anyhow::anyhow!("error while building tauri application: {err}"))?;

    app.run(|app_handle, event| {
        if matches!(event, RunEvent::Exit) {
            let core_state = app_handle.state::<CoreState>().inner().clone();
            if core_state.begin_shutdown()
                && let Some(core) = core_state.try_get()
            {
                tauri::async_runtime::block_on(core.shutdown());
            }
        }
    });

    Ok(())
}
