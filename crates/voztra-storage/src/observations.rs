//! Atomic JSON persistence for memory peak observations and benchmark results.

use std::fs;
use std::path::{Path, PathBuf};

use voztra_protocol::{BenchmarkResult, ModelId, Observation};

use crate::atomic::write_json_pretty_atomic;
use crate::error::{Result, StorageError};

/// Persisted list of hardware peak memory observations and benchmark results.
#[derive(Debug, Clone)]
pub struct ObservationStore {
    path: PathBuf,
    observations: Vec<Observation>,
}

impl ObservationStore {
    /// Opens `observations.json`, returning an empty store if missing.
    /// Corrupt files fail cleanly without modifying the original file.
    pub fn open(path: impl Into<PathBuf>) -> Result<Self> {
        let path = path.into();
        let observations = if path.exists() {
            let raw = fs::read_to_string(&path)?;
            serde_json::from_str::<Vec<Observation>>(&raw).map_err(|err| {
                StorageError::CorruptData {
                    path: path.clone(),
                    message: err.to_string(),
                }
            })?
        } else {
            Vec::new()
        };
        Ok(Self { path, observations })
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn observations(&self) -> &[Observation] {
        &self.observations
    }

    pub fn find(&self, model: &ModelId, device: &str, compute_type: &str) -> Option<&Observation> {
        self.observations.iter().find(|obs| {
            &obs.model == model && obs.device == device && obs.compute_type == compute_type
        })
    }

    /// Records a peak memory observation for `(model, device, compute_type)`.
    /// Keeps the highest observed `peak_ram`, preserves an existing benchmark
    /// when `observation.benchmark` is `None`, and saves atomically.
    pub fn record(&mut self, observation: Observation) -> Result<()> {
        if let Some(existing) = self.observations.iter_mut().find(|obs| {
            obs.model == observation.model
                && obs.device == observation.device
                && obs.compute_type == observation.compute_type
        }) {
            existing.peak_ram = existing.peak_ram.max(observation.peak_ram);
            existing.last_ram = observation.last_ram;
            existing.date = observation.date;
            if observation.benchmark.is_some() {
                existing.benchmark = observation.benchmark;
            }
        } else {
            self.observations.push(observation);
        }
        self.save()
    }

    /// Records a benchmark result, updating or creating the matching observation entry.
    pub fn record_benchmark(
        &mut self,
        result: BenchmarkResult,
        date: impl Into<String>,
    ) -> Result<()> {
        let obs = Observation {
            model: result.options.model.clone(),
            device: result.options.device.clone(),
            compute_type: result.options.compute_type.clone(),
            peak_ram: result.peak_ram,
            last_ram: result.peak_ram,
            date: date.into(),
            benchmark: Some(result),
        };
        self.record(obs)
    }

    /// Atomically writes all observations to disk.
    pub fn save(&self) -> Result<()> {
        write_json_pretty_atomic(&self.path, &self.observations)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tempfile::TempDir;
    use voztra_protocol::Options;

    #[test]
    fn records_merges_peaks_and_persists_benchmarks() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("observations.json");

        let mut store = ObservationStore::open(&path).unwrap();
        assert!(store.observations().is_empty());

        store
            .record(Observation {
                model: ModelId::Small,
                device: "cpu".to_string(),
                compute_type: "q8_0".to_string(),
                peak_ram: 1000,
                last_ram: 900,
                date: "2026-12-01T00:00:00Z".to_string(),
                benchmark: None,
            })
            .unwrap();

        let bench = BenchmarkResult {
            duration: 10.0,
            elapsed: 2.5,
            speed: 4.0,
            peak_ram: 1200,
            options: Options::default(),
        };
        store
            .record_benchmark(bench.clone(), "2026-12-02T00:00:00Z")
            .unwrap();

        // Recording a smaller peak keeps the larger peak and existing benchmark.
        store
            .record(Observation {
                model: ModelId::Small,
                device: "cpu".to_string(),
                compute_type: "q8_0".to_string(),
                peak_ram: 800,
                last_ram: 750,
                date: "2026-12-03T00:00:00Z".to_string(),
                benchmark: None,
            })
            .unwrap();

        let reloaded = ObservationStore::open(&path).unwrap();
        assert_eq!(reloaded.observations().len(), 1);
        let obs = reloaded.find(&ModelId::Small, "cpu", "q8_0").unwrap();
        assert_eq!(obs.peak_ram, 1200);
        assert_eq!(obs.last_ram, 750);
        assert_eq!(obs.benchmark, Some(bench));
    }

    #[test]
    fn corrupt_file_fails_and_is_preserved() {
        let dir = TempDir::new().unwrap();
        let path = dir.path().join("observations.json");
        fs::write(&path, "{not json").unwrap();

        let err = ObservationStore::open(&path).unwrap_err();
        assert!(matches!(err, StorageError::CorruptData { .. }));
        assert_eq!(fs::read_to_string(&path).unwrap(), "{not json");
    }
}
