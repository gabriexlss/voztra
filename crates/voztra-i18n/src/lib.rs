//! JSON-based internationalization for Voztra 2.0.
//!
//! Built-in locales (`pt-BR` and `en-US`) are embedded directly into the
//! binary via `include_str!`. Additional community or user locales can be
//! dropped into `<data_dir>/locales/*.json` and loaded at runtime.
//!
//! Locale JSON schema:
//! ```json
//! {
//!   "_meta": { "code": "es-ES", "name": "Español" },
//!   "nav.transcription": "Transcripción"
//! }
//! ```

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use thiserror::Error;

/// Default embedded locale code (`pt-BR`).
pub const DEFAULT_LOCALE: &str = "pt-BR";
/// Secondary fallback locale code (`en-US`).
pub const FALLBACK_LOCALE: &str = "en-US";

const EMBEDDED_PT_BR: &str = include_str!("../../../assets/locales/pt-BR.json");
const EMBEDDED_EN_US: &str = include_str!("../../../assets/locales/en-US.json");

/// Metadata describing an available locale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LocaleInfo {
    pub code: String,
    pub name: String,
    #[serde(default)]
    pub external: bool,
}

/// Result summary produced when scanning a directory for runtime locale JSON files.
#[derive(Debug, Default)]
pub struct LocaleLoadReport {
    pub loaded: Vec<LocaleInfo>,
    pub errors: Vec<(PathBuf, I18nError)>,
}

/// Errors produced while parsing or loading locale JSON files.
#[derive(Debug, Error)]
pub enum I18nError {
    #[error("failed to read locale file {path}: {source}")]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
    #[error("failed to parse locale JSON: {0}")]
    Parse(#[from] serde_json::Error),
    #[error("locale JSON root must be an object")]
    InvalidRoot,
    #[error("locale JSON is missing string field _meta.{0}")]
    MissingMeta(&'static str),
}

/// Loaded single-locale string table.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LocaleCatalog {
    pub info: LocaleInfo,
    pub strings: BTreeMap<String, String>,
}

impl LocaleCatalog {
    /// Parses a locale catalog from JSON text.
    ///
    /// If `_meta.code` is absent and `fallback_code` is provided (for example
    /// from a filename stem), it is used as the locale code.
    pub fn from_json_str(
        json: &str,
        fallback_code: Option<&str>,
        external: bool,
    ) -> Result<Self, I18nError> {
        let root: Value = serde_json::from_str(json)?;
        let Value::Object(map) = root else {
            return Err(I18nError::InvalidRoot);
        };

        let meta = map.get("_meta").and_then(Value::as_object);
        let code = meta
            .and_then(|m| m.get("code"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .or(fallback_code)
            .ok_or(I18nError::MissingMeta("code"))?
            .to_string();

        let name = meta
            .and_then(|m| m.get("name"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .unwrap_or(&code)
            .to_string();

        let mut strings = BTreeMap::new();
        for (key, value) in map {
            if key == "_meta" {
                continue;
            }
            if let Value::String(text) = value {
                strings.insert(key, text);
            }
        }

        Ok(Self {
            info: LocaleInfo {
                code,
                name,
                external,
            },
            strings,
        })
    }
}

/// Translation manager holding embedded and runtime-discovered locales.
#[derive(Debug, Clone)]
pub struct I18n {
    current: String,
    catalogs: BTreeMap<String, LocaleCatalog>,
}

impl Default for I18n {
    fn default() -> Self {
        Self::new()
    }
}

impl I18n {
    /// Creates an [`I18n`] instance preloaded with embedded `pt-BR` and `en-US` catalogs.
    pub fn new() -> Self {
        let mut catalogs = BTreeMap::new();
        let pt = LocaleCatalog::from_json_str(EMBEDDED_PT_BR, Some("pt-BR"), false)
            .expect("embedded pt-BR.json must be valid");
        let en = LocaleCatalog::from_json_str(EMBEDDED_EN_US, Some("en-US"), false)
            .expect("embedded en-US.json must be valid");
        catalogs.insert(pt.info.code.clone(), pt);
        catalogs.insert(en.info.code.clone(), en);

        Self {
            current: DEFAULT_LOCALE.to_string(),
            catalogs,
        }
    }

    /// Creates an [`I18n`] instance preloaded with embedded locales and any valid
    /// `*.json` files inside `locales_dir` (typically `<data_dir>/locales/`).
    pub fn with_locales_dir(locales_dir: &Path) -> Self {
        let mut instance = Self::new();
        let _ = instance.load_dir(locales_dir);
        instance
    }

    /// Loads or overrides a locale catalog directly from JSON text.
    pub fn load_json(
        &mut self,
        json: &str,
        fallback_code: Option<&str>,
    ) -> Result<LocaleInfo, I18nError> {
        let catalog = LocaleCatalog::from_json_str(json, fallback_code, true)?;
        let info = catalog.info.clone();
        self.catalogs.insert(info.code.clone(), catalog);
        Ok(info)
    }

    /// Discovers and loads every `*.json` locale file inside `dir`.
    ///
    /// Invalid files are returned as errors only if reading the directory fails;
    /// individual file errors are collected and returned alongside valid loads
    /// via [`Self::load_dir_report`].
    pub fn load_dir(&mut self, dir: &Path) -> Result<Vec<LocaleInfo>, I18nError> {
        let report = self.load_dir_report(dir)?;
        Ok(report.loaded)
    }

    /// Discovers and loads every `*.json` locale file inside `dir`, returning
    /// both successfully loaded locales and per-file errors.
    pub fn load_dir_report(&mut self, dir: &Path) -> Result<LocaleLoadReport, I18nError> {
        if !dir.exists() {
            return Ok(LocaleLoadReport::default());
        }

        let entries = fs::read_dir(dir).map_err(|source| I18nError::Io {
            path: dir.to_path_buf(),
            source,
        })?;

        let mut paths = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_file()
                && path
                    .extension()
                    .and_then(|ext| ext.to_str())
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("json"))
            {
                paths.push(path);
            }
        }
        paths.sort();

        let mut loaded = Vec::new();
        let mut errors = Vec::new();
        for path in paths {
            let stem = path.file_stem().and_then(|s| s.to_str());
            match fs::read_to_string(&path) {
                Ok(content) => match self.load_json(&content, stem) {
                    Ok(info) => loaded.push(info),
                    Err(err) => errors.push((path, err)),
                },
                Err(source) => errors.push((path.clone(), I18nError::Io { path, source })),
            }
        }
        Ok(LocaleLoadReport { loaded, errors })
    }

    /// Returns the currently selected locale code.
    pub fn locale(&self) -> &str {
        &self.current
    }

    /// Switches the active locale if present. Returns `true` if the locale exists.
    pub fn set_locale(&mut self, code: &str) -> bool {
        if self.catalogs.contains_key(code) {
            self.current = code.to_string();
            true
        } else {
            false
        }
    }

    /// Lists all available locales sorted by code.
    pub fn available_locales(&self) -> Vec<LocaleInfo> {
        self.catalogs.values().map(|c| c.info.clone()).collect()
    }

    /// Returns the loaded catalog for `code`, if available.
    pub fn catalog(&self, code: &str) -> Option<&LocaleCatalog> {
        self.catalogs.get(code)
    }

    /// Translates `key` using the fallback chain:
    /// `selected locale -> en-US -> pt-BR -> key`.
    pub fn t<'a>(&'a self, key: &'a str) -> &'a str {
        for code in [self.current.as_str(), FALLBACK_LOCALE, DEFAULT_LOCALE] {
            if let Some(value) = self.catalogs.get(code).and_then(|c| c.strings.get(key)) {
                return value.as_str();
            }
        }
        key
    }

    /// Translates `key` and interpolates `{placeholder}` tokens using `args`.
    pub fn t_args(&self, key: &str, args: &[(&str, &str)]) -> String {
        let template = self.t(key);
        interpolate(template, args)
    }
}

/// Replaces `{name}` occurrences in `template` using `args`.
///
/// Unknown placeholders are left intact so missing runtime values remain visible.
pub fn interpolate(template: &str, args: &[(&str, &str)]) -> String {
    if args.is_empty() || !template.contains('{') {
        return template.to_string();
    }
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after_open = &rest[open + 1..];
        if let Some(close) = after_open.find('}') {
            let token = &after_open[..close];
            if let Some((_, val)) = args.iter().find(|(k, _)| *k == token) {
                out.push_str(val);
            } else {
                out.push('{');
                out.push_str(token);
                out.push('}');
            }
            rest = &after_open[close + 1..];
        } else {
            out.push('{');
            rest = after_open;
        }
    }
    out.push_str(rest);
    out
}
