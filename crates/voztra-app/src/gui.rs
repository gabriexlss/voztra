//! Desktop GUI entrypoint placeholder (wired to `voztra-ui::run_app` during Wave 3 integration).

use std::path::PathBuf;

use anyhow::Result;

pub fn run_gui(data_dir: Option<PathBuf>) -> Result<()> {
    let dir_display = data_dir
        .as_deref()
        .map(|p| p.display().to_string())
        .unwrap_or_else(|| "<default>".to_string());
    println!(
        "Voztra {} (GUI entrypoint pending voztra-ui integration; data_dir={dir_display})",
        env!("CARGO_PKG_VERSION")
    );
    Ok(())
}
