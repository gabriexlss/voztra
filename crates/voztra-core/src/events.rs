//! Broadcast events published by [`crate::VoztraCore`] to UI subscribers.

use serde::{Deserialize, Serialize};
use voztra_protocol::{
    ApiUsageRecord, ConfirmationRequest, Metrics, ModelId, ModelQuantization, Segment, Snapshot,
    UpdateState,
};

/// Entity category targeted by a history rename request.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RenameKind {
    Request,
    Job,
}

/// High-level events emitted by `VoztraCore` over its broadcast channel.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "kebab-case")]
pub enum BackendEvent {
    Snapshot(Snapshot),
    #[serde(rename_all = "camelCase")]
    Stage {
        job_id: Option<String>,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    Segment {
        job_id: String,
        segment: Segment,
    },
    #[serde(rename_all = "camelCase")]
    Progress {
        job_id: String,
        percent: Option<f64>,
        processed: Option<f64>,
        duration: Option<f64>,
        elapsed: Option<f64>,
        speed: Option<f64>,
        eta: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    Download {
        model: ModelId,
        quantization: Option<ModelQuantization>,
        percent: f64,
        message: String,
    },
    #[serde(rename_all = "camelCase")]
    JobComplete {
        job_id: String,
        segments: Vec<Segment>,
        usage: Option<ApiUsageRecord>,
        elapsed: Option<f64>,
        duration: Option<f64>,
    },
    #[serde(rename_all = "camelCase")]
    JobCancelled {
        job_id: String,
    },
    #[serde(rename_all = "camelCase")]
    Error {
        job_id: Option<String>,
        message: String,
    },
    Metrics(Metrics),
    Update(UpdateState),
    Confirmation(ConfirmationRequest),
    #[serde(rename_all = "camelCase")]
    Notification {
        level: String,
        message: String,
    },
}
