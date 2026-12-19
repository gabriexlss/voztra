//! Desktop GUI entrypoint wired to `VoztraCore`, `LiveCoreBridge`, and `gpui_platform`.

use std::path::PathBuf;
use std::sync::Arc;

use anyhow::Result;
use voztra_core::{CoreConfig, VoztraCore};

use crate::bridge::LiveCoreBridge;

pub fn run_gui(data_dir: Option<PathBuf>) -> Result<()> {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()?;

    let config = CoreConfig {
        data_dir,
        ..CoreConfig::default()
    };

    let core = Arc::new(runtime.block_on(VoztraCore::boot(config))?);
    let bridge = Arc::new(LiveCoreBridge::new(core.clone(), runtime.handle().clone()));

    voztra_ui::launch_with_application(gpui_platform::application(), bridge);

    runtime.block_on(core.shutdown());
    Ok(())
}
