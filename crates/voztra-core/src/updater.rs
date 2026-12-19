//! Native GitHub Releases auto-updater with strict semver comparison and SHA-256 verification.

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

use chrono::Utc;
use futures_util::StreamExt;
use reqwest::Client;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use voztra_protocol::{UpdateCommand, UpdateMode, UpdateState, UpdateStatus, newer_version};

use crate::error::{CoreError, Result};

/// Current application version embedded at compile time.
pub const CURRENT_VERSION: &str = env!("CARGO_PKG_VERSION");

/// Default GitHub Releases base URL for update manifests.
pub const DEFAULT_RELEASES_BASE_URL: &str =
    "https://github.com/gabriexlss/voztra/releases/latest/download";

/// Single downloadable release asset entry inside the update manifest.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateAsset {
    #[serde(default)]
    pub name: String,
    pub url: String,
    pub sha256: String,
    #[serde(default)]
    pub size: Option<u64>,
}

/// Platform release manifest (`latest-linux.json` / `latest-windows.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateManifest {
    pub version: String,
    #[serde(default)]
    pub tag: Option<String>,
    #[serde(default, alias = "published_at")]
    pub published_at: Option<String>,
    #[serde(default)]
    pub notes: Option<String>,
    #[serde(default, deserialize_with = "deserialize_assets")]
    pub assets: Vec<UpdateAsset>,
}

/// Extracts the final path segment of `url` (stripping query and fragment).
fn asset_name_from_url(url: &str) -> String {
    let without_frag = url.split('#').next().unwrap_or(url);
    let without_query = without_frag.split('?').next().unwrap_or(without_frag);
    without_query
        .rsplit('/')
        .next()
        .unwrap_or("")
        .trim()
        .to_string()
}

/// Accepts either an array of [`UpdateAsset`] or a keyed map (`appimage`/`deb`/`installer`/`portable`).
/// Derives `name` from the asset URL's final path segment when omitted (matching `release.yml`).
fn deserialize_assets<'de, D>(deserializer: D) -> std::result::Result<Vec<UpdateAsset>, D::Error>
where
    D: Deserializer<'de>,
{
    #[derive(Deserialize)]
    #[serde(untagged)]
    enum AssetsRepr {
        List(Vec<UpdateAsset>),
        Map(BTreeMap<String, UpdateAsset>),
    }

    let mut assets: Vec<UpdateAsset> = match AssetsRepr::deserialize(deserializer)? {
        AssetsRepr::List(list) => list,
        AssetsRepr::Map(map) => map.into_values().collect(),
    };
    for asset in &mut assets {
        if asset.name.trim().is_empty() {
            asset.name = asset_name_from_url(&asset.url);
        }
    }
    Ok(assets)
}

/// Configuration for [`NativeUpdater`].
#[derive(Debug, Clone)]
pub struct UpdateConfig {
    pub manifest_url: String,
    pub current_version: String,
    pub download_dir: PathBuf,
    pub mode: UpdateMode,
    pub data_path: String,
    pub automatic: bool,
    pub platform_hint: String,
    pub connect_timeout: Duration,
    pub request_timeout: Duration,
}

impl UpdateConfig {
    pub fn default_for(download_dir: PathBuf, data_path: String) -> Self {
        let (manifest_file, platform_hint) = default_platform_manifest();
        Self {
            manifest_url: format!("{DEFAULT_RELEASES_BASE_URL}/{manifest_file}"),
            current_version: CURRENT_VERSION.to_string(),
            download_dir,
            mode: if cfg!(debug_assertions) {
                UpdateMode::Development
            } else {
                UpdateMode::Installed
            },
            data_path,
            automatic: !cfg!(debug_assertions),
            platform_hint: platform_hint.to_string(),
            connect_timeout: Duration::from_secs(15),
            request_timeout: Duration::from_secs(120),
        }
    }
}

/// Returns `(manifest_filename, platform_hint)` for the current OS.
pub const fn default_platform_manifest() -> (&'static str, &'static str) {
    if cfg!(target_os = "windows") {
        ("latest-windows.json", "windows")
    } else {
        ("latest-linux.json", "linux")
    }
}

/// Strips an optional leading `'v'` / `'V'` from version strings before strict comparison.
pub fn normalize_version(raw: &str) -> &str {
    let trimmed = raw.trim();
    trimmed
        .strip_prefix('v')
        .or_else(|| trimmed.strip_prefix('V'))
        .unwrap_or(trimmed)
}

/// Computes lowercase hexadecimal SHA-256 of an in-memory byte slice.
pub fn sha256_hex(bytes: &[u8]) -> String {
    let digest = Sha256::digest(bytes);
    bytes_to_hex(&digest)
}

/// Computes lowercase hexadecimal SHA-256 of a file on disk.
pub fn sha256_file_hex(path: &Path) -> Result<String> {
    let mut file = File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buf)?;
        if read == 0 {
            break;
        }
        hasher.update(&buf[..read]);
    }
    Ok(bytes_to_hex(&hasher.finalize()))
}

fn bytes_to_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(HEX[(b >> 4) as usize] as char);
        out.push(HEX[(b & 0x0f) as usize] as char);
    }
    out
}

/// Validates an asset filename to prevent path traversal when saving updates.
fn sanitize_asset_name(raw: &str) -> Result<String> {
    let name = raw.trim();
    if name.is_empty()
        || name.contains('\0')
        || name.contains('/')
        || name.contains('\\')
        || name.contains("..")
        || name.starts_with('.')
    {
        return Err(CoreError::Update(format!(
            "Unsafe update asset filename: '{raw}'"
        )));
    }
    Ok(name.to_string())
}

/// Native self-updater state machine backed by GitHub Releases JSON manifests.
pub struct NativeUpdater {
    config: UpdateConfig,
    client: Client,
    state: UpdateState,
    manifest: Option<UpdateManifest>,
    downloaded_path: Option<PathBuf>,
}

impl NativeUpdater {
    pub fn new(config: UpdateConfig) -> Result<Self> {
        let client = Client::builder()
            .connect_timeout(config.connect_timeout)
            .read_timeout(config.request_timeout)
            .build()?;

        let state = UpdateState {
            version: config.current_version.clone(),
            mode: config.mode,
            data_path: config.data_path.clone(),
            automatic: config.automatic,
            status: UpdateStatus::Idle,
            available_version: None,
            percent: None,
            message: None,
            checked_at: None,
        };

        Ok(Self {
            config,
            client,
            state,
            manifest: None,
            downloaded_path: None,
        })
    }

    pub fn state(&self) -> UpdateState {
        self.state.clone()
    }

    /// Updates the automatic update preference flag and returns the updated state.
    pub fn set_automatic(&mut self, automatic: bool) -> UpdateState {
        self.config.automatic = automatic;
        self.state.automatic = automatic;
        self.state.clone()
    }

    pub fn manifest(&self) -> Option<&UpdateManifest> {
        self.manifest.as_ref()
    }

    pub fn downloaded_path(&self) -> Option<&Path> {
        self.downloaded_path.as_deref()
    }

    /// Queries the configured release manifest and compares versions using strict semver.
    pub async fn check(&mut self) -> Result<UpdateState> {
        self.state.status = UpdateStatus::Checking;
        self.state.message = None;
        self.state.percent = None;

        let response = match self.client.get(&self.config.manifest_url).send().await {
            Ok(resp) => resp,
            Err(err) => {
                self.state.status = UpdateStatus::Error;
                self.state.message = Some(format!("Failed to fetch update manifest: {err}"));
                return Err(CoreError::Http(err));
            }
        };

        if !response.status().is_success() {
            let msg = format!(
                "Update manifest returned HTTP {}",
                response.status().as_u16()
            );
            self.state.status = UpdateStatus::Error;
            self.state.message = Some(msg.clone());
            return Err(CoreError::Update(msg));
        }

        let manifest: UpdateManifest = match response.json().await {
            Ok(m) => m,
            Err(err) => {
                let msg = format!("Invalid update manifest JSON: {err}");
                self.state.status = UpdateStatus::Error;
                self.state.message = Some(msg.clone());
                return Err(CoreError::Update(msg));
            }
        };

        let candidate = normalize_version(&manifest.version);
        let current = normalize_version(&self.config.current_version);
        let checked_at = Utc::now().to_rfc3339();
        self.state.checked_at = Some(checked_at);

        if newer_version(candidate, current) {
            self.state.status = UpdateStatus::Available;
            self.state.available_version = Some(candidate.to_string());
            self.state.message = manifest.notes.clone();
            self.manifest = Some(manifest);
        } else {
            self.state.status = UpdateStatus::Current;
            self.state.available_version = None;
            self.state.message = None;
            self.manifest = Some(manifest);
        }

        Ok(self.state.clone())
    }

    /// Selects the asset matching the current platform from the latest manifest.
    pub fn select_asset(&self) -> Result<&UpdateAsset> {
        let manifest = self.manifest.as_ref().ok_or_else(|| {
            CoreError::Update("No update manifest loaded; run check first".into())
        })?;

        if manifest.assets.is_empty() {
            return Err(CoreError::Update(
                "Update manifest contains no downloadable assets".into(),
            ));
        }

        let hint = self.config.platform_hint.to_ascii_lowercase();
        manifest
            .assets
            .iter()
            .find(|a| {
                let lower = a.name.to_ascii_lowercase();
                lower.contains(&hint)
                    || (hint == "linux"
                        && (lower.ends_with(".appimage")
                            || lower.ends_with(".deb")
                            || lower.ends_with(".tar.gz")))
                    || (hint == "windows" && (lower.ends_with(".exe") || lower.ends_with(".zip")))
            })
            .or_else(|| manifest.assets.first())
            .ok_or_else(|| CoreError::Update("No matching update asset found".into()))
    }

    /// Downloads the selected release asset to a temp file and verifies its SHA-256 digest.
    pub async fn download<F>(&mut self, mut on_progress: F) -> Result<PathBuf>
    where
        F: FnMut(f64),
    {
        let asset = self.select_asset()?.clone();
        let safe_name = sanitize_asset_name(&asset.name)?;
        let expected_sha = asset.sha256.trim().to_ascii_lowercase();
        if expected_sha.len() != 64 || !expected_sha.bytes().all(|b| b.is_ascii_hexdigit()) {
            let msg = format!("Manifest asset '{safe_name}' has invalid SHA-256 checksum");
            self.state.status = UpdateStatus::Error;
            self.state.message = Some(msg.clone());
            return Err(CoreError::Update(msg));
        }

        fs::create_dir_all(&self.config.download_dir)?;
        let final_path = self.config.download_dir.join(&safe_name);
        let part_path = self.config.download_dir.join(format!("{safe_name}.part"));

        self.state.status = UpdateStatus::Downloading;
        self.state.percent = Some(0.0);
        self.state.message = None;

        let response = match self.client.get(&asset.url).send().await {
            Ok(r) => r,
            Err(err) => {
                self.state.status = UpdateStatus::Error;
                self.state.message = Some(format!("Download failed: {err}"));
                return Err(CoreError::Http(err));
            }
        };

        if !response.status().is_success() {
            let msg = format!(
                "Update download returned HTTP {}",
                response.status().as_u16()
            );
            self.state.status = UpdateStatus::Error;
            self.state.message = Some(msg.clone());
            return Err(CoreError::Update(msg));
        }

        let total = response.content_length().or(asset.size).unwrap_or(0);
        let mut file = File::create(&part_path)?;
        let mut hasher = Sha256::new();
        let mut downloaded = 0u64;
        let mut stream = response.bytes_stream();

        while let Some(chunk_res) = stream.next().await {
            let chunk = match chunk_res {
                Ok(c) => c,
                Err(err) => {
                    drop(file);
                    let _ = fs::remove_file(&part_path);
                    self.state.status = UpdateStatus::Error;
                    self.state.message = Some(format!("Download interrupted: {err}"));
                    return Err(CoreError::Http(err));
                }
            };
            file.write_all(&chunk)?;
            hasher.update(&chunk);
            downloaded = downloaded.saturating_add(chunk.len() as u64);
            if total > 0 {
                let pct = (downloaded as f64 / total as f64 * 100.0).clamp(0.0, 100.0);
                self.state.percent = Some(pct);
                on_progress(pct);
            }
        }
        file.flush()?;
        drop(file);

        let actual_sha = bytes_to_hex(&hasher.finalize());
        if actual_sha != expected_sha {
            let _ = fs::remove_file(&part_path);
            let err = CoreError::ChecksumMismatch {
                expected: expected_sha,
                actual: actual_sha,
            };
            self.state.status = UpdateStatus::Error;
            self.state.message = Some(err.to_string());
            return Err(err);
        }

        fs::rename(&part_path, &final_path)?;
        self.downloaded_path = Some(final_path.clone());
        self.state.status = UpdateStatus::Downloaded;
        self.state.percent = Some(100.0);
        self.state.message = Some(format!("Verified {safe_name}"));
        on_progress(100.0);
        Ok(final_path)
    }

    /// Transitions to `Installing` and returns the verified downloaded artifact path.
    pub fn install(&mut self) -> Result<PathBuf> {
        let Some(path) = self.downloaded_path.clone() else {
            return Err(CoreError::Update(
                "No downloaded update is ready to install".into(),
            ));
        };
        if !path.is_file() {
            return Err(CoreError::Update(format!(
                "Downloaded update file missing: {}",
                path.display()
            )));
        }
        self.state.status = UpdateStatus::Installing;
        self.state.message = Some(format!("Ready to install {}", path.display()));
        Ok(path)
    }

    /// Clears downloaded update state and removes any staged file.
    pub fn release(&mut self) {
        if let Some(path) = self.downloaded_path.take() {
            let _ = fs::remove_file(path);
        }
        self.manifest = None;
        self.state.status = UpdateStatus::Idle;
        self.state.available_version = None;
        self.state.percent = None;
        self.state.message = None;
    }

    /// Dispatches a high-level [`UpdateCommand`] against the updater state machine.
    pub async fn handle_command<F>(
        &mut self,
        cmd: UpdateCommand,
        on_progress: F,
    ) -> Result<UpdateState>
    where
        F: FnMut(f64),
    {
        match cmd {
            UpdateCommand::Check => self.check().await,
            UpdateCommand::Download => {
                self.download(on_progress).await?;
                Ok(self.state.clone())
            }
            UpdateCommand::Install => {
                self.install()?;
                Ok(self.state.clone())
            }
            UpdateCommand::Release => {
                self.release();
                Ok(self.state.clone())
            }
        }
    }
}
