//! Thread-safe NDJSON writer for worker `stdout`.

use std::io::{self, Write};
use std::sync::{Arc, Mutex};

use voztra_protocol::WorkerEvent;

/// Serializes `WorkerEvent` values as single flushed NDJSON lines on `stdout`.
#[derive(Clone, Default)]
pub struct EventWriter {
    stdout: Arc<Mutex<()>>,
}

impl EventWriter {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn emit(&self, event: &WorkerEvent) -> io::Result<()> {
        let json = serde_json::to_string(event)
            .map_err(|err| io::Error::new(io::ErrorKind::InvalidData, err))?;
        let _guard = self.stdout.lock().expect("stdout mutex poisoned");
        let mut out = io::stdout().lock();
        out.write_all(json.as_bytes())?;
        out.write_all(b"\n")?;
        out.flush()
    }

    pub fn emit_error(
        &self,
        request_id: Option<String>,
        generation: Option<u64>,
        job_id: Option<String>,
        message: impl Into<String>,
    ) {
        let _ = self.emit(&WorkerEvent::Error {
            request_id,
            generation,
            job_id,
            message: message.into(),
        });
    }

    pub fn emit_response_ok(
        &self,
        request_id: Option<String>,
        generation: Option<u64>,
        result: Option<serde_json::Value>,
    ) {
        let _ = self.emit(&WorkerEvent::Response {
            request_id,
            generation,
            ok: true,
            result,
            message: None,
        });
    }

    pub fn emit_response_err(
        &self,
        request_id: Option<String>,
        generation: Option<u64>,
        message: impl Into<String>,
    ) {
        let _ = self.emit(&WorkerEvent::Response {
            request_id,
            generation,
            ok: false,
            result: None,
            message: Some(message.into()),
        });
    }
}
