//! Persistence, atomic file writes, single-instance locking, keyring secrets,
//! SQLite + FTS5 history store, and transcript export for Voztra 2.0.

pub mod atomic;
pub mod error;
pub mod export;
pub mod history;
pub mod instance;
pub mod observations;
pub mod paths;
pub mod profiles;
pub mod settings;

pub use atomic::{write_atomic, write_atomic_bytes, write_json_atomic, write_json_pretty_atomic};
pub use error::{Result, StorageError};
pub use export::{
    ExportFormat, ExportMetadata, export_to_file, export_to_file_with_metadata, format_timestamp,
    serialize_transcript, serialize_transcript_bytes,
};
pub use history::{ApiUsageFilter, HistorySearchHit, HistoryStore, StoredApiUsage, StoredHistory};
pub use instance::{InstanceLock, LOCK_FILE_NAME};
pub use observations::ObservationStore;
pub use paths::{
    APP_DIR_NAME, DataPaths, ENV_DATA_DIR, ENV_LEGACY_DATA_DIR, ENV_PORTABLE_DIR,
    LEGACY_APP_DIR_NAME, PORTABLE_MARKER, ensure_writable, resolve_data_paths,
    resolve_data_paths_with,
};
pub use profiles::{
    DEFAULT_KEYRING_SERVICE, KeyringBackend, MemorySecretBackend, ProfileStore, SecretBackend,
    validate_profile,
};
pub use settings::{
    AppSettings, DEFAULT_LOCALE, SETTINGS_SCHEMA_VERSION, SettingsStore, ThemePreference,
};
