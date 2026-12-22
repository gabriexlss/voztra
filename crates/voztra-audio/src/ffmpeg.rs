//! Optional runtime FFmpeg streaming fallback for audio codecs or containers
//! not natively decoded by pure-Rust `symphonia` (for example Opus in WebM/MKV/MP4,
//! AC-3, E-AC-3, DTS, AVI, or WMA).
//!
//! No crate or build-time dependency on FFmpeg is required. When `ffmpeg` is absent
//! from `PATH`, callers receive the original native `symphonia` error augmented with
//! an actionable hint.

use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::thread::{self, JoinHandle};

use crate::AudioError;

/// Bounded read buffer size in bytes (16,384 `f32` samples = 64 KiB ≈ 1s at 16 kHz).
const READ_BUFFER_BYTES: usize = 16_384 * std::mem::size_of::<f32>();
/// Maximum stderr bytes retained for diagnostic error reporting.
const MAX_STDERR_BYTES: usize = 4096;

/// Extensions for which an optional FFmpeg fallback may be attempted if `symphonia`
/// cannot probe the container directly (e.g., AVI, older QuickTime MOV without `ftyp`, WMA).
const FFMPEG_PROBE_FALLBACK_EXTENSIONS: &[&str] = &[
    "mp4", "mkv", "mov", "webm", "m4v", "m4a", "avi", "wma", "asf", "wmv", "flv", "ts", "mts",
    "m2ts", "ogv", "3gp", "3g2",
];

/// Returns `true` when `ext` (case-insensitive, without leading dot) is a known media
/// container that FFmpeg may be able to demux when `symphonia` fails to probe it.
pub(crate) fn is_ffmpeg_probe_fallback_extension(ext: Option<&str>) -> bool {
    ext.is_some_and(|raw| {
        FFMPEG_PROBE_FALLBACK_EXTENSIONS
            .iter()
            .any(|candidate| raw.eq_ignore_ascii_case(candidate))
    })
}

/// Errors returned when attempting to launch the optional `ffmpeg` subprocess.
pub(crate) enum FfmpegSpawnError {
    /// `ffmpeg` binary was not found on `PATH`.
    NotFound,
    /// `ffmpeg` exists (or OS error occurred) but failed to start.
    Io(std::io::Error),
}

/// Resolves relative paths to absolute paths so filenames starting with `-`
/// are never misinterpreted as FFmpeg CLI flags.
pub(crate) fn safe_ffmpeg_input_path(path: &Path) -> PathBuf {
    if path.is_relative() {
        std::path::absolute(path).unwrap_or_else(|_| {
            if path.as_os_str().to_string_lossy().starts_with('-') {
                Path::new(".").join(path)
            } else {
                path.to_path_buf()
            }
        })
    } else {
        path.to_path_buf()
    }
}

/// Maps FFmpeg exit status and stderr text into a user-friendly [`AudioError`].
pub(crate) fn map_ffmpeg_exit_error(status: std::process::ExitStatus, stderr: &str) -> AudioError {
    let trimmed = stderr.trim();
    let lower = trimmed.to_ascii_lowercase();
    if lower.contains("matches no streams") || lower.contains("does not contain any stream") {
        return AudioError::NoAudioStream;
    }
    if trimmed.is_empty() {
        AudioError::Decode(format!("ffmpeg exited with status {status}"))
    } else {
        AudioError::Decode(format!("ffmpeg exited with status {status}: {trimmed}"))
    }
}

/// Converts raw little-endian `f32` bytes into normalized `[-1.0, 1.0]` samples,
/// preserving any trailing partial 1..=3 bytes in `carry` for the next read.
pub(crate) fn decode_f32le_chunk(
    bytes: &[u8],
    carry: &mut [u8; 4],
    carry_len: &mut usize,
    out: &mut Vec<f32>,
) {
    let mut offset = 0usize;
    if *carry_len > 0 {
        let needed = 4 - *carry_len;
        let take = needed.min(bytes.len());
        carry[*carry_len..*carry_len + take].copy_from_slice(&bytes[..take]);
        *carry_len += take;
        offset += take;
        if *carry_len == 4 {
            out.push(sanitize_sample(f32::from_le_bytes(*carry)));
            *carry_len = 0;
        }
    }

    let remaining = &bytes[offset..];
    let (chunks, tail) = remaining.as_chunks::<4>();
    out.reserve(chunks.len());
    for chunk in chunks {
        out.push(sanitize_sample(f32::from_le_bytes(*chunk)));
    }
    if !tail.is_empty() {
        carry[..tail.len()].copy_from_slice(tail);
        *carry_len = tail.len();
    }
}

#[inline]
fn sanitize_sample(sample: f32) -> f32 {
    if sample.is_finite() {
        sample.clamp(-1.0, 1.0)
    } else {
        0.0
    }
}

/// Streaming FFmpeg decoder emitting mono `f32` samples directly to stdout.
pub(crate) struct FfmpegDecoder {
    child: Child,
    stdout: ChildStdout,
    stderr_thread: Option<JoinHandle<String>>,
    read_buf: Vec<u8>,
    carry: [u8; 4],
    carry_len: usize,
    waited: bool,
}

impl FfmpegDecoder {
    /// Attempts to spawn `ffmpeg` to stream the first audio track (`0:a:0`) as
    /// mono `f32le` PCM at `target_sample_rate` Hz without temporary files.
    pub(crate) fn spawn(path: &Path, target_sample_rate: u32) -> Result<Self, FfmpegSpawnError> {
        let input_path = safe_ffmpeg_input_path(path);
        let mut cmd = Command::new("ffmpeg");
        cmd.arg("-nostdin")
            .arg("-hide_banner")
            .arg("-loglevel")
            .arg("error")
            .arg("-i")
            .arg(input_path)
            .arg("-map")
            .arg("0:a:0")
            .arg("-vn")
            .arg("-sn")
            .arg("-dn")
            .arg("-ac")
            .arg("1")
            .arg("-ar")
            .arg(target_sample_rate.to_string())
            .arg("-f")
            .arg("f32le")
            .arg("-acodec")
            .arg("pcm_f32le")
            .arg("pipe:1")
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());

        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }

        let mut child = cmd.spawn().map_err(|err| {
            if err.kind() == std::io::ErrorKind::NotFound {
                FfmpegSpawnError::NotFound
            } else {
                FfmpegSpawnError::Io(err)
            }
        })?;

        let stdout = child.stdout.take().ok_or_else(|| {
            let _ = child.kill();
            let _ = child.wait();
            FfmpegSpawnError::Io(std::io::Error::other("missing ffmpeg stdout pipe"))
        })?;

        let stderr_thread = child.stderr.take().map(|mut stderr| {
            thread::spawn(move || {
                let mut collected = Vec::new();
                let mut scratch = [0u8; 512];
                loop {
                    match stderr.read(&mut scratch) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            let remaining = MAX_STDERR_BYTES.saturating_sub(collected.len());
                            if remaining > 0 {
                                let take = remaining.min(n);
                                collected.extend_from_slice(&scratch[..take]);
                            }
                        }
                    }
                }
                String::from_utf8_lossy(&collected).into_owned()
            })
        });

        Ok(Self {
            child,
            stdout,
            stderr_thread,
            read_buf: vec![0u8; READ_BUFFER_BYTES],
            carry: [0u8; 4],
            carry_len: 0,
            waited: false,
        })
    }

    /// Reads the next chunk of mono `f32` samples into `out`.
    /// Returns `Ok(true)` if more data may follow, or `Ok(false)` at clean EOF.
    pub(crate) fn read_samples(&mut self, out: &mut Vec<f32>) -> Result<bool, AudioError> {
        loop {
            match self.stdout.read(&mut self.read_buf) {
                Ok(0) => {
                    self.finish_child()?;
                    return Ok(false);
                }
                Ok(n) => {
                    decode_f32le_chunk(
                        &self.read_buf[..n],
                        &mut self.carry,
                        &mut self.carry_len,
                        out,
                    );
                    return Ok(true);
                }
                Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
                Err(err) => {
                    self.kill_and_reap();
                    return Err(AudioError::Decode(format!(
                        "failed reading ffmpeg output: {err}"
                    )));
                }
            }
        }
    }

    fn finish_child(&mut self) -> Result<(), AudioError> {
        if self.waited {
            return Ok(());
        }
        let status = self.child.wait().map_err(|err| {
            self.waited = true;
            AudioError::Decode(format!("failed waiting for ffmpeg: {err}"))
        })?;
        self.waited = true;
        let stderr = self
            .stderr_thread
            .take()
            .and_then(|h| h.join().ok())
            .unwrap_or_default();
        if status.success() {
            Ok(())
        } else {
            Err(map_ffmpeg_exit_error(status, &stderr))
        }
    }

    fn kill_and_reap(&mut self) {
        if !self.waited {
            let _ = self.child.kill();
            let _ = self.child.wait();
            self.waited = true;
        }
        if let Some(handle) = self.stderr_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for FfmpegDecoder {
    fn drop(&mut self) {
        self.kill_and_reap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn f32le_chunk_handles_partial_boundaries_and_sanitizes() {
        let samples = [0.25f32, -0.5, 2.0, f32::NAN, -3.0];
        let mut raw = Vec::new();
        for s in samples {
            raw.extend_from_slice(&s.to_le_bytes());
        }

        let mut out = Vec::new();
        let mut carry = [0u8; 4];
        let mut carry_len = 0;

        // Split deliberately across 4-byte sample boundaries.
        for chunk in raw.chunks(3) {
            decode_f32le_chunk(chunk, &mut carry, &mut carry_len, &mut out);
        }

        assert_eq!(carry_len, 0);
        assert_eq!(out, vec![0.25, -0.5, 1.0, 0.0, -1.0]);
    }

    #[test]
    fn probe_fallback_extension_matching_is_case_insensitive() {
        assert!(is_ffmpeg_probe_fallback_extension(Some("MP4")));
        assert!(is_ffmpeg_probe_fallback_extension(Some("mkv")));
        assert!(is_ffmpeg_probe_fallback_extension(Some("mov")));
        assert!(is_ffmpeg_probe_fallback_extension(Some("WebM")));
        assert!(is_ffmpeg_probe_fallback_extension(Some("avi")));
        assert!(!is_ffmpeg_probe_fallback_extension(Some("wav")));
        assert!(!is_ffmpeg_probe_fallback_extension(Some("txt")));
        assert!(!is_ffmpeg_probe_fallback_extension(None));
    }

    #[test]
    fn safe_input_path_avoids_leading_dash_flag_interpretation() {
        let path = Path::new("-meeting.mp4");
        let resolved = safe_ffmpeg_input_path(path);
        assert!(!resolved.to_string_lossy().starts_with('-'));
    }

    #[cfg(unix)]
    #[test]
    fn map_ffmpeg_exit_error_detects_missing_audio_stream() {
        use std::os::unix::process::ExitStatusExt;
        let status = std::process::ExitStatus::from_raw(1 << 8);
        assert!(matches!(
            map_ffmpeg_exit_error(status, "Stream map '0:a:0' matches no streams."),
            AudioError::NoAudioStream
        ));
        assert!(matches!(
            map_ffmpeg_exit_error(status, "Output file does not contain any stream"),
            AudioError::NoAudioStream
        ));
        let other = map_ffmpeg_exit_error(status, "Invalid data found when processing input");
        assert!(matches!(other, AudioError::Decode(msg) if msg.contains("Invalid data")));
    }
}
