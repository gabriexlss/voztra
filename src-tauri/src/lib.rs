//! Voztra 2.0 Tauri v2 desktop application bootstrap.
//!
//! Wave T1 (`tauri-backend`) registers full `VoztraCore` Tauri commands and event streaming here.

use std::path::PathBuf;

use anyhow::Result;

/// Optional `--data-dir` override passed from `main.rs` before Tauri startup.
#[derive(Debug, Clone)]
pub struct AppDataDir(pub Option<PathBuf>);

/// Launches the Tauri v2 desktop window with core plugins registered.
pub fn run(data_dir: Option<PathBuf>) -> Result<()> {
    tauri::Builder::default()
        .manage(AppDataDir(data_dir))
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_opener::init())
        .run(tauri::generate_context!())
        .map_err(|err| anyhow::anyhow!("error while running tauri application: {err}"))
}
