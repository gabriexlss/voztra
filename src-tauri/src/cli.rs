//! CLI argument parser for `voztra` desktop mode, isolated workers, and headless transcription.

use std::path::PathBuf;

use anyhow::{Result, bail};
use voztra_protocol::{ModelId, ModelQuantization, WorkerMode};
use voztra_storage::ExportFormat;

/// Device selector accepted by `voztra transcribe --device`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeviceArg {
    Auto,
    Cpu,
    Gpu(i32),
}

impl DeviceArg {
    /// Parses `auto`, `cpu`, `gpu:<N>`, or `vulkan:<N>` (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self> {
        let trimmed = raw.trim();
        let lower = trimmed.to_ascii_lowercase();
        if lower == "auto" {
            return Ok(Self::Auto);
        }
        if lower == "cpu" {
            return Ok(Self::Cpu);
        }
        if let Some(rest) = lower
            .strip_prefix("gpu:")
            .or_else(|| lower.strip_prefix("vulkan:"))
        {
            let index: i32 = rest.parse().map_err(|_| {
                anyhow::anyhow!(
                    "invalid --device value '{trimmed}': expected 'auto', 'cpu', or 'gpu:<index>'"
                )
            })?;
            if index < 0 {
                bail!("invalid --device value '{trimmed}': GPU index must be non-negative");
            }
            return Ok(Self::Gpu(index));
        }
        bail!("invalid --device value '{trimmed}': expected 'auto', 'cpu', or 'gpu:<index>'")
    }
}

/// Parsed options for the headless `voztra transcribe` subcommand.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TranscribeArgs {
    pub input: PathBuf,
    pub format: ExportFormat,
    pub output: Option<PathBuf>,
    pub model: Option<ModelId>,
    pub quant: Option<ModelQuantization>,
    pub language: Option<String>,
    pub device: Option<DeviceArg>,
    pub threads: Option<u32>,
    pub engine: Option<String>,
    pub data_dir: Option<PathBuf>,
    pub vad: Option<bool>,
    pub quiet: bool,
    pub download: bool,
}

/// Top-level command resolved from process arguments.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CliCommand {
    Gui {
        data_dir: Option<PathBuf>,
    },
    Worker {
        mode: WorkerMode,
        data_dir: Option<PathBuf>,
    },
    Transcribe(TranscribeArgs),
    Help,
    TranscribeHelp,
    Version,
}

impl CliCommand {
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
                    let value = iter.next().ok_or_else(|| {
                        anyhow::anyhow!("--worker requires a value (whisper|api)")
                    })?;
                    worker = Some(parse_worker_mode(&value)?);
                }
                "--data-dir" => {
                    let value = next_non_empty(&mut iter, "--data-dir", "a directory path")?;
                    data_dir = Some(PathBuf::from(value));
                }
                other if other.starts_with("--worker=") => {
                    let value = &other["--worker=".len()..];
                    worker = Some(parse_worker_mode(value)?);
                }
                other if other.starts_with("--data-dir=") => {
                    let value = strip_non_empty(other, "--data-dir=", "a directory path")?;
                    data_dir = Some(PathBuf::from(value));
                }
                "transcribe" => {
                    if show_help {
                        return Ok(Self::TranscribeHelp);
                    }
                    if show_version {
                        return Ok(Self::Version);
                    }
                    if worker.is_some() {
                        bail!("cannot combine --worker with the 'transcribe' subcommand");
                    }
                    return parse_transcribe(iter, data_dir);
                }
                unknown => bail!("unexpected argument: {unknown} (try --help)"),
            }
        }

        if show_help {
            return Ok(Self::Help);
        }
        if show_version {
            return Ok(Self::Version);
        }

        Ok(match worker {
            Some(mode) => Self::Worker { mode, data_dir },
            None => Self::Gui { data_dir },
        })
    }
}

fn parse_transcribe<I>(mut iter: I, initial_data_dir: Option<PathBuf>) -> Result<CliCommand>
where
    I: Iterator<Item = String>,
{
    let mut input: Option<PathBuf> = None;
    let mut format = ExportFormat::Txt;
    let mut output: Option<PathBuf> = None;
    let mut model: Option<ModelId> = None;
    let mut quant: Option<ModelQuantization> = None;
    let mut language: Option<String> = None;
    let mut device: Option<DeviceArg> = None;
    let mut threads: Option<u32> = None;
    let mut engine: Option<String> = None;
    let mut data_dir = initial_data_dir;
    let mut vad: Option<bool> = None;
    let mut quiet = false;
    let mut download = false;
    let mut show_help = false;
    let mut after_double_dash = false;

    while let Some(arg) = iter.next() {
        if after_double_dash {
            set_positional_input(&mut input, arg)?;
            continue;
        }
        match arg.as_str() {
            "--" => after_double_dash = true,
            "-h" | "--help" => show_help = true,
            "-q" | "--quiet" => quiet = true,
            "--vad" => vad = Some(true),
            "--no-vad" => vad = Some(false),
            "--download" => download = true,
            "--format" => {
                let value = next_non_empty(&mut iter, "--format", "a format name")?;
                format = parse_export_format(&value)?;
            }
            other if other.starts_with("--format=") => {
                let value = strip_non_empty(other, "--format=", "a format name")?;
                format = parse_export_format(value)?;
            }
            "-o" | "--output" => {
                let value = next_non_empty(&mut iter, "-o/--output", "a file path")?;
                output = Some(PathBuf::from(value));
            }
            other if other.starts_with("--output=") => {
                let value = strip_non_empty(other, "--output=", "a file path")?;
                output = Some(PathBuf::from(value));
            }
            "--model" => {
                let value = next_non_empty(&mut iter, "--model", "a model identifier")?;
                model = Some(parse_model_id(&value)?);
            }
            other if other.starts_with("--model=") => {
                let value = strip_non_empty(other, "--model=", "a model identifier")?;
                model = Some(parse_model_id(value)?);
            }
            "--quant" => {
                let value = next_non_empty(&mut iter, "--quant", "a quantization tier")?;
                quant = Some(parse_quantization(&value)?);
            }
            other if other.starts_with("--quant=") => {
                let value = strip_non_empty(other, "--quant=", "a quantization tier")?;
                quant = Some(parse_quantization(value)?);
            }
            "--language" => {
                let value = next_non_empty(&mut iter, "--language", "a language code or 'auto'")?;
                language = Some(value.trim().to_string());
            }
            other if other.starts_with("--language=") => {
                let value = strip_non_empty(other, "--language=", "a language code or 'auto'")?;
                language = Some(value.trim().to_string());
            }
            "--device" => {
                let value = next_non_empty(&mut iter, "--device", "auto, cpu, or gpu:<N>")?;
                device = Some(DeviceArg::parse(&value)?);
            }
            other if other.starts_with("--device=") => {
                let value = strip_non_empty(other, "--device=", "auto, cpu, or gpu:<N>")?;
                device = Some(DeviceArg::parse(value)?);
            }
            "--threads" => {
                let value = next_non_empty(&mut iter, "--threads", "a positive integer")?;
                threads = Some(parse_threads(&value)?);
            }
            other if other.starts_with("--threads=") => {
                let value = strip_non_empty(other, "--threads=", "a positive integer")?;
                threads = Some(parse_threads(value)?);
            }
            "--engine" => {
                let value =
                    next_non_empty(&mut iter, "--engine", "'whisper' or a saved API profile ID")?;
                engine = Some(value.trim().to_string());
            }
            other if other.starts_with("--engine=") => {
                let value =
                    strip_non_empty(other, "--engine=", "'whisper' or a saved API profile ID")?;
                engine = Some(value.trim().to_string());
            }
            "--data-dir" => {
                let value = next_non_empty(&mut iter, "--data-dir", "a directory path")?;
                data_dir = Some(PathBuf::from(value));
            }
            other if other.starts_with("--data-dir=") => {
                let value = strip_non_empty(other, "--data-dir=", "a directory path")?;
                data_dir = Some(PathBuf::from(value));
            }
            flag if flag.starts_with('-') && flag != "-" => {
                bail!("unknown option for 'transcribe': {flag} (try 'voztra transcribe --help')")
            }
            positional => set_positional_input(&mut input, positional.to_string())?,
        }
    }

    if show_help {
        return Ok(CliCommand::TranscribeHelp);
    }

    let input = input.ok_or_else(|| {
        anyhow::anyhow!("missing input file for 'transcribe' (try 'voztra transcribe --help')")
    })?;

    Ok(CliCommand::Transcribe(TranscribeArgs {
        input,
        format,
        output,
        model,
        quant,
        language,
        device,
        threads,
        engine,
        data_dir,
        vad,
        quiet,
        download,
    }))
}

fn set_positional_input(slot: &mut Option<PathBuf>, value: String) -> Result<()> {
    if value.trim().is_empty() {
        bail!("input file path cannot be empty");
    }
    if slot.is_some() {
        bail!(
            "unexpected extra argument '{value}': only one input file is supported (try 'voztra transcribe --help')"
        );
    }
    *slot = Some(PathBuf::from(value));
    Ok(())
}

fn next_non_empty<I>(iter: &mut I, flag: &str, expected: &str) -> Result<String>
where
    I: Iterator<Item = String>,
{
    let value = iter
        .next()
        .ok_or_else(|| anyhow::anyhow!("{flag} requires {expected}"))?;
    if value.trim().is_empty() {
        bail!("{flag} requires non-empty {expected}");
    }
    Ok(value)
}

fn strip_non_empty<'a>(raw: &'a str, prefix: &str, expected: &str) -> Result<&'a str> {
    let value = &raw[prefix.len()..];
    if value.trim().is_empty() {
        let flag = prefix.trim_end_matches('=');
        bail!("{flag} requires non-empty {expected}");
    }
    Ok(value)
}

fn parse_worker_mode(raw: &str) -> Result<WorkerMode> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "whisper" => Ok(WorkerMode::Whisper),
        "api" => Ok(WorkerMode::Api),
        other => bail!("invalid --worker mode '{other}': expected 'whisper' or 'api'"),
    }
}

fn parse_export_format(raw: &str) -> Result<ExportFormat> {
    ExportFormat::parse(raw).map_err(|_| {
        let supported = ExportFormat::ALL
            .iter()
            .map(|f| f.as_str())
            .collect::<Vec<_>>()
            .join("|");
        anyhow::anyhow!(
            "invalid --format value '{}': expected one of {supported}",
            raw.trim()
        )
    })
}

fn parse_model_id(raw: &str) -> Result<ModelId> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        bail!("--model requires a non-empty model identifier");
    }
    let lower = trimmed.to_ascii_lowercase();
    let model = match lower.as_str() {
        "tiny" | "base" | "small" | "medium" | "large-v1" | "large-v2" | "large-v3" | "turbo"
        | "large-v3-turbo" => ModelId::parse(&lower),
        _ => ModelId::parse(trimmed),
    };
    Ok(model)
}

/// Parses a GGML quantization string (`q4_0|q5_0|q5_1|q8_0|f16`, case-insensitive).
pub fn parse_quantization(raw: &str) -> Result<ModelQuantization> {
    match raw.trim().to_ascii_lowercase().as_str() {
        "q4_0" => Ok(ModelQuantization::Q4_0),
        "q5_0" => Ok(ModelQuantization::Q5_0),
        "q5_1" => Ok(ModelQuantization::Q5_1),
        "q8_0" => Ok(ModelQuantization::Q8_0),
        "f16" | "float16" => Ok(ModelQuantization::F16),
        other => {
            bail!("invalid --quant value '{other}': expected one of q4_0, q5_0, q5_1, q8_0, f16")
        }
    }
}

fn parse_threads(raw: &str) -> Result<u32> {
    let trimmed = raw.trim();
    let value: u32 = trimmed
        .parse()
        .map_err(|_| anyhow::anyhow!("invalid --threads value '{trimmed}': expected >= 1"))?;
    if value < 1 {
        bail!("invalid --threads value '{trimmed}': expected >= 1");
    }
    Ok(value)
}

pub fn print_help() {
    println!(
        "voztra {version}\n\
         \n\
         USAGE:\n\
         \x20   voztra [OPTIONS]\n\
         \x20   voztra [OPTIONS] transcribe <FILE> [TRANSCRIBE OPTIONS]\n\
         \n\
         COMMANDS:\n\
         \x20   transcribe <FILE>        Transcribe an audio file headlessly without starting the GUI\n\
         \n\
         OPTIONS:\n\
         \x20   --worker <whisper|api>   Run as an isolated NDJSON transcription worker\n\
         \x20   --data-dir <PATH>        Override the Voztra data directory\n\
         \x20   -V, --version            Print version information\n\
         \x20   -h, --help               Print this help message\n\
         \n\
         Run 'voztra transcribe --help' for headless transcription options.",
        version = env!("CARGO_PKG_VERSION")
    );
}

pub fn print_transcribe_help() {
    let formats = ExportFormat::ALL
        .iter()
        .map(|f| f.as_str())
        .collect::<Vec<_>>()
        .join("|");
    println!(
        "voztra transcribe {version}\n\
         \n\
         Transcribe an audio file headlessly without initializing GTK/WebView.\n\
         Transcript output goes to stdout (unless --output is set); progress and errors go to stderr.\n\
         \n\
         USAGE:\n\
         \x20   voztra [--data-dir <PATH>] transcribe <FILE> [OPTIONS]\n\
         \n\
         ARGS:\n\
         \x20   <FILE>                          Input audio file path\n\
         \n\
         OPTIONS:\n\
         \x20   --format <{formats}>  Output format (default: txt)\n\
         \x20   -o, --output <PATH>             Write transcript atomically to PATH instead of stdout\n\
         \x20   --model <ID>                    Whisper model (tiny, base, small, medium, large-v3, large-v3-turbo, or custom)\n\
         \x20   --quant <q4_0|q5_0|q5_1|q8_0|f16>\n\
         \x20                                   GGML quantization tier (default: settings/catalog)\n\
         \x20   --language <CODE|auto>          Spoken language code or 'auto' (default: settings/auto)\n\
         \x20   --device <auto|cpu|gpu:N>       Compute device selection (default: settings/cpu)\n\
         \x20   --threads <N>                   CPU inference threads (>= 1, default: settings/auto)\n\
         \x20   --engine <whisper|PROFILE_ID>   Local 'whisper' (default) or saved remote API profile ID\n\
         \x20   --vad                           Enable Voice Activity Detection segmentation\n\
         \x20   --no-vad                        Disable Voice Activity Detection segmentation\n\
         \x20   --download                      Download missing local Whisper model (disabled by default)\n\
         \x20   --data-dir <PATH>               Override the Voztra data directory\n\
         \x20   -q, --quiet                     Suppress progress and stage messages on stderr\n\
         \x20   -h, --help                      Print this help message",
        version = env!("CARGO_PKG_VERSION")
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(args: &[&str]) -> Result<CliCommand> {
        let mut full = vec!["voztra"];
        full.extend_from_slice(args);
        CliCommand::parse_from(full)
    }

    #[test]
    fn preserves_top_level_modes() {
        assert_eq!(parse(&[]).unwrap(), CliCommand::Gui { data_dir: None });
        assert_eq!(
            parse(&["--data-dir", "/tmp/voztra"]).unwrap(),
            CliCommand::Gui {
                data_dir: Some(PathBuf::from("/tmp/voztra"))
            }
        );
        assert_eq!(
            parse(&["--worker", "whisper"]).unwrap(),
            CliCommand::Worker {
                mode: WorkerMode::Whisper,
                data_dir: None
            }
        );
        assert_eq!(
            parse(&["--worker=api", "--data-dir=/tmp/data"]).unwrap(),
            CliCommand::Worker {
                mode: WorkerMode::Api,
                data_dir: Some(PathBuf::from("/tmp/data"))
            }
        );
        assert_eq!(parse(&["--version"]).unwrap(), CliCommand::Version);
        assert_eq!(parse(&["-V"]).unwrap(), CliCommand::Version);
        assert_eq!(parse(&["--help"]).unwrap(), CliCommand::Help);
        assert_eq!(parse(&["-h"]).unwrap(), CliCommand::Help);
        assert_eq!(
            parse(&["--data-dir", "/x", "--help"]).unwrap(),
            CliCommand::Help
        );
    }

    #[test]
    fn parses_transcribe_help_and_defaults() {
        assert_eq!(
            parse(&["transcribe", "--help"]).unwrap(),
            CliCommand::TranscribeHelp
        );
        assert_eq!(
            parse(&["transcribe", "-h"]).unwrap(),
            CliCommand::TranscribeHelp
        );
        assert_eq!(
            parse(&["--data-dir", "/tmp/d", "transcribe", "--help"]).unwrap(),
            CliCommand::TranscribeHelp
        );
        assert_eq!(
            parse(&["transcribe", "audio.wav", "--help"]).unwrap(),
            CliCommand::TranscribeHelp
        );

        let cmd = parse(&["transcribe", "audio.wav"]).unwrap();
        assert_eq!(
            cmd,
            CliCommand::Transcribe(TranscribeArgs {
                input: PathBuf::from("audio.wav"),
                format: ExportFormat::Txt,
                output: None,
                model: None,
                quant: None,
                language: None,
                device: None,
                threads: None,
                engine: None,
                data_dir: None,
                vad: None,
                quiet: false,
                download: false,
            })
        );
    }

    #[test]
    fn parses_all_export_formats() {
        for (raw, expected) in [
            ("txt", ExportFormat::Txt),
            ("TXT", ExportFormat::Txt),
            ("srt", ExportFormat::Srt),
            ("vtt", ExportFormat::Vtt),
            ("json", ExportFormat::Json),
        ] {
            let cmd = parse(&["transcribe", "clip.mp3", "--format", raw]).unwrap();
            match cmd {
                CliCommand::Transcribe(args) => assert_eq!(args.format, expected),
                other => panic!("expected Transcribe, got {other:?}"),
            }
        }
    }

    #[test]
    fn parses_all_transcribe_flags_and_data_dir_composition() {
        let cmd = parse(&[
            "--data-dir",
            "/before",
            "transcribe",
            "meeting.wav",
            "--format=srt",
            "-o",
            "out.srt",
            "--model",
            "large-v3-turbo",
            "--quant",
            "q5_0",
            "--language",
            "pt",
            "--device",
            "gpu:1",
            "--threads",
            "6",
            "--engine",
            "my-openai",
            "--no-vad",
            "--quiet",
            "--download",
        ])
        .unwrap();

        assert_eq!(
            cmd,
            CliCommand::Transcribe(TranscribeArgs {
                input: PathBuf::from("meeting.wav"),
                format: ExportFormat::Srt,
                output: Some(PathBuf::from("out.srt")),
                model: Some(ModelId::Turbo),
                quant: Some(ModelQuantization::Q5_0),
                language: Some("pt".to_string()),
                device: Some(DeviceArg::Gpu(1)),
                threads: Some(6),
                engine: Some("my-openai".to_string()),
                data_dir: Some(PathBuf::from("/before")),
                vad: Some(false),
                quiet: true,
                download: true,
            })
        );

        let cmd2 = parse(&[
            "transcribe",
            "--output=out.json",
            "--model=SMALL",
            "--quant=f16",
            "--language=auto",
            "--device=auto",
            "--threads=4",
            "--engine=whisper",
            "--no-vad",
            "--vad",
            "-q",
            "--data-dir=/after",
            "--",
            "-leading-dash.wav",
        ])
        .unwrap();

        assert_eq!(
            cmd2,
            CliCommand::Transcribe(TranscribeArgs {
                input: PathBuf::from("-leading-dash.wav"),
                format: ExportFormat::Txt,
                output: Some(PathBuf::from("out.json")),
                model: Some(ModelId::Small),
                quant: Some(ModelQuantization::F16),
                language: Some("auto".to_string()),
                device: Some(DeviceArg::Auto),
                threads: Some(4),
                engine: Some("whisper".to_string()),
                data_dir: Some(PathBuf::from("/after")),
                vad: Some(true),
                quiet: true,
                download: false,
            })
        );
    }

    #[test]
    fn parses_device_aliases_and_rejects_invalid_values() {
        assert_eq!(DeviceArg::parse("AUTO").unwrap(), DeviceArg::Auto);
        assert_eq!(DeviceArg::parse("cpu").unwrap(), DeviceArg::Cpu);
        assert_eq!(DeviceArg::parse("gpu:0").unwrap(), DeviceArg::Gpu(0));
        assert_eq!(DeviceArg::parse("vulkan:2").unwrap(), DeviceArg::Gpu(2));
        assert!(DeviceArg::parse("gpu:-1").is_err());
        assert!(DeviceArg::parse("gpu:abc").is_err());
        assert!(DeviceArg::parse("cuda:0").is_err());
    }

    #[test]
    fn rejects_invalid_arguments() {
        assert!(parse(&["--worker"]).is_err());
        assert!(parse(&["--worker", "bad"]).is_err());
        assert!(parse(&["--worker", "whisper", "transcribe", "a.wav"]).is_err());
        assert!(parse(&["--data-dir", ""]).is_err());
        assert!(parse(&["--unknown"]).is_err());

        assert!(parse(&["transcribe"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "b.wav"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--format", "unknown"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--format"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--output"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--output="]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--model", ""]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--quant", "q2_k"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--language", " "]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--device", "tpu:0"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--threads", "0"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--threads", "many"]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--engine", ""]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--data-dir="]).is_err());
        assert!(parse(&["transcribe", "a.wav", "--bogus"]).is_err());
    }
}
