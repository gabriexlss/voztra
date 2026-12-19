//! Transcript serialization and export (`txt`, `srt`, `vtt`, `json`).
//!
//! Matches v1.5 formatting exactly, including integer millisecond rounding to
//! prevent carry bugs like `00:00:59,1000`.
//!
//! Note: callers must not overwrite `job.segments` if the job is still
//! `JobStatus::Running` when an export completes.

use std::fmt;
use std::path::Path;
use std::str::FromStr;

use serde::{Deserialize, Serialize};
use voztra_protocol::Segment;

use crate::atomic::write_atomic;
use crate::error::{Result, StorageError};

/// Supported transcript export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Txt,
    Srt,
    Vtt,
    Json,
}

impl ExportFormat {
    pub const ALL: [ExportFormat; 4] = [Self::Txt, Self::Srt, Self::Vtt, Self::Json];

    /// Parses a format string (case-insensitive).
    pub fn parse(raw: &str) -> Result<Self> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "txt" => Ok(Self::Txt),
            "srt" => Ok(Self::Srt),
            "vtt" => Ok(Self::Vtt),
            "json" => Ok(Self::Json),
            other => Err(StorageError::InvalidExportFormat(other.to_string())),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
        }
    }

    pub const fn extension(self) -> &'static str {
        self.as_str()
    }
}

impl fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for ExportFormat {
    type Err = StorageError;

    fn from_str(s: &str) -> Result<Self> {
        Self::parse(s)
    }
}

/// Formats seconds as `HH:MM:SS<sep>mmm` using integer milliseconds to prevent
/// rounding overflows such as `00:00:59,1000`.
pub fn format_timestamp(seconds: f64, separator: char) -> String {
    let ms = if seconds.is_finite() {
        (seconds * 1000.0).round().max(0.0) as u64
    } else {
        0
    };
    let hours = ms / 3_600_000;
    let minutes = (ms / 60_000) % 60;
    let secs = (ms / 1_000) % 60;
    let millis = ms % 1_000;
    format!("{hours:02}:{minutes:02}:{secs:02}{separator}{millis:03}")
}

/// Serializes transcript segments into the requested format matching v1.5 output.
pub fn serialize_transcript(segments: &[Segment], format: ExportFormat) -> Result<String> {
    match format {
        ExportFormat::Txt => Ok(segments
            .iter()
            .map(|s| s.text.as_str())
            .collect::<Vec<_>>()
            .join("\n")),
        ExportFormat::Json => Ok(serde_json::to_string_pretty(segments)?),
        ExportFormat::Srt => {
            let body = segments
                .iter()
                .enumerate()
                .map(|(i, s)| {
                    format!(
                        "{}\n{} --> {}\n{}\n",
                        i + 1,
                        format_timestamp(s.start, ','),
                        format_timestamp(s.end, ','),
                        s.text
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(body)
        }
        ExportFormat::Vtt => {
            let body = segments
                .iter()
                .map(|s| {
                    format!(
                        "{} --> {}\n{}\n",
                        format_timestamp(s.start, '.'),
                        format_timestamp(s.end, '.'),
                        s.text
                    )
                })
                .collect::<Vec<_>>()
                .join("\n");
            Ok(format!("WEBVTT\n\n{body}"))
        }
    }
}

/// Serializes and atomically writes transcript segments to `path`.
pub fn export_to_file(
    segments: &[Segment],
    format: ExportFormat,
    path: impl AsRef<Path>,
) -> Result<()> {
    let serialized = serialize_transcript(segments, format)?;
    write_atomic(path, &serialized)
}

#[cfg(test)]
mod tests {
    use super::*;
    use voztra_protocol::SegmentTiming;

    fn sample_segments() -> Vec<Segment> {
        vec![
            Segment {
                timing: None,
                start: 0.0,
                end: 59.9996,
                text: "Olá mundo.".to_string(),
                words: vec![],
            },
            Segment {
                timing: Some(SegmentTiming::Approximate),
                start: 3661.234,
                end: 3665.5,
                text: "Segunda linha.".to_string(),
                words: vec![],
            },
        ]
    }

    #[test]
    fn timestamp_avoids_1000ms_rollover_and_clamps_negatives() {
        assert_eq!(format_timestamp(59.9996, ','), "00:01:00,000");
        assert_eq!(format_timestamp(3599.9999, '.'), "01:00:00.000");
        assert_eq!(format_timestamp(-3.5, ','), "00:00:00,000");
        assert_eq!(format_timestamp(f64::NAN, '.'), "00:00:00.000");
        assert_eq!(format_timestamp(f64::INFINITY, ','), "00:00:00,000");
    }

    #[test]
    fn formats_txt_exact() {
        let out = serialize_transcript(&sample_segments(), ExportFormat::Txt).unwrap();
        assert_eq!(out, "Olá mundo.\nSegunda linha.");
    }

    #[test]
    fn formats_srt_exact() {
        let out = serialize_transcript(&sample_segments(), ExportFormat::Srt).unwrap();
        assert_eq!(
            out,
            "1\n00:00:00,000 --> 00:01:00,000\nOlá mundo.\n\n2\n01:01:01,234 --> 01:01:05,500\nSegunda linha.\n"
        );
    }

    #[test]
    fn formats_vtt_exact() {
        let out = serialize_transcript(&sample_segments(), ExportFormat::Vtt).unwrap();
        assert_eq!(
            out,
            "WEBVTT\n\n00:00:00.000 --> 00:01:00.000\nOlá mundo.\n\n01:01:01.234 --> 01:01:05.500\nSegunda linha.\n"
        );
    }

    #[test]
    fn formats_json_pretty_two_spaces() {
        let segments = sample_segments();
        let out = serialize_transcript(&segments, ExportFormat::Json).unwrap();
        assert!(out.starts_with("[\n  {"));
        let parsed: Vec<Segment> = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed, segments);
    }

    #[test]
    fn parses_export_format_and_rejects_unknown() {
        assert_eq!(ExportFormat::parse("SRT").unwrap(), ExportFormat::Srt);
        assert_eq!(ExportFormat::from_str("vtt").unwrap(), ExportFormat::Vtt);
        assert!(matches!(
            ExportFormat::parse("docx"),
            Err(StorageError::InvalidExportFormat(_))
        ));
    }

    #[test]
    fn export_to_file_writes_atomically() {
        let dir = tempfile::TempDir::new().unwrap();
        let out = dir.path().join("transcript.srt");
        export_to_file(&sample_segments(), ExportFormat::Srt, &out).unwrap();
        let read = std::fs::read_to_string(&out).unwrap();
        assert!(read.contains("00:01:00,000"));
    }
}
