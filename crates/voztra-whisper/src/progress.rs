//! Monotonic transcription progress tracking matching the v1.5 behavioral contract.

use std::time::Instant;

/// Snapshot of transcription progress emitted during inference.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ProgressUpdate {
    /// Percentage in `0.0..=99.0` while running, `100.0` only on completion.
    pub percent: Option<f64>,
    /// Monotonically non-decreasing processed audio seconds.
    pub processed: f64,
    /// Total known audio duration in seconds (0.0 if unknown).
    pub duration: f64,
    /// Wall-clock elapsed seconds since transcription started.
    pub elapsed: f64,
    /// Real-time factor (`processed / max(elapsed, 0.001)`).
    pub speed: f64,
    /// Estimated remaining wall-clock seconds, if duration and speed are positive.
    pub eta: Option<f64>,
}

/// Tracks monotonic progress over an audio stream.
#[derive(Debug, Clone)]
pub struct ProgressTracker {
    started: Instant,
    processed: f64,
}

impl ProgressTracker {
    pub fn new() -> Self {
        Self {
            started: Instant::now(),
            processed: 0.0,
        }
    }

    pub fn processed(&self) -> f64 {
        self.processed
    }

    /// Advances progress monotonically and caps `percent` at `99.0` until completion.
    pub fn update(&mut self, position: f64, duration: f64) -> ProgressUpdate {
        let clamped = if duration > 0.0 {
            position.max(0.0).min(duration)
        } else {
            position.max(0.0)
        };
        if clamped > self.processed {
            self.processed = clamped;
        }
        let elapsed = self.started.elapsed().as_secs_f64();
        let speed = self.processed / elapsed.max(0.001);
        let percent = if duration > 0.0 {
            Some((self.processed / duration * 100.0).min(99.0))
        } else {
            None
        };
        let eta = if duration > 0.0 && speed > 0.0 {
            Some((duration - self.processed).max(0.0) / speed)
        } else {
            None
        };
        ProgressUpdate {
            percent,
            processed: self.processed,
            duration,
            elapsed,
            speed,
            eta,
        }
    }

    /// Emits the final `100.0%` completion update.
    pub fn finish(&mut self, duration: f64) -> ProgressUpdate {
        let final_pos = if duration > 0.0 {
            duration.max(self.processed)
        } else {
            self.processed
        };
        self.processed = final_pos;
        let elapsed = self.started.elapsed().as_secs_f64();
        let speed = self.processed / elapsed.max(0.001);
        ProgressUpdate {
            percent: Some(100.0),
            processed: self.processed,
            duration,
            elapsed,
            speed,
            eta: Some(0.0),
        }
    }
}

impl Default for ProgressTracker {
    fn default() -> Self {
        Self::new()
    }
}
