//! Minimal CLI argument parser for `voztra` (`--version`, `--worker`, `--data-dir`, `--help`).

use std::path::PathBuf;

use anyhow::{Result, bail};
use voztra_protocol::WorkerMode;

/// Parsed top-level command line arguments for the `voztra` binary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CliArgs {
    pub worker: Option<WorkerMode>,
    pub data_dir: Option<PathBuf>,
    pub show_version: bool,
    pub show_help: bool,
}

impl CliArgs {
    pub fn parse_from<I, S>(args: I) -> Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        let mut iter = args.into_iter().map(Into::into);
        // Skip argv[0].
        let _ = iter.next();

        let mut worker = None;
        let mut data_dir = None;
        let mut show_version = false;
        let mut show_help = false;

        while let Some(arg) = iter.next() {
            match arg.as_str() {
                "-V" | "--version" => show_version = true,
                "-h" | "--help" => show_help = true,
                "--worker" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--worker requires a value (whisper|api)"))?;
                    worker = Some(parse_worker_mode(&value)?);
                }
                "--data-dir" => {
                    let value = iter
                        .next()
                        .ok_or_else(|| anyhow::anyhow!("--data-dir requires a directory path"))?;
                    data_dir = Some(PathBuf::from(value));
                }
                other if other.starts_with("--worker=") => {
                    let value = &other["--worker=".len()..];
                    worker = Some(parse_worker_mode(value)?);
                }
                other if other.starts_with("--data-dir=") => {
                    let value = &other["--data-dir=".len()..];
                    if value.is_empty() {
                        bail!("--data-dir requires a non-empty directory path");
                    }
                    data_dir = Some(PathBuf::from(value));
                }
                unknown => bail!("unexpected argument: {unknown} (try --help)"),
            }
        }

        Ok(Self {
            worker,
            data_dir,
            show_version,
            show_help,
        })
    }
}

fn parse_worker_mode(raw: &str) -> Result<WorkerMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "whisper" => Ok(WorkerMode::Whisper),
        "api" => Ok(WorkerMode::Api),
        other => bail!("invalid --worker mode '{other}': expected 'whisper' or 'api'"),
    }
}

pub fn print_help() {
    println!(
        "voztra {version}\n\
         \n\
         USAGE:\n\
         \x20   voztra [OPTIONS]\n\
         \n\
         OPTIONS:\n\
         \x20   --worker <whisper|api>   Run as an isolated NDJSON transcription worker\n\
         \x20   --data-dir <PATH>        Override the Voztra data directory\n\
         \x20   -V, --version            Print version information\n\
         \x20   -h, --help               Print this help message",
        version = env!("CARGO_PKG_VERSION")
    );
}
