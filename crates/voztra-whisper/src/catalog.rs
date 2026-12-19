//! GGML model catalog, quantization resolution, and safe cache operations.

use std::collections::HashSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

use voztra_protocol::{ModelEntry, ModelId, ModelQuantization, QuantizationStatus};

use crate::error::{Result, WhisperEngineError};

/// Base URL for official GGML Whisper models on Hugging Face.
pub const DEFAULT_HF_BASE_URL: &str = "https://huggingface.co/ggerganov/whisper.cpp/resolve/main";

/// Subdirectory inside the model cache reserved for user-imported custom GGML files.
pub const CUSTOM_MODELS_DIR: &str = "custom";

/// Concrete downloadable artifact published in `ggerganov/whisper.cpp`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelArtifact {
    pub model: ModelId,
    /// Actual quantization stored in the published GGML file.
    pub quantization: ModelQuantization,
    /// Filename relative to `cache_dir` (and on Hugging Face).
    pub filename: String,
    /// Approximate size in bytes (replaced by HTTP `HEAD` `Content-Length` when queried).
    pub expected_bytes: u64,
    /// Whether `expected_bytes` is an estimate.
    pub estimated: bool,
    /// Whether this artifact comes from the user's `custom/` folder rather than Hugging Face.
    pub custom: bool,
}

impl ModelArtifact {
    /// Returns the official Hugging Face download URL for built-in artifacts.
    pub fn download_url(&self, base_url: &str) -> Option<String> {
        if self.custom {
            return None;
        }
        let base = base_url.trim_end_matches('/');
        Some(format!("{base}/{}", self.filename))
    }

    /// Returns the final local path inside `cache_dir` after validating safety invariants.
    pub fn local_path(&self, cache_dir: &Path) -> Result<PathBuf> {
        if self.custom {
            let custom_dir = validate_safe_subdir(cache_dir, CUSTOM_MODELS_DIR)?;
            validate_safe_file_path(&custom_dir, &self.filename)
        } else {
            validate_safe_file_path(cache_dir, &self.filename)
        }
    }

    /// Returns the temporary resumable `.part` path paired with [`Self::local_path`].
    pub fn part_path(&self, cache_dir: &Path) -> Result<PathBuf> {
        let final_path = self.local_path(cache_dir)?;
        let part_name = format!("{}.part", self.filename);
        let parent = final_path.parent().unwrap_or(cache_dir);
        validate_safe_file_path(parent, &part_name)
    }
}

struct BuiltinSpec {
    quantization: ModelQuantization,
    filename: &'static str,
    approx_bytes: u64,
}

const MIB: u64 = 1024 * 1024;

const TINY_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_1,
        filename: "ggml-tiny-q5_1.bin",
        approx_bytes: 31 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::Q8_0,
        filename: "ggml-tiny-q8_0.bin",
        approx_bytes: 42 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-tiny.bin",
        approx_bytes: 75 * MIB,
    },
];

const BASE_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_1,
        filename: "ggml-base-q5_1.bin",
        approx_bytes: 57 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::Q8_0,
        filename: "ggml-base-q8_0.bin",
        approx_bytes: 78 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-base.bin",
        approx_bytes: 142 * MIB,
    },
];

const SMALL_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_1,
        filename: "ggml-small-q5_1.bin",
        approx_bytes: 181 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::Q8_0,
        filename: "ggml-small-q8_0.bin",
        approx_bytes: 252 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-small.bin",
        approx_bytes: 466 * MIB,
    },
];

const MEDIUM_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_0,
        filename: "ggml-medium-q5_0.bin",
        approx_bytes: 514 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::Q8_0,
        filename: "ggml-medium-q8_0.bin",
        approx_bytes: 785 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-medium.bin",
        approx_bytes: 1500 * MIB,
    },
];

const LARGE_V1_SPECS: &[BuiltinSpec] = &[BuiltinSpec {
    quantization: ModelQuantization::F16,
    filename: "ggml-large-v1.bin",
    approx_bytes: 2950 * MIB,
}];

const LARGE_V2_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_0,
        filename: "ggml-large-v2-q5_0.bin",
        approx_bytes: 1080 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::Q8_0,
        filename: "ggml-large-v2-q8_0.bin",
        approx_bytes: 1530 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-large-v2.bin",
        approx_bytes: 2950 * MIB,
    },
];

const LARGE_V3_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_0,
        filename: "ggml-large-v3-q5_0.bin",
        approx_bytes: 1080 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-large-v3.bin",
        approx_bytes: 2950 * MIB,
    },
];

const TURBO_SPECS: &[BuiltinSpec] = &[
    BuiltinSpec {
        quantization: ModelQuantization::Q5_0,
        filename: "ggml-large-v3-turbo-q5_0.bin",
        approx_bytes: 547 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::Q8_0,
        filename: "ggml-large-v3-turbo-q8_0.bin",
        approx_bytes: 834 * MIB,
    },
    BuiltinSpec {
        quantization: ModelQuantization::F16,
        filename: "ggml-large-v3-turbo.bin",
        approx_bytes: 1550 * MIB,
    },
];

fn builtin_specs(model: &ModelId) -> Option<&'static [BuiltinSpec]> {
    match model {
        ModelId::Tiny => Some(TINY_SPECS),
        ModelId::Base => Some(BASE_SPECS),
        ModelId::Small => Some(SMALL_SPECS),
        ModelId::Medium => Some(MEDIUM_SPECS),
        ModelId::LargeV1 => Some(LARGE_V1_SPECS),
        ModelId::LargeV2 => Some(LARGE_V2_SPECS),
        ModelId::LargeV3 => Some(LARGE_V3_SPECS),
        ModelId::Turbo => Some(TURBO_SPECS),
        ModelId::Custom(_) => None,
    }
}

/// Lists all published quantizations for a built-in model, ordered lightest to heaviest.
pub fn available_quantizations(model: &ModelId) -> Vec<ModelQuantization> {
    builtin_specs(model)
        .map(|specs| specs.iter().map(|s| s.quantization).collect())
        .unwrap_or_default()
}

/// Returns the default recommended quantization for a model.
///
/// Prefers `Q8_0` when published, otherwise falls back to the closest available tier.
pub fn default_quantization(model: &ModelId) -> ModelQuantization {
    resolve_artifact(model, ModelQuantization::Q8_0)
        .map(|a| a.quantization)
        .unwrap_or(ModelQuantization::F16)
}

/// Validates a custom model filename/ID to reject path traversal and unsafe characters.
pub fn validate_custom_model_name(raw: &str) -> Result<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return Err(WhisperEngineError::InvalidModelId(
            "custom model name cannot be empty".to_string(),
        ));
    }
    if trimmed.contains('\0')
        || trimmed.contains('/')
        || trimmed.contains('\\')
        || trimmed.contains("..")
        || trimmed.starts_with('.')
    {
        return Err(WhisperEngineError::InvalidModelId(format!(
            "unsafe custom model name '{trimmed}'"
        )));
    }
    let filename = if trimmed.ends_with(".bin") {
        trimmed.to_string()
    } else {
        format!("{trimmed}.bin")
    };
    let path = Path::new(&filename);
    let mut comps = path.components();
    match (comps.next(), comps.next()) {
        (Some(Component::Normal(_)), None) => {}
        _ => {
            return Err(WhisperEngineError::InvalidModelId(format!(
                "custom model name '{trimmed}' must be a plain filename"
            )));
        }
    }
    if !filename
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
    {
        return Err(WhisperEngineError::InvalidModelId(format!(
            "custom model name '{trimmed}' contains disallowed characters"
        )));
    }
    Ok(filename)
}

/// Strictly looks up an exact `(model, quantization)` artifact in the built-in catalog.
pub fn exact_artifact(model: &ModelId, quantization: ModelQuantization) -> Option<ModelArtifact> {
    let specs = builtin_specs(model)?;
    let spec = specs.iter().find(|s| s.quantization == quantization)?;
    Some(ModelArtifact {
        model: model.clone(),
        quantization: spec.quantization,
        filename: spec.filename.to_string(),
        expected_bytes: spec.approx_bytes,
        estimated: true,
        custom: false,
    })
}

/// Resolves a `(model, requested_quantization)` to a guaranteed downloadable artifact.
///
/// For built-in models where the exact slider tier does not exist on
/// `ggerganov/whisper.cpp` (e.g., `Q4_0` on `small`, `Q5_1` on `turbo`, or `Q8_0`
/// on `large-v3`), selects the nearest available quantization, breaking ties
/// toward the lighter tier to avoid unexpectedly large downloads.
///
/// For [`ModelId::Custom`], validates the filename and maps it under `<cache_dir>/custom/`.
pub fn resolve_artifact(model: &ModelId, requested: ModelQuantization) -> Result<ModelArtifact> {
    if let ModelId::Custom(raw) = model {
        let filename = validate_custom_model_name(raw)?;
        return Ok(ModelArtifact {
            model: model.clone(),
            quantization: requested,
            filename,
            expected_bytes: 0,
            estimated: false,
            custom: true,
        });
    }

    let specs = builtin_specs(model)
        .ok_or_else(|| WhisperEngineError::UnknownModel(model.as_str().to_string()))?;

    let target_rank = requested.weight_rank() as i16;
    let best = specs
        .iter()
        .min_by_key(|spec| {
            let rank = spec.quantization.weight_rank() as i16;
            ((rank - target_rank).abs(), rank)
        })
        .ok_or_else(|| WhisperEngineError::UnsupportedQuantization {
            model: model.clone(),
            quantization: requested,
        })?;

    Ok(ModelArtifact {
        model: model.clone(),
        quantization: best.quantization,
        filename: best.filename.to_string(),
        expected_bytes: best.approx_bytes,
        estimated: true,
        custom: false,
    })
}

/// Rejects symlinks, parent traversal, and absolute components inside `root`.
pub fn validate_safe_file_path(root: &Path, filename: &str) -> Result<PathBuf> {
    if filename.is_empty()
        || filename.contains('\0')
        || filename.contains('/')
        || filename.contains('\\')
        || filename.contains("..")
    {
        return Err(WhisperEngineError::UnsafePath {
            path: root.join(filename),
            reason: "invalid filename or path traversal detected".to_string(),
        });
    }

    if let Ok(meta) = fs::symlink_metadata(root)
        && meta.file_type().is_symlink()
    {
        return Err(WhisperEngineError::UnsafePath {
            path: root.to_path_buf(),
            reason: "cache directory must not be a symlink".to_string(),
        });
    }

    let candidate = root.join(filename);
    if let Ok(meta) = fs::symlink_metadata(&candidate)
        && meta.file_type().is_symlink()
    {
        return Err(WhisperEngineError::UnsafePath {
            path: candidate,
            reason: "model file must not be a symlink".to_string(),
        });
    }

    if root.exists() {
        let canonical_root = root.canonicalize()?;
        if candidate.exists() {
            let canonical_target = candidate.canonicalize()?;
            if canonical_target.parent() != Some(canonical_root.as_path()) {
                return Err(WhisperEngineError::UnsafePath {
                    path: candidate,
                    reason: "resolved path escapes cache directory".to_string(),
                });
            }
        }
    }

    Ok(candidate)
}

/// Validates that a subdirectory directly under `root` is not a symlink and does not escape `root`.
pub fn validate_safe_subdir(root: &Path, subdir: &str) -> Result<PathBuf> {
    if subdir.is_empty()
        || subdir.contains('\0')
        || subdir.contains('/')
        || subdir.contains('\\')
        || subdir.contains("..")
    {
        return Err(WhisperEngineError::UnsafePath {
            path: root.join(subdir),
            reason: "invalid subdirectory name".to_string(),
        });
    }

    if let Ok(meta) = fs::symlink_metadata(root)
        && meta.file_type().is_symlink()
    {
        return Err(WhisperEngineError::UnsafePath {
            path: root.to_path_buf(),
            reason: "cache directory must not be a symlink".to_string(),
        });
    }

    let target = root.join(subdir);
    if let Ok(meta) = fs::symlink_metadata(&target)
        && meta.file_type().is_symlink()
    {
        return Err(WhisperEngineError::UnsafePath {
            path: target,
            reason: "subdirectory must not be a symlink".to_string(),
        });
    }

    if root.exists() && target.exists() {
        let canonical_root = root.canonicalize()?;
        let canonical_target = target.canonicalize()?;
        if canonical_target.parent() != Some(canonical_root.as_path()) {
            return Err(WhisperEngineError::UnsafePath {
                path: target,
                reason: "resolved subdirectory escapes cache directory".to_string(),
            });
        }
    }

    Ok(target)
}

/// Returns the local path to an installed model without touching the network.
pub fn local_model_path(
    model: &ModelId,
    quantization: Option<ModelQuantization>,
    cache_dir: &Path,
) -> Result<Option<PathBuf>> {
    let quant = quantization.unwrap_or_else(|| default_quantization(model));
    let artifact = resolve_artifact(model, quant)?;
    let path = artifact.local_path(cache_dir)?;

    if !path.exists() {
        return Ok(None);
    }

    let meta = fs::symlink_metadata(&path)?;
    if meta.file_type().is_symlink() {
        return Err(WhisperEngineError::UnsafePath {
            path,
            reason: "model file must not be a symlink".to_string(),
        });
    }
    if meta.is_file() && meta.len() > 0 {
        Ok(Some(path))
    } else {
        Ok(None)
    }
}

/// Computes unique logical bytes occupied under `directory`, skipping symlinks
/// and deduplicating hardlinks by `(device, inode)` on Unix.
pub fn occupied_bytes(directory: &Path) -> u64 {
    if !directory.exists() {
        return 0;
    }
    if let Ok(meta) = fs::symlink_metadata(directory)
        && meta.file_type().is_symlink()
    {
        return 0;
    }

    let mut total = 0u64;
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut stack = vec![directory.to_path_buf()];

    while let Some(dir) = stack.pop() {
        let Ok(entries) = fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() {
                continue;
            }
            if meta.is_dir() {
                stack.push(path);
            } else if meta.is_file() {
                if let Some(key) = file_identity(&meta)
                    && !seen.insert(key)
                {
                    continue;
                }
                total = total.saturating_add(meta.len());
            }
        }
    }

    total
}

#[cfg(unix)]
fn file_identity(meta: &fs::Metadata) -> Option<(u64, u64)> {
    use std::os::unix::fs::MetadataExt;
    Some((meta.dev(), meta.ino()))
}

#[cfg(not(unix))]
fn file_identity(_meta: &fs::Metadata) -> Option<(u64, u64)> {
    None
}

/// Returns `true` if `path` starts with a recognized GGML/GGMF/GGJT magic header.
pub fn has_ggml_magic(path: &Path) -> bool {
    use std::io::Read;
    let Ok(mut file) = fs::File::open(path) else {
        return false;
    };
    let mut header = [0u8; 4];
    if file.read_exact(&mut header).is_err() {
        return false;
    }
    matches!(
        &header,
        b"lmgg" | b"ggml" | b"fmgg" | b"ggmf" | b"tjgg" | b"ggjt"
    )
}

/// Builds the full local catalog across all built-in models and any safe custom `.bin` files.
pub fn catalog(cache_dir: &Path) -> Vec<ModelEntry> {
    let mut entries = Vec::with_capacity(ModelId::BUILTIN.len());

    for model in ModelId::BUILTIN {
        entries.push(build_builtin_entry(&model, cache_dir));
    }

    if let Ok(custom_dir) = validate_safe_subdir(cache_dir, CUSTOM_MODELS_DIR)
        && custom_dir.is_dir()
        && let Ok(read_dir) = fs::read_dir(&custom_dir)
    {
        let mut custom_files: Vec<(String, PathBuf, u64)> = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            let Ok(meta) = fs::symlink_metadata(&path) else {
                continue;
            };
            if meta.file_type().is_symlink() || !meta.is_file() || meta.len() == 0 {
                continue;
            }
            let Some(file_name) = path.file_name().and_then(|n| n.to_str()) else {
                continue;
            };
            if !file_name.ends_with(".bin") {
                continue;
            }
            if validate_custom_model_name(file_name).is_err() {
                continue;
            }
            custom_files.push((file_name.to_string(), path, meta.len()));
        }
        custom_files.sort_by(|a, b| a.0.cmp(&b.0));

        for (file_name, path, len) in custom_files {
            let id = ModelId::Custom(file_name.clone());
            entries.push(ModelEntry {
                name: file_name,
                id,
                bytes: len,
                installed: true,
                partial: false,
                download_bytes: len,
                estimated: false,
                custom: true,
                quantizations: vec![QuantizationStatus {
                    quantization: ModelQuantization::F16,
                    installed: true,
                    partial: false,
                    bytes: len,
                    download_bytes: len,
                    path: Some(path.to_string_lossy().into_owned()),
                }],
                error: None,
            });
        }
    }

    entries
}

fn build_builtin_entry(model: &ModelId, cache_dir: &Path) -> ModelEntry {
    let specs = builtin_specs(model).unwrap_or(&[]);
    let mut quantizations = Vec::with_capacity(specs.len());
    let mut seen_inodes: HashSet<(u64, u64)> = HashSet::new();
    let mut total_bytes = 0u64;
    let mut any_installed = false;
    let mut any_partial = false;
    let mut first_error: Option<String> = None;

    for spec in specs {
        let artifact = ModelArtifact {
            model: model.clone(),
            quantization: spec.quantization,
            filename: spec.filename.to_string(),
            expected_bytes: spec.approx_bytes,
            estimated: true,
            custom: false,
        };

        let (final_path, part_path) = match (
            artifact.local_path(cache_dir),
            artifact.part_path(cache_dir),
        ) {
            (Ok(fp), Ok(pp)) => (fp, pp),
            (Err(err), _) | (_, Err(err)) => {
                if first_error.is_none() {
                    first_error = Some(err.to_string());
                }
                quantizations.push(QuantizationStatus {
                    quantization: spec.quantization,
                    installed: false,
                    partial: false,
                    bytes: 0,
                    download_bytes: spec.approx_bytes,
                    path: None,
                });
                continue;
            }
        };

        let final_meta = fs::symlink_metadata(&final_path).ok();
        let part_meta = fs::symlink_metadata(&part_path).ok();

        let installed = final_meta
            .as_ref()
            .is_some_and(|m| m.is_file() && !m.file_type().is_symlink() && m.len() > 0);
        let final_len = final_meta
            .as_ref()
            .filter(|m| m.is_file() && !m.file_type().is_symlink())
            .map(|m| m.len())
            .unwrap_or(0);
        let part_len = part_meta
            .as_ref()
            .filter(|m| m.is_file() && !m.file_type().is_symlink())
            .map(|m| m.len())
            .unwrap_or(0);
        let partial = !installed && part_len > 0;

        let mut dedup_bytes = 0u64;
        if let Some(m) = final_meta.as_ref().filter(|m| m.is_file()) {
            let unique = file_identity(m).is_none_or(|k| seen_inodes.insert(k));
            if unique {
                dedup_bytes = dedup_bytes.saturating_add(m.len());
            }
        }
        if let Some(m) = part_meta.as_ref().filter(|m| m.is_file()) {
            let unique = file_identity(m).is_none_or(|k| seen_inodes.insert(k));
            if unique {
                dedup_bytes = dedup_bytes.saturating_add(m.len());
            }
        }

        total_bytes = total_bytes.saturating_add(dedup_bytes);
        any_installed |= installed;
        any_partial |= partial;

        quantizations.push(QuantizationStatus {
            quantization: spec.quantization,
            installed,
            partial,
            bytes: if installed { final_len } else { part_len },
            download_bytes: spec.approx_bytes,
            path: installed.then(|| final_path.to_string_lossy().into_owned()),
        });
    }

    let preferred_quant = default_quantization(model);
    let download_bytes = quantizations
        .iter()
        .find(|q| q.quantization == preferred_quant)
        .or_else(|| quantizations.last())
        .map(|q| q.download_bytes)
        .unwrap_or(0);

    ModelEntry {
        name: model.as_str().to_string(),
        id: model.clone(),
        bytes: total_bytes,
        installed: any_installed,
        partial: any_partial && !any_installed,
        download_bytes,
        estimated: true,
        custom: false,
        quantizations,
        error: first_error,
    }
}

/// Deletes a specific model artifact (or all artifacts for a built-in model when
/// `quantization` is `None`), plus any associated `.part` file. Returns bytes removed.
pub fn delete_model(
    model: &ModelId,
    quantization: Option<ModelQuantization>,
    cache_dir: &Path,
) -> Result<u64> {
    let mut removed = 0u64;

    if let ModelId::Custom(_) = model {
        let artifact = resolve_artifact(model, quantization.unwrap_or(ModelQuantization::F16))?;
        removed += remove_file_if_exists(&artifact.local_path(cache_dir)?)?;
        removed += remove_file_if_exists(&artifact.part_path(cache_dir)?)?;
        return Ok(removed);
    }

    let specs = builtin_specs(model)
        .ok_or_else(|| WhisperEngineError::UnknownModel(model.as_str().to_string()))?;

    let targets: Vec<ModelArtifact> = match quantization {
        Some(q) => vec![resolve_artifact(model, q)?],
        None => specs
            .iter()
            .map(|s| ModelArtifact {
                model: model.clone(),
                quantization: s.quantization,
                filename: s.filename.to_string(),
                expected_bytes: s.approx_bytes,
                estimated: true,
                custom: false,
            })
            .collect(),
    };

    for artifact in targets {
        let local_path = artifact.local_path(cache_dir)?;
        let part_path = artifact.part_path(cache_dir)?;
        removed += remove_file_if_exists(&local_path)?;
        removed += remove_file_if_exists(&part_path)?;
    }

    Ok(removed)
}

fn remove_file_if_exists(path: &Path) -> Result<u64> {
    let meta = match fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => return Ok(0),
        Err(err) => return Err(err.into()),
    };
    if meta.file_type().is_symlink() {
        return Err(WhisperEngineError::UnsafePath {
            path: path.to_path_buf(),
            reason: "refusing to delete symlink".to_string(),
        });
    }
    let len = meta.len();
    fs::remove_file(path)?;
    Ok(len)
}
