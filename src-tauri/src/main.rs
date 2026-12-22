// Prevents additional console window on Windows in release, DO NOT REMOVE!!
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

//! Voztra 2.0 single binary entrypoint (`voztra`) supporting desktop mode and isolated workers.

mod cli;
mod cli_transcribe;
mod logging;
mod protocol_io;
mod worker_api;
mod worker_whisper;

use anyhow::Result;
use cli::CliCommand;
use voztra_protocol::WorkerMode;
use voztra_storage::resolve_data_paths;

fn main() -> Result<()> {
    let command = CliCommand::parse_from(std::env::args())?;

    match command {
        CliCommand::Help => {
            cli::print_help();
            Ok(())
        }
        CliCommand::TranscribeHelp => {
            cli::print_transcribe_help();
            Ok(())
        }
        CliCommand::Version => {
            println!("voztra {}", env!("CARGO_PKG_VERSION"));
            Ok(())
        }
        CliCommand::Transcribe(args) => {
            if !args.quiet {
                logging::init_stderr_logging();
            }
            let data_dir = args
                .data_dir
                .clone()
                .unwrap_or_else(|| resolve_data_paths().root);
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            rt.block_on(cli_transcribe::run(args, data_dir))
        }
        CliCommand::Worker { mode, data_dir } => {
            logging::init_stderr_logging();
            let data_dir = data_dir.unwrap_or_else(|| resolve_data_paths().root);
            let rt = tokio::runtime::Builder::new_multi_thread()
                .enable_all()
                .build()?;
            match mode {
                WorkerMode::Whisper => rt.block_on(worker_whisper::run(data_dir)),
                WorkerMode::Api => rt.block_on(worker_api::run(data_dir)),
            }
        }
        CliCommand::Gui { data_dir } => {
            logging::init_stderr_logging();
            voztra_lib::run(data_dir)
        }
    }
}
