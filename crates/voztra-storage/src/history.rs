//! SQLite + FTS5 persistent history and API usage store.
//!
//! Features:
//! - Normalized tables for `requests`, `jobs`, `segments` (with `words` JSON),
//!   and `api_usage` (ready for Stage B cost tracking).
//! - FTS5 virtual table (`history_fts`) indexing job display/file names and
//!   segment text with Unicode diacritic folding (`unicode61 remove_diacritics 2`).
//! - Automatic one-time migration from v1.5 `history-v2.json` or legacy
//!   `jobs.json` when the database is empty (with `.backup` preservation).
//! - Startup recovery transitioning any `running`/`queued` jobs to `interrupted`.

use std::collections::HashSet;
use std::fs;
use std::path::{Path, PathBuf};

use chrono::Utc;
use rusqlite::{Connection, OptionalExtension, Transaction, params, params_from_iter};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use uuid::Uuid;
use voztra_protocol::{
    ApiUsageRecord, AudioFile, EngineProfile, Job, JobStatus, Options, PostProcessMode, Segment,
    SegmentTiming, TranscriptionRequest, WordTimestamp,
};

use crate::error::{Result, StorageError};

pub const HISTORY_DB_NAME: &str = "history.sqlite";
const LEGACY_HISTORY_V2_NAME: &str = "history-v2.json";
const LEGACY_JOBS_NAME: &str = "jobs.json";

/// Complete persisted history snapshot returned by [`HistoryStore::load_all`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredHistory {
    pub requests: Vec<TranscriptionRequest>,
    pub jobs: Vec<Job>,
}

/// Search hit produced by [`HistoryStore::search_history`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HistorySearchHit {
    pub job_id: String,
    pub request_id: Option<String>,
    pub title: String,
    pub snippet: String,
}

/// Persisted API usage record returned by [`HistoryStore::query_api_usage`].
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct StoredApiUsage {
    pub id: i64,
    pub job_id: Option<String>,
    pub record: ApiUsageRecord,
    pub recorded_at: String,
}

/// Optional query filters for [`HistoryStore::query_api_usage`].
#[derive(Debug, Clone, Default)]
pub struct ApiUsageFilter {
    pub job_id: Option<String>,
    pub provider: Option<String>,
    pub model: Option<String>,
    pub since: Option<String>,
    pub until: Option<String>,
    pub limit: Option<usize>,
}

/// SQLite-backed history and API usage store.
pub struct HistoryStore {
    path: PathBuf,
    conn: Connection,
}

impl HistoryStore {
    /// Opens (or creates) `history.sqlite` inside `data_dir`, migrating legacy
    /// JSON history inside `data_dir` if the database is empty.
    pub fn open(data_dir: &Path) -> Result<Self> {
        Self::open_with_legacy(data_dir, &[])
    }

    /// Opens (or creates) `history.sqlite` inside `data_dir`, searching
    /// `data_dir` and `legacy_dirs` (e.g. legacy `transcrevedor` dir) for
    /// `history-v2.json` or `jobs.json` when the database is empty.
    pub fn open_with_legacy(data_dir: &Path, legacy_dirs: &[&Path]) -> Result<Self> {
        fs::create_dir_all(data_dir)?;
        let path = data_dir.join(HISTORY_DB_NAME);
        let conn = Connection::open(&path)?;
        let mut store = Self { path, conn };
        store.init_schema()?;
        store.migrate_if_empty(data_dir, legacy_dirs)?;
        store.recover_interrupted_jobs()?;
        Ok(store)
    }

    /// Opens an in-memory SQLite store (useful for tests).
    pub fn open_in_memory() -> Result<Self> {
        let conn = Connection::open_in_memory()?;
        let store = Self {
            path: PathBuf::from(":memory:"),
            conn,
        };
        store.init_schema()?;
        Ok(store)
    }

    /// Path to the SQLite database file (or `:memory:`).
    pub fn path(&self) -> &Path {
        &self.path
    }

    fn init_schema(&self) -> Result<()> {
        self.conn.execute_batch(
            r#"
            PRAGMA foreign_keys = ON;
            PRAGMA journal_mode = WAL;

            CREATE TABLE IF NOT EXISTS requests (
                id TEXT PRIMARY KEY,
                title TEXT NOT NULL,
                created_at TEXT NOT NULL,
                job_ids_json TEXT NOT NULL DEFAULT '[]'
            );

            CREATE TABLE IF NOT EXISTS jobs (
                id TEXT PRIMARY KEY,
                request_id TEXT,
                display_name TEXT,
                engine_json TEXT,
                usage_json TEXT,
                microphone INTEGER NOT NULL DEFAULT 0,
                file_id TEXT NOT NULL,
                file_name TEXT NOT NULL,
                file_path TEXT NOT NULL,
                options_json TEXT NOT NULL,
                status TEXT NOT NULL,
                created_at TEXT NOT NULL,
                message TEXT,
                post_process_mode TEXT,
                post_processed_text TEXT
            );

            CREATE INDEX IF NOT EXISTS idx_jobs_request_id ON jobs(request_id);
            CREATE INDEX IF NOT EXISTS idx_jobs_created_at ON jobs(created_at);

            CREATE TABLE IF NOT EXISTS segments (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id TEXT NOT NULL,
                seq INTEGER NOT NULL,
                timing TEXT,
                start_sec REAL NOT NULL,
                end_sec REAL NOT NULL,
                text TEXT NOT NULL,
                words_json TEXT NOT NULL DEFAULT '[]',
                FOREIGN KEY(job_id) REFERENCES jobs(id) ON DELETE CASCADE
            );

            CREATE INDEX IF NOT EXISTS idx_segments_job_seq ON segments(job_id, seq);

            CREATE TABLE IF NOT EXISTS api_usage (
                id INTEGER PRIMARY KEY AUTOINCREMENT,
                job_id TEXT,
                provider TEXT,
                model TEXT,
                input_tokens INTEGER,
                output_tokens INTEGER,
                total_tokens INTEGER,
                audio_seconds REAL,
                estimated_cost_usd REAL,
                raw_json TEXT,
                recorded_at TEXT NOT NULL
            );

            CREATE INDEX IF NOT EXISTS idx_api_usage_job_id ON api_usage(job_id);
            CREATE INDEX IF NOT EXISTS idx_api_usage_recorded_at ON api_usage(recorded_at);

            CREATE VIRTUAL TABLE IF NOT EXISTS history_fts USING fts5(
                job_id UNINDEXED,
                kind UNINDEXED,
                content,
                tokenize='unicode61 remove_diacritics 2'
            );
            "#,
        )?;
        Ok(())
    }

    fn is_empty(&self) -> Result<bool> {
        let req_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM requests", [], |row| row.get(0))?;
        let job_count: i64 = self
            .conn
            .query_row("SELECT COUNT(*) FROM jobs", [], |row| row.get(0))?;
        Ok(req_count == 0 && job_count == 0)
    }

    fn migrate_if_empty(&mut self, data_dir: &Path, legacy_dirs: &[&Path]) -> Result<()> {
        if !self.is_empty()? {
            return Ok(());
        }

        let mut search_dirs = Vec::with_capacity(1 + legacy_dirs.len());
        search_dirs.push(data_dir);
        for dir in legacy_dirs {
            if *dir != data_dir {
                search_dirs.push(*dir);
            }
        }

        if let Some(v2_path) = find_existing(&search_dirs, LEGACY_HISTORY_V2_NAME) {
            let (requests, jobs) = parse_history_v2(&v2_path)?;
            ensure_backup(&v2_path)?;
            self.import_batch(&requests, &jobs)?;
            return Ok(());
        }

        if let Some(v1_path) = find_existing(&search_dirs, LEGACY_JOBS_NAME) {
            let (requests, jobs) = parse_legacy_jobs(&v1_path)?;
            ensure_backup(&v1_path)?;
            self.import_batch(&requests, &jobs)?;
        }

        Ok(())
    }

    fn import_batch(&mut self, requests: &[TranscriptionRequest], jobs: &[Job]) -> Result<()> {
        let tx = self.conn.transaction()?;
        for req in requests {
            upsert_request_tx(&tx, req)?;
        }
        for job in jobs {
            upsert_job_tx(&tx, job)?;
        }
        tx.commit()?;
        Ok(())
    }

    fn recover_interrupted_jobs(&self) -> Result<usize> {
        let changed = self.conn.execute(
            "UPDATE jobs SET status = 'interrupted' WHERE status IN ('running', 'queued')",
            [],
        )?;
        Ok(changed)
    }

    /// Loads all requests and jobs (including segments and word timestamps).
    pub fn load_all(&self) -> Result<StoredHistory> {
        let requests = {
            let mut stmt = self
                .conn
                .prepare("SELECT id, title, created_at, job_ids_json FROM requests ORDER BY created_at ASC, id ASC")?;
            let rows = stmt.query_map([], row_to_request)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };

        let mut jobs = {
            let mut stmt = self.conn.prepare(
                "SELECT id, request_id, display_name, engine_json, usage_json, microphone, \
                 file_id, file_name, file_path, options_json, status, created_at, message, \
                 post_process_mode, post_processed_text \
                 FROM jobs ORDER BY created_at ASC, id ASC",
            )?;
            let rows = stmt.query_map([], row_to_job_without_segments)?;
            let mut out = Vec::new();
            for row in rows {
                out.push(row?);
            }
            out
        };

        if !jobs.is_empty() {
            let mut seg_stmt = self.conn.prepare(
                "SELECT job_id, timing, start_sec, end_sec, text, words_json \
                 FROM segments ORDER BY job_id ASC, seq ASC",
            )?;
            let mut index = std::collections::HashMap::<String, usize>::with_capacity(jobs.len());
            for (i, job) in jobs.iter().enumerate() {
                index.insert(job.id.clone(), i);
            }
            let rows = seg_stmt.query_map([], |row| {
                let job_id: String = row.get(0)?;
                let timing: Option<String> = row.get(1)?;
                let start: f64 = row.get(2)?;
                let end: f64 = row.get(3)?;
                let text: String = row.get(4)?;
                let words_json: String = row.get(5)?;
                Ok((job_id, timing, start, end, text, words_json))
            })?;

            for row in rows {
                let (job_id, timing, start, end, text, words_json) = row?;
                if let Some(&pos) = index.get(&job_id) {
                    let seg = build_segment(timing, start, end, text, &words_json)?;
                    jobs[pos].segments.push(seg);
                }
            }
        }

        Ok(StoredHistory { requests, jobs })
    }

    /// Loads a single request by ID, if present.
    pub fn get_request(&self, request_id: &str) -> Result<Option<TranscriptionRequest>> {
        self.conn
            .query_row(
                "SELECT id, title, created_at, job_ids_json FROM requests WHERE id = ?1",
                params![request_id],
                row_to_request,
            )
            .optional()
            .map_err(Into::into)
    }

    /// Loads a single job (with segments) by ID, if present.
    pub fn get_job(&self, job_id: &str) -> Result<Option<Job>> {
        let job = self
            .conn
            .query_row(
                "SELECT id, request_id, display_name, engine_json, usage_json, microphone, \
                 file_id, file_name, file_path, options_json, status, created_at, message, \
                 post_process_mode, post_processed_text \
                 FROM jobs WHERE id = ?1",
                params![job_id],
                row_to_job_without_segments,
            )
            .optional()?;

        let Some(mut job) = job else {
            return Ok(None);
        };

        let mut stmt = self.conn.prepare(
            "SELECT timing, start_sec, end_sec, text, words_json \
             FROM segments WHERE job_id = ?1 ORDER BY seq ASC",
        )?;
        let rows = stmt.query_map(params![job_id], |row| {
            Ok((
                row.get::<_, Option<String>>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, String>(4)?,
            ))
        })?;
        for row in rows {
            let (timing, start, end, text, words_json) = row?;
            job.segments
                .push(build_segment(timing, start, end, text, &words_json)?);
        }

        Ok(Some(job))
    }

    /// Inserts or updates a [`TranscriptionRequest`].
    pub fn upsert_request(&mut self, request: &TranscriptionRequest) -> Result<()> {
        let tx = self.conn.transaction()?;
        upsert_request_tx(&tx, request)?;
        tx.commit()?;
        Ok(())
    }

    /// Inserts or updates a [`Job`], replacing its segments and refreshing its FTS5 index entries.
    pub fn upsert_job(&mut self, job: &Job) -> Result<()> {
        let tx = self.conn.transaction()?;
        upsert_job_tx(&tx, job)?;
        tx.commit()?;
        Ok(())
    }

    /// Updates a job's lifecycle status and optional message.
    pub fn set_job_status(
        &self,
        job_id: &str,
        status: JobStatus,
        message: Option<&str>,
    ) -> Result<()> {
        let status_str = serialize_enum_str(&status)?;
        let updated = self.conn.execute(
            "UPDATE jobs SET status = ?1, message = ?2 WHERE id = ?3",
            params![status_str, message, job_id],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("Job {job_id}")));
        }
        Ok(())
    }

    /// Appends a single [`Segment`] (with optional `words`) to an existing job
    /// and indexes its text in FTS5.
    pub fn append_segment(&mut self, job_id: &str, segment: &Segment) -> Result<()> {
        let tx = self.conn.transaction()?;
        let exists: Option<i64> = tx
            .query_row("SELECT 1 FROM jobs WHERE id = ?1", params![job_id], |r| {
                r.get(0)
            })
            .optional()?;
        if exists.is_none() {
            return Err(StorageError::NotFound(format!("Job {job_id}")));
        }

        let next_seq: i64 = tx.query_row(
            "SELECT COALESCE(MAX(seq), -1) + 1 FROM segments WHERE job_id = ?1",
            params![job_id],
            |row| row.get(0),
        )?;

        insert_segment_tx(&tx, job_id, next_seq, segment)?;
        if !segment.text.trim().is_empty() {
            tx.execute(
                "INSERT INTO history_fts (job_id, kind, content) VALUES (?1, 'segment', ?2)",
                params![job_id, segment.text],
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Renames a request's title.
    pub fn rename_request(&self, request_id: &str, title: &str) -> Result<()> {
        let trimmed = title.trim();
        if trimmed.is_empty() {
            return Err(StorageError::Validation(
                "Request title cannot be empty".to_string(),
            ));
        }
        let updated = self.conn.execute(
            "UPDATE requests SET title = ?1 WHERE id = ?2",
            params![trimmed, request_id],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("Request {request_id}")));
        }
        Ok(())
    }

    /// Renames a job's `display_name` and updates its FTS5 index entry.
    pub fn rename_job(&mut self, job_id: &str, display_name: &str) -> Result<()> {
        let trimmed = display_name.trim();
        if trimmed.is_empty() {
            return Err(StorageError::Validation(
                "Job display name cannot be empty".to_string(),
            ));
        }
        let tx = self.conn.transaction()?;
        let updated = tx.execute(
            "UPDATE jobs SET display_name = ?1 WHERE id = ?2",
            params![trimmed, job_id],
        )?;
        if updated == 0 {
            return Err(StorageError::NotFound(format!("Job {job_id}")));
        }
        tx.execute(
            "DELETE FROM history_fts WHERE job_id = ?1 AND kind = 'job'",
            params![job_id],
        )?;
        tx.execute(
            "INSERT INTO history_fts (job_id, kind, content) VALUES (?1, 'job', ?2)",
            params![job_id, trimmed],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deletes a job, its segments, and its FTS5 entries, and removes its ID from
    /// any parent request's `job_ids` list.
    pub fn delete_job(&mut self, job_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let request_id: Option<String> = tx
            .query_row(
                "SELECT request_id FROM jobs WHERE id = ?1",
                params![job_id],
                |row| row.get(0),
            )
            .optional()?
            .flatten();

        tx.execute("DELETE FROM history_fts WHERE job_id = ?1", params![job_id])?;
        tx.execute("DELETE FROM segments WHERE job_id = ?1", params![job_id])?;
        tx.execute("DELETE FROM jobs WHERE id = ?1", params![job_id])?;

        if let Some(req_id) = request_id
            && let Some(job_ids_json) = tx
                .query_row(
                    "SELECT job_ids_json FROM requests WHERE id = ?1",
                    params![req_id],
                    |row| row.get::<_, String>(0),
                )
                .optional()?
        {
            let mut ids: Vec<String> = serde_json::from_str(&job_ids_json).unwrap_or_default();
            let before = ids.len();
            ids.retain(|id| id != job_id);
            if ids.len() != before {
                let updated_json = serde_json::to_string(&ids)?;
                tx.execute(
                    "UPDATE requests SET job_ids_json = ?1 WHERE id = ?2",
                    params![updated_json, req_id],
                )?;
            }
        }

        tx.commit()?;
        Ok(())
    }

    /// Deletes a request and all jobs belonging to it (including segments and FTS5 entries).
    pub fn delete_request(&mut self, request_id: &str) -> Result<()> {
        let tx = self.conn.transaction()?;
        let mut job_ids = HashSet::<String>::new();

        if let Some(job_ids_json) = tx
            .query_row(
                "SELECT job_ids_json FROM requests WHERE id = ?1",
                params![request_id],
                |row| row.get::<_, String>(0),
            )
            .optional()?
        {
            let listed: Vec<String> = serde_json::from_str(&job_ids_json).unwrap_or_default();
            job_ids.extend(listed);
        }

        {
            let mut stmt = tx.prepare("SELECT id FROM jobs WHERE request_id = ?1")?;
            let rows = stmt.query_map(params![request_id], |row| row.get::<_, String>(0))?;
            for row in rows {
                job_ids.insert(row?);
            }
        }

        for job_id in job_ids {
            tx.execute("DELETE FROM history_fts WHERE job_id = ?1", params![job_id])?;
            tx.execute("DELETE FROM segments WHERE job_id = ?1", params![job_id])?;
            tx.execute("DELETE FROM jobs WHERE id = ?1", params![job_id])?;
        }

        tx.execute("DELETE FROM requests WHERE id = ?1", params![request_id])?;
        tx.commit()?;
        Ok(())
    }

    /// Full-text searches job titles/display names and segment text via FTS5.
    /// Returns deduplicated hits ordered by BM25 relevance.
    pub fn search_history(&self, query: &str) -> Result<Vec<HistorySearchHit>> {
        let Some(fts_query) = sanitize_fts_query(query) else {
            return Ok(Vec::new());
        };

        let mut stmt = self.conn.prepare(
            "SELECT h.job_id, j.request_id, COALESCE(j.display_name, j.file_name), \
             snippet(history_fts, 2, '[', ']', '…', 16), bm25(history_fts) AS rank \
             FROM history_fts h \
             JOIN jobs j ON j.id = h.job_id \
             WHERE history_fts MATCH ?1 \
             ORDER BY rank ASC",
        )?;

        let rows = stmt.query_map(params![fts_query], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, Option<String>>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, String>(3)?,
            ))
        })?;

        let mut seen = HashSet::new();
        let mut hits = Vec::new();
        for row in rows {
            let (job_id, request_id, title, snippet) = row?;
            if seen.insert(job_id.clone()) {
                hits.push(HistorySearchHit {
                    job_id,
                    request_id,
                    title,
                    snippet,
                });
            }
        }

        Ok(hits)
    }

    /// Inserts an API usage accounting record and returns its row ID.
    pub fn record_api_usage(
        &self,
        job_id: Option<&str>,
        record: &ApiUsageRecord,
        recorded_at: Option<&str>,
    ) -> Result<i64> {
        let owned_ts;
        let ts = match recorded_at {
            Some(ts) => ts,
            None => {
                owned_ts = Utc::now().to_rfc3339();
                &owned_ts
            }
        };
        let raw_json = record
            .raw
            .as_ref()
            .map(serde_json::to_string)
            .transpose()?;

        self.conn.execute(
            "INSERT INTO api_usage (job_id, provider, model, input_tokens, output_tokens, \
             total_tokens, audio_seconds, estimated_cost_usd, raw_json, recorded_at) \
             VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10)",
            params![
                job_id,
                record.provider.as_deref(),
                record.model.as_deref(),
                record.input_tokens.map(|v| v as i64),
                record.output_tokens.map(|v| v as i64),
                record.total_tokens.map(|v| v as i64),
                record.audio_seconds,
                record.estimated_cost_usd,
                raw_json,
                ts,
            ],
        )?;
        Ok(self.conn.last_insert_rowid())
    }

    /// Queries recorded API usage rows matching `filter`.
    pub fn query_api_usage(&self, filter: &ApiUsageFilter) -> Result<Vec<StoredApiUsage>> {
        let mut clauses = Vec::new();
        let mut values = Vec::<rusqlite::types::Value>::new();

        if let Some(ref job_id) = filter.job_id {
            clauses.push("job_id = ?");
            values.push(job_id.clone().into());
        }
        if let Some(ref provider) = filter.provider {
            clauses.push("provider = ?");
            values.push(provider.clone().into());
        }
        if let Some(ref model) = filter.model {
            clauses.push("model = ?");
            values.push(model.clone().into());
        }
        if let Some(ref since) = filter.since {
            clauses.push("recorded_at >= ?");
            values.push(since.clone().into());
        }
        if let Some(ref until) = filter.until {
            clauses.push("recorded_at <= ?");
            values.push(until.clone().into());
        }

        let mut sql = String::from(
            "SELECT id, job_id, provider, model, input_tokens, output_tokens, total_tokens, \
             audio_seconds, estimated_cost_usd, raw_json, recorded_at FROM api_usage",
        );
        if !clauses.is_empty() {
            sql.push_str(" WHERE ");
            sql.push_str(&clauses.join(" AND "));
        }
        sql.push_str(" ORDER BY recorded_at ASC, id ASC");
        if let Some(limit) = filter.limit {
            sql.push_str(" LIMIT ?");
            values.push((limit as i64).into());
        }

        let mut stmt = self.conn.prepare(&sql)?;
        let rows = stmt.query_map(params_from_iter(values), |row| {
            let id: i64 = row.get(0)?;
            let job_id: Option<String> = row.get(1)?;
            let provider: Option<String> = row.get(2)?;
            let model: Option<String> = row.get(3)?;
            let input_tokens: Option<i64> = row.get(4)?;
            let output_tokens: Option<i64> = row.get(5)?;
            let total_tokens: Option<i64> = row.get(6)?;
            let audio_seconds: Option<f64> = row.get(7)?;
            let estimated_cost_usd: Option<f64> = row.get(8)?;
            let raw_json: Option<String> = row.get(9)?;
            let recorded_at: String = row.get(10)?;
            Ok((
                id,
                job_id,
                provider,
                model,
                input_tokens,
                output_tokens,
                total_tokens,
                audio_seconds,
                estimated_cost_usd,
                raw_json,
                recorded_at,
            ))
        })?;

        let mut out = Vec::new();
        for row in rows {
            let (
                id,
                job_id,
                provider,
                model,
                input_tokens,
                output_tokens,
                total_tokens,
                audio_seconds,
                estimated_cost_usd,
                raw_json,
                recorded_at,
            ) = row?;
            let raw = raw_json
                .as_deref()
                .map(serde_json::from_str::<Value>)
                .transpose()?;
            out.push(StoredApiUsage {
                id,
                job_id,
                record: ApiUsageRecord {
                    input_tokens: input_tokens.map(|v| v.max(0) as u64),
                    output_tokens: output_tokens.map(|v| v.max(0) as u64),
                    total_tokens: total_tokens.map(|v| v.max(0) as u64),
                    audio_seconds,
                    estimated_cost_usd,
                    model,
                    provider,
                    raw,
                },
                recorded_at,
            });
        }
        Ok(out)
    }
}

fn upsert_request_tx(tx: &Transaction<'_>, request: &TranscriptionRequest) -> Result<()> {
    let job_ids_json = serde_json::to_string(&request.job_ids)?;
    tx.execute(
        "INSERT INTO requests (id, title, created_at, job_ids_json) \
         VALUES (?1, ?2, ?3, ?4) \
         ON CONFLICT(id) DO UPDATE SET \
             title = excluded.title, \
             created_at = excluded.created_at, \
             job_ids_json = excluded.job_ids_json",
        params![request.id, request.title, request.created_at, job_ids_json],
    )?;
    Ok(())
}

fn upsert_job_tx(tx: &Transaction<'_>, job: &Job) -> Result<()> {
    let engine_json = job
        .engine
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let usage_json = job
        .usage
        .as_ref()
        .map(serde_json::to_string)
        .transpose()?;
    let options_json = serde_json::to_string(&job.options)?;
    let status_str = serialize_enum_str(&job.status)?;
    let post_process_mode = job
        .post_process_mode
        .as_ref()
        .map(PostProcessMode::as_str);

    tx.execute(
        "INSERT INTO jobs (id, request_id, display_name, engine_json, usage_json, microphone, \
         file_id, file_name, file_path, options_json, status, created_at, message, \
         post_process_mode, post_processed_text) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13, ?14, ?15) \
         ON CONFLICT(id) DO UPDATE SET \
             request_id = excluded.request_id, \
             display_name = excluded.display_name, \
             engine_json = excluded.engine_json, \
             usage_json = excluded.usage_json, \
             microphone = excluded.microphone, \
             file_id = excluded.file_id, \
             file_name = excluded.file_name, \
             file_path = excluded.file_path, \
             options_json = excluded.options_json, \
             status = excluded.status, \
             created_at = excluded.created_at, \
             message = excluded.message, \
             post_process_mode = excluded.post_process_mode, \
             post_processed_text = excluded.post_processed_text",
        params![
            job.id,
            job.request_id.as_deref(),
            job.display_name.as_deref(),
            engine_json,
            usage_json,
            i64::from(job.microphone),
            job.file.id,
            job.file.name,
            job.file.path,
            options_json,
            status_str,
            job.created_at,
            job.message.as_deref(),
            post_process_mode,
            job.post_processed_text.as_deref(),
        ],
    )?;

    tx.execute("DELETE FROM segments WHERE job_id = ?1", params![job.id])?;
    tx.execute(
        "DELETE FROM history_fts WHERE job_id = ?1",
        params![job.id],
    )?;

    let label = job
        .display_name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&job.file.name);
    if !label.trim().is_empty() {
        tx.execute(
            "INSERT INTO history_fts (job_id, kind, content) VALUES (?1, 'job', ?2)",
            params![job.id, label],
        )?;
    }

    for (idx, seg) in job.segments.iter().enumerate() {
        insert_segment_tx(tx, &job.id, idx as i64, seg)?;
        if !seg.text.trim().is_empty() {
            tx.execute(
                "INSERT INTO history_fts (job_id, kind, content) VALUES (?1, 'segment', ?2)",
                params![job.id, seg.text],
            )?;
        }
    }

    Ok(())
}

fn insert_segment_tx(
    tx: &Transaction<'_>,
    job_id: &str,
    seq: i64,
    segment: &Segment,
) -> Result<()> {
    let timing = segment
        .timing
        .as_ref()
        .map(serialize_enum_str)
        .transpose()?;
    let words_json = serde_json::to_string(&segment.words)?;

    tx.execute(
        "INSERT INTO segments (job_id, seq, timing, start_sec, end_sec, text, words_json) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7)",
        params![
            job_id,
            seq,
            timing,
            segment.start,
            segment.end,
            segment.text,
            words_json
        ],
    )?;
    Ok(())
}

fn row_to_request(row: &rusqlite::Row<'_>) -> rusqlite::Result<TranscriptionRequest> {
    let id: String = row.get(0)?;
    let title: String = row.get(1)?;
    let created_at: String = row.get(2)?;
    let job_ids_json: String = row.get(3)?;
    let job_ids: Vec<String> = serde_json::from_str(&job_ids_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
    })?;
    Ok(TranscriptionRequest {
        id,
        title,
        created_at,
        job_ids,
    })
}

fn row_to_job_without_segments(row: &rusqlite::Row<'_>) -> rusqlite::Result<Job> {
    let id: String = row.get(0)?;
    let request_id: Option<String> = row.get(1)?;
    let display_name: Option<String> = row.get(2)?;
    let engine_json: Option<String> = row.get(3)?;
    let usage_json: Option<String> = row.get(4)?;
    let microphone: i64 = row.get(5)?;
    let file_id: String = row.get(6)?;
    let file_name: String = row.get(7)?;
    let file_path: String = row.get(8)?;
    let options_json: String = row.get(9)?;
    let status_str: String = row.get(10)?;
    let created_at: String = row.get(11)?;
    let message: Option<String> = row.get(12)?;
    let post_process_mode_str: Option<String> = row.get(13)?;
    let post_processed_text: Option<String> = row.get(14)?;

    let engine: Option<EngineProfile> = engine_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(3, rusqlite::types::Type::Text, Box::new(e))
        })?;
    let usage: Option<ApiUsageRecord> = usage_json
        .as_deref()
        .map(serde_json::from_str)
        .transpose()
        .map_err(|e| {
            rusqlite::Error::FromSqlConversionFailure(4, rusqlite::types::Type::Text, Box::new(e))
        })?;
    let options: Options = serde_json::from_str(&options_json).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(9, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let status: JobStatus = deserialize_enum_str(&status_str).map_err(|e| {
        rusqlite::Error::FromSqlConversionFailure(10, rusqlite::types::Type::Text, Box::new(e))
    })?;
    let post_process_mode = post_process_mode_str.as_deref().map(PostProcessMode::parse);

    Ok(Job {
        id,
        request_id,
        display_name,
        engine,
        usage,
        microphone: microphone != 0,
        file: AudioFile {
            id: file_id,
            name: file_name,
            path: file_path,
        },
        options,
        segments: Vec::new(),
        status,
        created_at,
        message,
        post_process_mode,
        post_processed_text,
    })
}

fn build_segment(
    timing_str: Option<String>,
    start: f64,
    end: f64,
    text: String,
    words_json: &str,
) -> Result<Segment> {
    let timing: Option<SegmentTiming> = timing_str
        .as_deref()
        .map(deserialize_enum_str)
        .transpose()?;
    let words: Vec<WordTimestamp> = serde_json::from_str(words_json)?;
    Ok(Segment {
        timing,
        start,
        end,
        text,
        words,
    })
}

fn serialize_enum_str<T: Serialize>(value: &T) -> Result<String> {
    match serde_json::to_value(value)? {
        Value::String(s) => Ok(s),
        other => Err(StorageError::Validation(format!(
            "Expected string enum serialization, got {other}"
        ))),
    }
}

fn deserialize_enum_str<T: for<'de> Deserialize<'de>>(raw: &str) -> Result<T> {
    Ok(serde_json::from_value(Value::String(raw.to_string()))?)
}

fn find_existing(dirs: &[&Path], file_name: &str) -> Option<PathBuf> {
    dirs.iter()
        .map(|d| d.join(file_name))
        .find(|p| p.is_file())
}

fn ensure_backup(path: &Path) -> Result<()> {
    let backup = PathBuf::from(format!("{}.backup", path.display()));
    if !backup.exists() {
        fs::copy(path, backup)?;
    }
    Ok(())
}

#[derive(Deserialize)]
struct HistoryV2File {
    version: Value,
    jobs: Vec<Job>,
    requests: Vec<TranscriptionRequest>,
}

fn parse_history_v2(path: &Path) -> Result<(Vec<TranscriptionRequest>, Vec<Job>)> {
    let raw = fs::read_to_string(path)?;
    let parsed: HistoryV2File =
        serde_json::from_str(&raw).map_err(|err| StorageError::CorruptData {
            path: path.to_path_buf(),
            message: format!("Invalid history-v2.json (original file preserved): {err}"),
        })?;
    if parsed.version.as_u64() != Some(2) {
        return Err(StorageError::CorruptData {
            path: path.to_path_buf(),
            message: "Unsupported history-v2.json version (original file preserved)".to_string(),
        });
    }
    Ok((parsed.requests, parsed.jobs))
}

fn parse_legacy_jobs(path: &Path) -> Result<(Vec<TranscriptionRequest>, Vec<Job>)> {
    let raw = fs::read_to_string(path)?;
    let mut jobs: Vec<Job> =
        serde_json::from_str(&raw).map_err(|err| StorageError::CorruptData {
            path: path.to_path_buf(),
            message: format!("Invalid legacy jobs.json (original file preserved): {err}"),
        })?;

    let mut requests = Vec::with_capacity(jobs.len());
    for job in &mut jobs {
        let req_id = Uuid::new_v4().to_string();
        job.request_id = Some(req_id.clone());
        let title = if job.file.name.trim().is_empty() {
            "Transcrição importada".to_string()
        } else {
            job.file.name.clone()
        };
        let created_at = if job.created_at.trim().is_empty() {
            Utc::now().to_rfc3339()
        } else {
            job.created_at.clone()
        };
        requests.push(TranscriptionRequest {
            id: req_id,
            title,
            created_at,
            job_ids: vec![job.id.clone()],
        });
    }
    Ok((requests, jobs))
}

/// Converts arbitrary user input into a safe FTS5 prefix query, escaping quotes
/// and stripping operators that could trigger syntax errors.
fn sanitize_fts_query(raw: &str) -> Option<String> {
    let mut terms = Vec::new();
    let mut current = String::new();
    for ch in raw.chars() {
        if ch.is_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            terms.push(format!("\"{current}\"*"));
            current.clear();
        }
    }
    if !current.is_empty() {
        terms.push(format!("\"{current}\"*"));
    }
    if terms.is_empty() {
        None
    } else {
        Some(terms.join(" "))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use voztra_protocol::ModelId;

    fn sample_job(id: &str, request_id: Option<&str>, status: JobStatus) -> Job {
        Job {
            id: id.to_string(),
            request_id: request_id.map(str::to_string),
            display_name: Some("Reunião de produto".to_string()),
            engine: None,
            usage: None,
            microphone: false,
            file: AudioFile {
                id: format!("file-{id}"),
                name: "reuniao.wav".to_string(),
                path: "/tmp/reuniao.wav".to_string(),
            },
            options: Options::default(),
            segments: vec![Segment {
                timing: Some(SegmentTiming::Provider),
                start: 0.0,
                end: 2.5,
                text: "Discutimos a arquitetura Rust do Voztra.".to_string(),
                words: vec![WordTimestamp {
                    word: "Voztra".to_string(),
                    start: 1.8,
                    end: 2.4,
                    probability: Some(0.98),
                }],
            }],
            status,
            created_at: "2026-12-18T12:00:00Z".to_string(),
            message: None,
            post_process_mode: Some(PostProcessMode::Summary),
            post_processed_text: Some("Resumo".to_string()),
        }
    }

    #[test]
    fn crud_fts5_diacritics_and_words_roundtrip() {
        let mut store = HistoryStore::open_in_memory().unwrap();
        let req = TranscriptionRequest {
            id: "req-1".to_string(),
            title: "Sprint".to_string(),
            created_at: "2026-12-18T12:00:00Z".to_string(),
            job_ids: vec!["job-1".to_string()],
        };
        let job = sample_job("job-1", Some("req-1"), JobStatus::Complete);
        store.upsert_request(&req).unwrap();
        store.upsert_job(&job).unwrap();

        store
            .append_segment(
                "job-1",
                &Segment {
                    timing: Some(SegmentTiming::Approximate),
                    start: 2.5,
                    end: 5.0,
                    text: "Próxima etapa: otimização de áudio.".to_string(),
                    words: vec![],
                },
            )
            .unwrap();

        let loaded = store.load_all().unwrap();
        assert_eq!(loaded.requests, vec![req]);
        assert_eq!(loaded.jobs.len(), 1);
        assert_eq!(loaded.jobs[0].segments.len(), 2);
        assert_eq!(loaded.jobs[0].segments[0].words.len(), 1);
        assert_eq!(loaded.jobs[0].segments[0].words[0].word, "Voztra");

        // Diacritic-insensitive + punctuation-safe FTS5 search
        let hits = store.search_history("otimizacao audio!").unwrap();
        assert_eq!(hits.len(), 1);
        assert_eq!(hits[0].job_id, "job-1");

        // Rename updates FTS5 index
        store.rename_job("job-1", "Planejamento Q1").unwrap();
        assert_eq!(store.search_history("Planejamento").unwrap().len(), 1);
        assert!(store.search_history("Reunião").unwrap().is_empty());

        store.rename_request("req-1", "Sprint 42").unwrap();
        assert_eq!(
            store.get_request("req-1").unwrap().unwrap().title,
            "Sprint 42"
        );

        // Delete job removes from request.job_ids and FTS
        store.delete_job("job-1").unwrap();
        assert!(store.load_all().unwrap().jobs.is_empty());
        assert!(
            store
                .get_request("req-1")
                .unwrap()
                .unwrap()
                .job_ids
                .is_empty()
        );
        assert!(store.search_history("Planejamento").unwrap().is_empty());
    }

    #[test]
    fn delete_request_cascades_jobs_segments_and_fts() {
        let mut store = HistoryStore::open_in_memory().unwrap();
        let req = TranscriptionRequest {
            id: "req-a".to_string(),
            title: "Lote".to_string(),
            created_at: "2026-12-18T12:00:00Z".to_string(),
            job_ids: vec!["j1".to_string()],
        };
        store.upsert_request(&req).unwrap();
        store
            .upsert_job(&sample_job("j1", Some("req-a"), JobStatus::Complete))
            .unwrap();
        store.delete_request("req-a").unwrap();

        let all = store.load_all().unwrap();
        assert!(all.requests.is_empty());
        assert!(all.jobs.is_empty());
        assert!(store.search_history("arquitetura").unwrap().is_empty());
    }

    #[test]
    fn migrates_history_v2_from_legacy_dir_and_recovers_running_jobs() {
        let data = TempDir::new().unwrap();
        let legacy = TempDir::new().unwrap();
        let v2_path = legacy.path().join("history-v2.json");
        let v2_json = serde_json::json!({
            "version": 2,
            "requests": [{
                "id": "r1",
                "title": "Importado v2",
                "createdAt": "2026-12-01T00:00:00Z",
                "jobIds": ["j1"]
            }],
            "jobs": [sample_job("j1", Some("r1"), JobStatus::Running)]
        });
        fs::write(&v2_path, serde_json::to_string_pretty(&v2_json).unwrap()).unwrap();

        let store = HistoryStore::open_with_legacy(data.path(), &[legacy.path()]).unwrap();
        assert!(legacy.path().join("history-v2.json.backup").exists());
        let all = store.load_all().unwrap();
        assert_eq!(all.requests.len(), 1);
        assert_eq!(all.jobs.len(), 1);
        assert_eq!(all.jobs[0].status, JobStatus::Interrupted);
        assert_eq!(store.search_history("Voztra").unwrap().len(), 1);
    }

    #[test]
    fn migrates_legacy_jobs_json_and_recovers_queued_jobs() {
        let data = TempDir::new().unwrap();
        let jobs_path = data.path().join("jobs.json");
        let mut legacy_job = sample_job("j-legacy", None, JobStatus::Queued);
        legacy_job.file.name = "gravacao.mp3".to_string();
        fs::write(&jobs_path, serde_json::to_string(&[legacy_job]).unwrap()).unwrap();

        let store = HistoryStore::open(data.path()).unwrap();
        assert!(data.path().join("jobs.json.backup").exists());

        let all = store.load_all().unwrap();
        assert_eq!(all.requests.len(), 1);
        assert_eq!(all.requests[0].title, "gravacao.mp3");
        assert_eq!(all.jobs.len(), 1);
        assert_eq!(all.jobs[0].request_id.as_deref(), Some(all.requests[0].id.as_str()));
        assert_eq!(all.jobs[0].status, JobStatus::Interrupted);
    }

    #[test]
    fn corrupt_legacy_history_fails_and_preserves_file() {
        let data = TempDir::new().unwrap();
        let v2_path = data.path().join("history-v2.json");
        fs::write(&v2_path, "{corrupt").unwrap();

        let err = HistoryStore::open(data.path());
        assert!(matches!(err, Err(StorageError::CorruptData { .. })));
        assert_eq!(fs::read_to_string(&v2_path).unwrap(), "{corrupt");
    }

    #[test]
    fn api_usage_record_and_filter() {
        let store = HistoryStore::open_in_memory().unwrap();
        let rec1 = ApiUsageRecord {
            input_tokens: Some(100),
            output_tokens: Some(50),
            total_tokens: Some(150),
            audio_seconds: Some(30.0),
            estimated_cost_usd: Some(0.003),
            model: Some("whisper-1".to_string()),
            provider: Some("openai".to_string()),
            raw: Some(serde_json::json!({"ok": true})),
        };
        let rec2 = ApiUsageRecord {
            input_tokens: Some(200),
            output_tokens: Some(80),
            total_tokens: Some(280),
            audio_seconds: Some(60.0),
            estimated_cost_usd: Some(0.005),
            model: Some("gemini-2.5-flash".to_string()),
            provider: Some("gemini".to_string()),
            raw: None,
        };
        let id1 = store
            .record_api_usage(Some("j1"), &rec1, Some("2026-12-10T10:00:00Z"))
            .unwrap();
        store
            .record_api_usage(Some("j2"), &rec2, Some("2026-12-15T10:00:00Z"))
            .unwrap();

        let all = store.query_api_usage(&ApiUsageFilter::default()).unwrap();
        assert_eq!(all.len(), 2);
        assert_eq!(all[0].id, id1);
        assert_eq!(all[0].record, rec1);

        let filtered = store
            .query_api_usage(&ApiUsageFilter {
                provider: Some("gemini".to_string()),
                since: Some("2026-12-12T00:00:00Z".to_string()),
                limit: Some(10),
                ..Default::default()
            })
            .unwrap();
        assert_eq!(filtered.len(), 1);
        assert_eq!(filtered[0].record, rec2);
    }

    #[test]
    fn fts_query_sanitizer_handles_special_syntax() {
        assert_eq!(sanitize_fts_query("   !!! "), None);
        assert_eq!(
            sanitize_fts_query("foo:bar \"baz\" (test)"),
            Some("\"foo\"* \"bar\"* \"baz\"* \"test\"*".to_string())
        );
        let store = HistoryStore::open_in_memory().unwrap();
        assert!(store.search_history("NOT OR \"unclosed:(").unwrap().is_empty());
    }

    #[test]
    fn custom_model_id_survives_sqlite_roundtrip() {
        let mut store = HistoryStore::open_in_memory().unwrap();
        let mut job = sample_job("jc", None, JobStatus::Complete);
        job.options.model = ModelId::Custom("my-pt-model".to_string());
        store.upsert_job(&job).unwrap();

        let loaded = store.get_job("jc").unwrap().unwrap();
        assert_eq!(
            loaded.options.model,
            ModelId::Custom("my-pt-model".to_string())
        );
    }
}
