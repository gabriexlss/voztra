//! NDJSON protocol between `voztra-core` and isolated worker processes.

use serde::{Deserialize, Serialize};

use crate::engines::{EngineProfile, EngineTest, RemoteModel};
use crate::types::{
    ApiUsageRecord, Device, GpuMetrics, ModelEntry, ModelId, ModelQuantization, Options, Segment,
};

/// Isolated worker process specialization.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkerMode {
    Whisper,
    Api,
}

impl WorkerMode {
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Whisper => "whisper",
            Self::Api => "api",
        }
    }
}

/// Commands sent from `voztra-core` to an isolated worker over NDJSON stdin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum WorkerCommand {
    #[serde(rename_all = "camelCase")]
    Start {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        audio_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        options: Option<Options>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        profile: Option<EngineProfile>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<String>,
        #[serde(default)]
        microphone: bool,
    },
    #[serde(rename_all = "camelCase")]
    Cancel {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    LiveFrame {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
        audio: String,
    },
    #[serde(rename_all = "camelCase")]
    LiveEnd {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Load {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        options: Options,
    },
    #[serde(rename_all = "camelCase")]
    Unload {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Catalog {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    Metadata {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        model: ModelId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<ModelQuantization>,
    },
    #[serde(rename_all = "camelCase")]
    Download {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        model: ModelId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<ModelQuantization>,
    },
    #[serde(rename_all = "camelCase")]
    Delete {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        model: ModelId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<ModelQuantization>,
    },
    #[serde(rename_all = "camelCase")]
    Benchmark {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
    },
    #[serde(rename_all = "camelCase")]
    ApiTest {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        profile: EngineProfile,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    ApiModels {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        profile: EngineProfile,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        api_key: Option<String>,
    },
}

impl WorkerCommand {
    /// Returns the correlation `request_id` attached to this command, if any.
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Start { request_id, .. }
            | Self::Cancel { request_id, .. }
            | Self::LiveFrame { request_id, .. }
            | Self::LiveEnd { request_id, .. }
            | Self::Load { request_id, .. }
            | Self::Unload { request_id, .. }
            | Self::Catalog { request_id, .. }
            | Self::Metadata { request_id, .. }
            | Self::Download { request_id, .. }
            | Self::Delete { request_id, .. }
            | Self::Benchmark { request_id, .. }
            | Self::ApiTest { request_id, .. }
            | Self::ApiModels { request_id, .. } => request_id.as_deref(),
        }
    }

    /// Returns the worker `generation` attached to this command, if any.
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Start { generation, .. }
            | Self::Cancel { generation, .. }
            | Self::LiveFrame { generation, .. }
            | Self::LiveEnd { generation, .. }
            | Self::Load { generation, .. }
            | Self::Unload { generation, .. }
            | Self::Catalog { generation, .. }
            | Self::Metadata { generation, .. }
            | Self::Download { generation, .. }
            | Self::Delete { generation, .. }
            | Self::Benchmark { generation, .. }
            | Self::ApiTest { generation, .. }
            | Self::ApiModels { generation, .. } => *generation,
        }
    }
}

/// Events emitted by an isolated worker over NDJSON stdout.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum WorkerEvent {
    #[serde(rename_all = "camelCase")]
    Ready {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        #[serde(default)]
        devices: Vec<Device>,
        #[serde(default)]
        threads: u32,
        #[serde(default)]
        cpu_name: String,
        #[serde(default)]
        total_ram: u64,
        #[serde(default)]
        models: Vec<ModelEntry>,
    },
    #[serde(rename_all = "camelCase")]
    Response {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        ok: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        result: Option<serde_json::Value>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        message: Option<String>,
    },
    #[serde(rename_all = "camelCase")]
    Stage {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Segment {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
        segment: Segment,
    },
    #[serde(rename_all = "camelCase")]
    Progress {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        percent: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        processed: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        speed: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eta: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Download {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        model: ModelId,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        quantization: Option<ModelQuantization>,
        percent: f64,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Complete {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
        #[serde(default)]
        segments: Vec<Segment>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<ApiUsageRecord>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        elapsed: Option<f64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        duration: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Cancelled {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        job_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        job_id: Option<String>,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Metrics {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        cpu: f64,
        app_cpu: f64,
        ram: u64,
        total_ram: u64,
        app_ram: u64,
        core_ram: u64,
        #[serde(default)]
        gpus: Vec<GpuMetrics>,
    },
    #[serde(rename_all = "camelCase")]
    ApiModelsResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        models: Vec<RemoteModel>,
    },
    #[serde(rename_all = "camelCase")]
    ApiTestResult {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        request_id: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        generation: Option<u64>,
        test: EngineTest,
    },
}

impl WorkerEvent {
    /// Returns the correlation `request_id` attached to this event, if any.
    pub fn request_id(&self) -> Option<&str> {
        match self {
            Self::Ready { .. } | Self::Metrics { .. } => None,
            Self::Response { request_id, .. }
            | Self::Stage { request_id, .. }
            | Self::Segment { request_id, .. }
            | Self::Progress { request_id, .. }
            | Self::Download { request_id, .. }
            | Self::Complete { request_id, .. }
            | Self::Cancelled { request_id, .. }
            | Self::Error { request_id, .. }
            | Self::ApiModelsResult { request_id, .. }
            | Self::ApiTestResult { request_id, .. } => request_id.as_deref(),
        }
    }

    /// Returns the worker `generation` attached to this event, if any.
    pub fn generation(&self) -> Option<u64> {
        match self {
            Self::Ready { generation, .. }
            | Self::Response { generation, .. }
            | Self::Stage { generation, .. }
            | Self::Segment { generation, .. }
            | Self::Progress { generation, .. }
            | Self::Download { generation, .. }
            | Self::Complete { generation, .. }
            | Self::Cancelled { generation, .. }
            | Self::Error { generation, .. }
            | Self::Metrics { generation, .. }
            | Self::ApiModelsResult { generation, .. }
            | Self::ApiTestResult { generation, .. } => *generation,
        }
    }
}
