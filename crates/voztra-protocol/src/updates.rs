//! Self-update state and user confirmation dialog contracts.

use serde::{Deserialize, Serialize};

/// Distribution mode controlling whether automatic updates are allowed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateMode {
    Installed,
    Portable,
    Manual,
    Development,
}

/// Current state of the updater state machine.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateStatus {
    #[default]
    Idle,
    Checking,
    Available,
    Current,
    Downloading,
    Downloaded,
    Installing,
    Error,
}

/// Public updater state exposed to the UI.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateState {
    pub version: String,
    pub mode: UpdateMode,
    pub data_path: String,
    pub automatic: bool,
    pub status: UpdateStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub available_version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub percent: Option<f64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub checked_at: Option<String>,
}

/// Commands issued by the user toward the updater.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum UpdateCommand {
    Check,
    Download,
    Install,
    Release,
}

/// Secret-free confirmation prompt sent from core to the main window.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfirmationRequest {
    pub id: String,
    pub title: String,
    pub description: String,
    pub action: String,
}

/// Returns `true` iff both inputs are strict `MAJOR.MINOR.PATCH` stable versions
/// and `candidate > current`.
pub fn newer_version(candidate: &str, current: &str) -> bool {
    let parse = |s: &str| -> Option<[u64; 3]> {
        let mut parts = s.split('.');
        let a = parts.next()?.parse::<u64>().ok()?;
        let b = parts.next()?.parse::<u64>().ok()?;
        let c = parts.next()?.parse::<u64>().ok()?;
        if parts.next().is_some() {
            return None;
        }
        // Reject leading '+' or non-digit characters such as "-rc1".
        if !s.bytes().all(|ch| ch.is_ascii_digit() || ch == b'.') {
            return None;
        }
        Some([a, b, c])
    };
    match (parse(candidate), parse(current)) {
        (Some(a), Some(b)) => a > b,
        _ => false,
    }
}
