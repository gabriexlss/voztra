//! Core transcription, model, hardware, job, and snapshot domain types.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer};

use crate::engines::EngineProfile;

/// Known Whisper model families plus custom imported GGML models.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum ModelId {
    Tiny,
    Base,
    Small,
    Medium,
    LargeV1,
    LargeV2,
    LargeV3,
    Turbo,
    Custom(String),
}

impl ModelId {
    /// All built-in catalog model IDs ordered roughly lightest to heaviest.
    pub const BUILTIN: [ModelId; 8] = [
        Self::Tiny,
        Self::Base,
        Self::Small,
        Self::Medium,
        Self::LargeV1,
        Self::LargeV2,
        Self::LargeV3,
        Self::Turbo,
    ];

    /// Parses a model identifier string, treating unknown values as [`ModelId::Custom`].
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "tiny" => Self::Tiny,
            "base" => Self::Base,
            "small" => Self::Small,
            "medium" => Self::Medium,
            "large-v1" => Self::LargeV1,
            "large-v2" => Self::LargeV2,
            "large-v3" => Self::LargeV3,
            "turbo" | "large-v3-turbo" => Self::Turbo,
            other => Self::Custom(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Tiny => "tiny",
            Self::Base => "base",
            Self::Small => "small",
            Self::Medium => "medium",
            Self::LargeV1 => "large-v1",
            Self::LargeV2 => "large-v2",
            Self::LargeV3 => "large-v3",
            Self::Turbo => "turbo",
            Self::Custom(name) => name.as_str(),
        }
    }

    pub fn is_custom(&self) -> bool {
        matches!(self, Self::Custom(_))
    }
}

impl fmt::Display for ModelId {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl From<&str> for ModelId {
    fn from(value: &str) -> Self {
        Self::parse(value)
    }
}

impl From<String> for ModelId {
    fn from(value: String) -> Self {
        Self::parse(&value)
    }
}

impl Serialize for ModelId {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for ModelId {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw))
    }
}

/// GGML model quantization ordered lightest -> heaviest for the UI effort/weight slider.
#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize, Default,
)]
#[serde(rename_all = "snake_case")]
pub enum ModelQuantization {
    Q4_0,
    Q5_0,
    Q5_1,
    #[default]
    Q8_0,
    F16,
}

impl ModelQuantization {
    /// Ordered from lightest/fastest (`Q4_0`) to heaviest/highest fidelity (`F16`).
    pub const ALL: [ModelQuantization; 5] =
        [Self::Q4_0, Self::Q5_0, Self::Q5_1, Self::Q8_0, Self::F16];

    /// Stable lowercase identifier used in serialization and filenames.
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Q4_0 => "q4_0",
            Self::Q5_0 => "q5_0",
            Self::Q5_1 => "q5_1",
            Self::Q8_0 => "q8_0",
            Self::F16 => "f16",
        }
    }

    /// Short human-readable label for badges and selectors.
    pub const fn label(self) -> &'static str {
        match self {
            Self::Q4_0 => "Q4_0",
            Self::Q5_0 => "Q5_0",
            Self::Q5_1 => "Q5_1",
            Self::Q8_0 => "Q8_0",
            Self::F16 => "F16",
        }
    }

    /// Zero-based slider position (`0` = lightest, `4` = heaviest).
    pub const fn weight_rank(self) -> u8 {
        match self {
            Self::Q4_0 => 0,
            Self::Q5_0 => 1,
            Self::Q5_1 => 2,
            Self::Q8_0 => 3,
            Self::F16 => 4,
        }
    }

    /// Approximate disk/memory size multiplier relative to `F16` (`1.0`).
    pub const fn size_multiplier(self) -> f64 {
        match self {
            Self::Q4_0 => 0.28,
            Self::Q5_0 => 0.34,
            Self::Q5_1 => 0.37,
            Self::Q8_0 => 0.54,
            Self::F16 => 1.0,
        }
    }

    /// i18n key for the quantization short label.
    pub const fn label_key(self) -> &'static str {
        match self {
            Self::Q4_0 => "model.quant.q4_0",
            Self::Q5_0 => "model.quant.q5_0",
            Self::Q5_1 => "model.quant.q5_1",
            Self::Q8_0 => "model.quant.q8_0",
            Self::F16 => "model.quant.f16",
        }
    }

    /// i18n key for the quantization description shown under the weight slider.
    pub const fn description_key(self) -> &'static str {
        match self {
            Self::Q4_0 => "model.quant.q4_0.desc",
            Self::Q5_0 => "model.quant.q5_0.desc",
            Self::Q5_1 => "model.quant.q5_1.desc",
            Self::Q8_0 => "model.quant.q8_0.desc",
            Self::F16 => "model.quant.f16.desc",
        }
    }

    /// GGML filename suffix (e.g., `"-q8_0"`, or `""` for unquantized F16).
    pub const fn ggml_suffix(self) -> &'static str {
        match self {
            Self::Q4_0 => "-q4_0",
            Self::Q5_0 => "-q5_0",
            Self::Q5_1 => "-q5_1",
            Self::Q8_0 => "-q8_0",
            Self::F16 => "",
        }
    }

    /// Converts a zero-based slider rank (`0..=4`) into a quantization.
    pub const fn from_rank(rank: u8) -> Option<Self> {
        match rank {
            0 => Some(Self::Q4_0),
            1 => Some(Self::Q5_0),
            2 => Some(Self::Q5_1),
            3 => Some(Self::Q8_0),
            4 => Some(Self::F16),
            _ => None,
        }
    }
}

impl fmt::Display for ModelQuantization {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.label())
    }
}

/// Transcription runtime options.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Options {
    pub model: ModelId,
    pub device: String,
    pub compute_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub quantization: Option<ModelQuantization>,
    pub language: String,
    pub threads: u32,
    pub vad: bool,
}

impl Default for Options {
    fn default() -> Self {
        let quantization = ModelQuantization::Q8_0;
        Self {
            model: ModelId::Small,
            device: "cpu".to_string(),
            compute_type: quantization.as_str().to_string(),
            quantization: Some(quantization),
            language: "auto".to_string(),
            threads: 4,
            vad: true,
        }
    }
}

/// Precision provenance for segment timestamps.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum SegmentTiming {
    Approximate,
    Provider,
}

/// Word-level timing metadata inside a transcribed segment.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WordTimestamp {
    pub word: String,
    pub start: f64,
    pub end: f64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub probability: Option<f32>,
}

/// A transcribed audio segment with optional word-level timestamps.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Segment {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub timing: Option<SegmentTiming>,
    pub start: f64,
    pub end: f64,
    pub text: String,
    #[serde(default)]
    pub words: Vec<WordTimestamp>,
}

/// Imported audio file descriptor.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioFile {
    pub id: String,
    pub name: String,
    pub path: String,
}

/// Hardware device category.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum DeviceKind {
    #[default]
    Cpu,
    Gpu,
    Other,
}

/// Compute device capability reported by telemetry/whisper workers (CPU + Vulkan GPU adapters).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub compute_types: Vec<String>,
    #[serde(default)]
    pub kind: DeviceKind,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub backend: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub vram_free: Option<u64>,
}

/// Per-GPU live utilization and VRAM metrics.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct GpuMetrics {
    pub index: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    pub usage: f64,
    pub used: u64,
    pub total: u64,
    pub app_used: Option<u64>,
    pub app_usage: Option<f64>,
}

/// System and application resource telemetry snapshot.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Metrics {
    pub cpu: f64,
    pub app_cpu: f64,
    pub ram: u64,
    pub total_ram: u64,
    pub app_ram: u64,
    pub core_ram: u64,
    pub memory_kind: String,
    pub gpus: Vec<GpuMetrics>,
}

/// Lifecycle status of a transcription job.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum JobStatus {
    Queued,
    Running,
    Complete,
    Cancelled,
    Error,
    Interrupted,
}

/// Post-processing transform applied to transcripts (Stage B ready).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum PostProcessMode {
    Summary,
    MeetingMinutes,
    GrammarPolish,
    Custom(String),
}

impl PostProcessMode {
    pub fn parse(raw: &str) -> Self {
        match raw.trim() {
            "summary" => Self::Summary,
            "meeting-minutes" | "meeting_minutes" => Self::MeetingMinutes,
            "grammar-polish" | "grammar_polish" => Self::GrammarPolish,
            other => Self::Custom(other.to_string()),
        }
    }

    pub fn as_str(&self) -> &str {
        match self {
            Self::Summary => "summary",
            Self::MeetingMinutes => "meeting-minutes",
            Self::GrammarPolish => "grammar-polish",
            Self::Custom(name) => name.as_str(),
        }
    }
}

impl fmt::Display for PostProcessMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl Serialize for PostProcessMode {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_str(self.as_str())
    }
}

impl<'de> Deserialize<'de> for PostProcessMode {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let raw = String::deserialize(deserializer)?;
        Ok(Self::parse(&raw))
    }
}

/// Token/audio usage and cost accounting record for remote API calls.
#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ApiUsageRecord {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub input_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_tokens: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub audio_seconds: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub estimated_cost_usd: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub model: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raw: Option<serde_json::Value>,
}

/// A single audio transcription job.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub request_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub display_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<EngineProfile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub usage: Option<ApiUsageRecord>,
    #[serde(default)]
    pub microphone: bool,
    pub file: AudioFile,
    pub options: Options,
    pub segments: Vec<Segment>,
    pub status: JobStatus,
    pub created_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_process_mode: Option<PostProcessMode>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub post_processed_text: Option<String>,
}

/// Group of one or more jobs created together in a single user request.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TranscriptionRequest {
    pub id: String,
    pub title: String,
    pub created_at: String,
    pub job_ids: Vec<String>,
}

/// Installation status for a specific GGML quantization of a model.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct QuantizationStatus {
    pub quantization: ModelQuantization,
    pub installed: bool,
    pub partial: bool,
    pub bytes: u64,
    pub download_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
}

/// Catalog entry for a local Whisper model with per-quantization status.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ModelEntry {
    pub name: String,
    pub id: ModelId,
    pub bytes: u64,
    pub installed: bool,
    pub partial: bool,
    pub download_bytes: u64,
    pub estimated: bool,
    #[serde(default)]
    pub custom: bool,
    #[serde(default)]
    pub quantizations: Vec<QuantizationStatus>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Local benchmark result measured on the bundled `benchmark.wav` clip.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct BenchmarkResult {
    pub duration: f64,
    pub elapsed: f64,
    pub speed: f64,
    pub peak_ram: u64,
    pub options: Options,
}

/// Recorded peak memory and optional benchmark telemetry for a model/device pair.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Observation {
    pub model: ModelId,
    pub device: String,
    pub compute_type: String,
    pub peak_ram: u64,
    pub last_ram: u64,
    pub date: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub benchmark: Option<BenchmarkResult>,
}

/// Local model residency state inside the Whisper worker.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelState {
    #[default]
    Unloaded,
    Loading,
    Loaded,
    Unloading,
}

/// Operations requested against the local model catalog / residency manager.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ModelAction {
    Load,
    Unload,
    Download,
    Delete,
    Catalog,
    Metadata,
    Benchmark,
}

/// Full UI-facing application snapshot emitted by `voztra-core`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engines: Option<crate::engines::EngineState>,
    pub requests: Vec<TranscriptionRequest>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_job_id: Option<String>,
    pub model_state: ModelState,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub loaded: Option<Options>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub operation_model: Option<String>,
    pub models: Vec<ModelEntry>,
    pub observations: Vec<Observation>,
    pub cpu_name: String,
    pub total_ram: u64,
    pub ready: bool,
    pub devices: Vec<Device>,
    pub threads: u32,
    pub jobs: Vec<Job>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
}

/// Error returned when parsing an unsupported export format string.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ParseExportFormatError(pub String);

impl fmt::Display for ParseExportFormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Invalid export format: {}", self.0)
    }
}

impl std::error::Error for ParseExportFormatError {}

/// Supported transcript export formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExportFormat {
    Txt,
    Srt,
    Vtt,
    Json,
    Md,
    Docx,
    Csv,
}

impl ExportFormat {
    /// All supported export formats in canonical UI display order.
    pub const ALL: [ExportFormat; 7] = [
        Self::Txt,
        Self::Srt,
        Self::Vtt,
        Self::Json,
        Self::Md,
        Self::Docx,
        Self::Csv,
    ];

    /// Parses a format string (case-insensitive, accepts `"markdown"` alias).
    pub fn parse(raw: &str) -> Result<Self, ParseExportFormatError> {
        match raw.trim().to_ascii_lowercase().as_str() {
            "txt" => Ok(Self::Txt),
            "srt" => Ok(Self::Srt),
            "vtt" => Ok(Self::Vtt),
            "json" => Ok(Self::Json),
            "md" | "markdown" => Ok(Self::Md),
            "docx" => Ok(Self::Docx),
            "csv" => Ok(Self::Csv),
            other => Err(ParseExportFormatError(other.to_string())),
        }
    }

    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Txt => "txt",
            Self::Srt => "srt",
            Self::Vtt => "vtt",
            Self::Json => "json",
            Self::Md => "md",
            Self::Docx => "docx",
            Self::Csv => "csv",
        }
    }

    pub const fn extension(self) -> &'static str {
        self.as_str()
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::Txt => "TXT",
            Self::Srt => "SRT",
            Self::Vtt => "VTT",
            Self::Json => "JSON",
            Self::Md => "MD",
            Self::Docx => "DOCX",
            Self::Csv => "CSV",
        }
    }

    /// Human-readable file dialog filter label (e.g. `"Markdown (.md)"`).
    pub const fn filter_name(self) -> &'static str {
        match self {
            Self::Txt => "Text (.txt)",
            Self::Srt => "SubRip (.srt)",
            Self::Vtt => "WebVTT (.vtt)",
            Self::Json => "JSON (.json)",
            Self::Md => "Markdown (.md)",
            Self::Docx => "Word Document (.docx)",
            Self::Csv => "CSV (.csv)",
        }
    }

    /// Returns `true` for binary container formats such as `.docx`.
    pub const fn is_binary(self) -> bool {
        matches!(self, Self::Docx)
    }
}

impl fmt::Display for ExportFormat {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl std::str::FromStr for ExportFormat {
    type Err = ParseExportFormatError;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        Self::parse(s)
    }
}

#[cfg(test)]
mod export_format_tests {
    use super::*;

    #[test]
    fn export_format_serde_and_parse_roundtrip() {
        for format in ExportFormat::ALL {
            let json = serde_json::to_string(&format).unwrap();
            assert_eq!(json, format!("\"{}\"", format.as_str()));
            let back: ExportFormat = serde_json::from_str(&json).unwrap();
            assert_eq!(back, format);
            assert_eq!(ExportFormat::parse(format.as_str()).unwrap(), format);
            assert_eq!(
                ExportFormat::parse(&format.as_str().to_ascii_uppercase()).unwrap(),
                format
            );
            assert_eq!(format.to_string(), format.as_str());
            assert_eq!(format.extension(), format.as_str());
        }
        assert_eq!(ExportFormat::parse("markdown").unwrap(), ExportFormat::Md);
        assert!(ExportFormat::Docx.is_binary());
        assert!(!ExportFormat::Md.is_binary());
        assert!(!ExportFormat::Csv.is_binary());
        assert!(ExportFormat::parse("pdf").is_err());
    }
}
