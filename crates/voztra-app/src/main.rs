//! Voztra 2.0 single binary entrypoint (`voztra`) supporting desktop mode and isolated workers.

mod bridge;
mod cli;
mod gui;
mod logging;
mod protocol_io;
mod worker_api;
mod worker_whisper;

use anyhow::Result;
use voztra_protocol::WorkerMode;
use voztra_storage::resolve_data_paths;

fn main() -> Result<()> {
    let args = cli::CliArgs::parse_from(std::env::args())?;

    if args.show_help {
        cli::print_help();
        return Ok(());
    }

    if args.show_version {
        println!("voztra {}", env!("CARGO_PKG_VERSION"));
        return Ok(());
    }

    logging::init_stderr_logging();

    let data_dir = args
        .data_dir
        .clone()
        .unwrap_or_else(|| resolve_data_paths().root);

    match args.worker {
        Some(WorkerMode::Whisper) => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(worker_whisper::run(data_dir))
        }
        Some(WorkerMode::Api) => {
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(worker_api::run(data_dir))
        }
        None => gui::run_gui(args.data_dir),
    }
}
