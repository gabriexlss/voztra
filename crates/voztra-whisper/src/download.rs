//! Resumable HTTP downloader for GGML model files with optional SHA-256 verification.

use std::fs::{self, OpenOptions};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use reqwest::header::{CONTENT_LENGTH, CONTENT_RANGE, RANGE};
use reqwest::{Client, StatusCode};
use sha2::{Digest, Sha256};

use crate::catalog::{DEFAULT_HF_BASE_URL, ModelArtifact};
use crate::error::{Result, WhisperEngineError};

/// Progress update emitted during a model download.
#[derive(Debug, Clone, PartialEq)]
pub struct DownloadProgress {
    pub downloaded_bytes: u64,
    pub total_bytes: Option<u64>,
    /// Percentage in `0.0..=100.0` (only known when `total_bytes` is known).
    pub percent: f64,
    pub resumed_from: u64,
}

/// Optional settings for [`download_artifact`] and [`fetch_remote_size`].
#[derive(Debug, Clone)]
pub struct DownloadOptions {
    pub base_url: String,
    pub expected_sha256: Option<String>,
    pub connect_timeout: Duration,
    pub read_timeout: Duration,
}

impl Default for DownloadOptions {
    fn default() -> Self {
        Self {
            base_url: DEFAULT_HF_BASE_URL.to_string(),
            expected_sha256: None,
            connect_timeout: Duration::from_secs(15),
            read_timeout: Duration::from_secs(120),
        }
    }
}

/// Builds a configured HTTP client for Hugging Face / mirror downloads.
pub fn build_client(options: &DownloadOptions) -> Result<Client> {
    Ok(Client::builder()
        .connect_timeout(options.connect_timeout)
        .read_timeout(options.read_timeout)
        .build()?)
}

/// Queries the exact remote file size using an HTTP `HEAD` request.
pub async fn fetch_remote_size(
    client: &Client,
    artifact: &ModelArtifact,
    base_url: &str,
) -> Result<u64> {
    let url = artifact
        .download_url(base_url)
        .ok_or_else(|| WhisperEngineError::InvalidDownload("custom model has no URL".into()))?;
    fetch_remote_size_url(client, &url).await
}

/// Queries `Content-Length` from an explicit URL via HTTP `HEAD`.
pub async fn fetch_remote_size_url(client: &Client, url: &str) -> Result<u64> {
    let response = client.head(url).send().await?;
    if !response.status().is_success() {
        return Err(WhisperEngineError::HttpStatus {
            status: response.status().as_u16(),
            url: url.to_string(),
        });
    }
    response
        .headers()
        .get(CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.trim().parse::<u64>().ok())
        .ok_or_else(|| {
            WhisperEngineError::InvalidDownload(format!("missing Content-Length for {url}"))
        })
}

/// Downloads `artifact` into `cache_dir` using resumable `Range` requests,
/// a `.part` temp file, atomic rename on completion, cooperative cancellation,
/// and optional SHA-256 verification.
pub async fn download_artifact<F>(
    client: &Client,
    artifact: &ModelArtifact,
    cache_dir: &Path,
    options: &DownloadOptions,
    cancel: &AtomicBool,
    on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    let url = artifact
        .download_url(&options.base_url)
        .ok_or_else(|| WhisperEngineError::InvalidDownload("custom model has no URL".into()))?;
    let final_path = artifact.local_path(cache_dir)?;
    let part_path = artifact.part_path(cache_dir)?;

    download_url_to_path(
        client,
        &url,
        &final_path,
        &part_path,
        options.expected_sha256.as_deref(),
        cancel,
        on_progress,
    )
    .await
}

/// Low-level resumable downloader writing to `part_path` and atomically renaming to `final_path`.
pub async fn download_url_to_path<F>(
    client: &Client,
    url: &str,
    final_path: &Path,
    part_path: &Path,
    expected_sha256: Option<&str>,
    cancel: &AtomicBool,
    mut on_progress: F,
) -> Result<PathBuf>
where
    F: FnMut(DownloadProgress),
{
    if cancel.load(Ordering::Relaxed) {
        return Err(WhisperEngineError::Cancelled);
    }

    if let Some(parent) = final_path.parent() {
        fs::create_dir_all(parent)?;
    }

    if final_path.exists() {
        let meta = fs::symlink_metadata(final_path)?;
        if meta.file_type().is_symlink() {
            return Err(WhisperEngineError::UnsafePath {
                path: final_path.to_path_buf(),
                reason: "target model path must not be a symlink".to_string(),
            });
        }
        if meta.is_file() && meta.len() > 0 {
            if let Some(expected) = expected_sha256 {
                verify_sha256(final_path, expected)?;
            }
            on_progress(DownloadProgress {
                downloaded_bytes: meta.len(),
                total_bytes: Some(meta.len()),
                percent: 100.0,
                resumed_from: meta.len(),
            });
            return Ok(final_path.to_path_buf());
        }
    }

    let mut resumed_from = match fs::symlink_metadata(part_path) {
        Ok(meta) if meta.file_type().is_symlink() => {
            return Err(WhisperEngineError::UnsafePath {
                path: part_path.to_path_buf(),
                reason: "partial download path must not be a symlink".to_string(),
            });
        }
        Ok(meta) if meta.is_file() => meta.len(),
        _ => 0,
    };

    let mut request = client.get(url);
    if resumed_from > 0 {
        request = request.header(RANGE, format!("bytes={resumed_from}-"));
    }

    let mut response = request.send().await?;
    let status = response.status();

    // If the partial file already matches the complete remote resource, finalize it.
    if status == StatusCode::RANGE_NOT_SATISFIABLE && resumed_from > 0 {
        let total = parse_unsatisfied_total(&response);
        if total.is_none_or(|len| len == resumed_from) {
            finalize_part_file(part_path, final_path, expected_sha256)?;
            on_progress(DownloadProgress {
                downloaded_bytes: resumed_from,
                total_bytes: Some(resumed_from),
                percent: 100.0,
                resumed_from,
            });
            return Ok(final_path.to_path_buf());
        }
        // Oversized stale `.part` file: restart cleanly from byte 0.
        let _ = fs::remove_file(part_path);
        resumed_from = 0;
        response = client.get(url).send().await?;
    }

    let status = response.status();
    if !status.is_success() {
        return Err(WhisperEngineError::HttpStatus {
            status: status.as_u16(),
            url: url.to_string(),
        });
    }

    let (mut file, mut downloaded_bytes, total_bytes) =
        if status == StatusCode::PARTIAL_CONTENT && resumed_from > 0 {
            let total = parse_content_range_total(&response).or_else(|| {
                response
                    .headers()
                    .get(CONTENT_LENGTH)
                    .and_then(|v| v.to_str().ok())
                    .and_then(|v| v.parse::<u64>().ok())
                    .map(|rem| rem.saturating_add(resumed_from))
            });
            let mut f = OpenOptions::new()
                .create(true)
                .truncate(false)
                .write(true)
                .open(part_path)?;
            f.seek(SeekFrom::Start(resumed_from))?;
            (f, resumed_from, total)
        } else {
            // Server ignored Range or starting fresh: truncate and write from byte 0.
            resumed_from = 0;
            let total = response
                .headers()
                .get(CONTENT_LENGTH)
                .and_then(|v| v.to_str().ok())
                .and_then(|v| v.parse::<u64>().ok());
            let f = OpenOptions::new()
                .create(true)
                .truncate(true)
                .write(true)
                .open(part_path)?;
            (f, 0u64, total)
        };

    on_progress(DownloadProgress {
        downloaded_bytes,
        total_bytes,
        percent: compute_percent(downloaded_bytes, total_bytes),
        resumed_from,
    });

    while let Some(chunk) = response.chunk().await? {
        if cancel.load(Ordering::Relaxed) {
            file.flush()?;
            return Err(WhisperEngineError::Cancelled);
        }
        file.write_all(&chunk)?;
        downloaded_bytes = downloaded_bytes.saturating_add(chunk.len() as u64);
        on_progress(DownloadProgress {
            downloaded_bytes,
            total_bytes,
            percent: compute_percent(downloaded_bytes, total_bytes).min(99.0),
            resumed_from,
        });
    }

    file.flush()?;
    file.sync_all()?;
    drop(file);

    if cancel.load(Ordering::Relaxed) {
        return Err(WhisperEngineError::Cancelled);
    }

    if downloaded_bytes == 0 {
        let _ = fs::remove_file(part_path);
        return Err(WhisperEngineError::InvalidDownload(
            "downloaded file is empty".to_string(),
        ));
    }

    if let Some(expected) = total_bytes
        && downloaded_bytes != expected
    {
        return Err(WhisperEngineError::InvalidDownload(format!(
            "incomplete download: got {downloaded_bytes} of {expected} bytes"
        )));
    }

    finalize_part_file(part_path, final_path, expected_sha256)?;

    on_progress(DownloadProgress {
        downloaded_bytes,
        total_bytes: total_bytes.or(Some(downloaded_bytes)),
        percent: 100.0,
        resumed_from,
    });

    Ok(final_path.to_path_buf())
}

fn finalize_part_file(
    part_path: &Path,
    final_path: &Path,
    expected_sha256: Option<&str>,
) -> Result<()> {
    if let Some(expected) = expected_sha256
        && let Err(err) = verify_sha256(part_path, expected)
    {
        let _ = fs::remove_file(part_path);
        return Err(err);
    }
    atomic_rename(part_path, final_path)?;
    Ok(())
}

/// Computes the lowercase hex SHA-256 digest of a file on disk.
pub fn compute_sha256(path: &Path) -> Result<String> {
    let mut file = fs::File::open(path)?;
    let mut hasher = Sha256::new();
    let mut buffer = [0u8; 64 * 1024];
    loop {
        let read = file.read(&mut buffer)?;
        if read == 0 {
            break;
        }
        hasher.update(&buffer[..read]);
    }
    Ok(bytes_to_hex(&hasher.finalize()))
}

fn verify_sha256(path: &Path, expected: &str) -> Result<()> {
    let expected_norm = expected.trim().to_ascii_lowercase();
    let actual = compute_sha256(path)?;
    if actual != expected_norm {
        return Err(WhisperEngineError::ChecksumMismatch {
            expected: expected_norm,
            actual,
        });
    }
    Ok(())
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

fn parse_content_range_total(response: &reqwest::Response) -> Option<u64> {
    let header = response.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    let (_, total) = header.split_once('/')?;
    let total = total.trim();
    if total == "*" {
        None
    } else {
        total.parse::<u64>().ok()
    }
}

fn parse_unsatisfied_total(response: &reqwest::Response) -> Option<u64> {
    let header = response.headers().get(CONTENT_RANGE)?.to_str().ok()?;
    let total = header.strip_prefix("bytes */")?.trim();
    if total == "*" {
        None
    } else {
        total.parse::<u64>().ok()
    }
}

fn compute_percent(downloaded: u64, total: Option<u64>) -> f64 {
    match total {
        Some(t) if t > 0 => (downloaded as f64 / t as f64 * 100.0).clamp(0.0, 100.0),
        _ => 0.0,
    }
}

fn atomic_rename(from: &Path, to: &Path) -> Result<()> {
    #[cfg(windows)]
    {
        let mut last_err = None;
        for _ in 0..10 {
            match fs::rename(from, to) {
                Ok(()) => return Ok(()),
                Err(err) => {
                    last_err = Some(err);
                    std::thread::sleep(Duration::from_millis(100));
                }
            }
        }
        return Err(last_err
            .unwrap_or_else(|| std::io::Error::other("rename failed"))
            .into());
    }
    #[cfg(not(windows))]
    {
        fs::rename(from, to)?;
        Ok(())
    }
}
