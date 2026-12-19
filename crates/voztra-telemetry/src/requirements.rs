//! Model hardware requirements, 13-CPU Geekbench reference base, and quantized RAM/VRAM estimates.
//!
//! Reference scores are public Geekbench multi-core baselines from Voztra v1.5
//! (`reference_date: "14/09/2026"`), not Whisper benchmark measurements.

use voztra_protocol::{ModelId, ModelQuantization};

/// Date of the public Geekbench CPU reference snapshot carried from Voztra v1.5.
pub const REFERENCE_DATE: &str = "14/09/2026";

const GEEKBENCH_SOURCE: &str = "https://browser.geekbench.com/processors/";
const DEFAULT_CPU_SLUG: &str = "amd-ryzen-5-3600";
const GIB: u64 = 1024 * 1024 * 1024;
const MIB: u64 = 1024 * 1024;

/// A reference CPU entry with its Geekbench multi-core score and source slug.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CpuReference {
    pub name: &'static str,
    pub score: u32,
    pub slug: &'static str,
}

impl CpuReference {
    /// Full Geekbench processor reference URL.
    pub fn source_url(&self) -> String {
        format!("{GEEKBENCH_SOURCE}{}", self.slug)
    }
}

/// Exact 13-CPU reference table ported from Voztra v1.5 `requirements.ts`.
pub const REFERENCE_CPUS: [CpuReference; 13] = [
    CpuReference {
        name: "Intel Core i3-1115G4",
        score: 2437,
        slug: "intel-core-i3-1115g4",
    },
    CpuReference {
        name: "AMD Ryzen 5 3600",
        score: 7358,
        slug: "amd-ryzen-5-3600",
    },
    CpuReference {
        name: "AMD Ryzen 5 5600",
        score: 9178,
        slug: "amd-ryzen-5-5600",
    },
    CpuReference {
        name: "AMD Ryzen 5 7600",
        score: 13189,
        slug: "amd-ryzen-5-7600",
    },
    CpuReference {
        name: "AMD Ryzen 9 5950X",
        score: 15297,
        slug: "amd-ryzen-9-5950x",
    },
    CpuReference {
        name: "Intel Core i3-12100",
        score: 6983,
        slug: "intel-core-i5-12400",
    },
    CpuReference {
        name: "Intel Core i5-12400",
        score: 8641,
        slug: "intel-core-i5-12400",
    },
    CpuReference {
        name: "Intel Core i5-12400F",
        score: 9435,
        slug: "intel-core-i5-12400",
    },
    CpuReference {
        name: "Intel Core i7-12700K",
        score: 15497,
        slug: "intel-core-i5-12400",
    },
    CpuReference {
        name: "AMD Ryzen 7 5700X",
        score: 10727,
        slug: "amd-ryzen-5-5600",
    },
    CpuReference {
        name: "AMD Ryzen 5 5600X",
        score: 9249,
        slug: "amd-ryzen-5-5600",
    },
    CpuReference {
        name: "AMD Ryzen 5 7600X",
        score: 13668,
        slug: "amd-ryzen-5-7600",
    },
    CpuReference {
        name: "AMD Ryzen 7 7700",
        score: 15250,
        slug: "amd-ryzen-5-7600",
    },
];

/// Classification of the host CPU relative to a model's minimum and recommended CPUs (±10% margin).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CpuComparison {
    AboveRecommended,
    MeetsRecommended,
    MeetsMinimum,
    BelowMinimum,
    Unknown,
}

impl CpuComparison {
    /// Portuguese label matching Voztra v1.5 UI wording.
    pub const fn as_pt_br(self) -> &'static str {
        match self {
            Self::AboveRecommended => "Acima do recomendado",
            Self::MeetsRecommended => "Atende ao recomendado",
            Self::MeetsMinimum => "Atende à referência mínima",
            Self::BelowMinimum => "Abaixo da referência mínima",
            Self::Unknown => "Sem dados suficientes para comparar",
        }
    }

    /// Stable i18n key for UI rendering.
    pub const fn i18n_key(self) -> &'static str {
        match self {
            Self::AboveRecommended => "requirements.cpu.above_recommended",
            Self::MeetsRecommended => "requirements.cpu.meets_recommended",
            Self::MeetsMinimum => "requirements.cpu.meets_minimum",
            Self::BelowMinimum => "requirements.cpu.below_minimum",
            Self::Unknown => "requirements.cpu.unknown",
        }
    }
}

/// Strips `(R)` and `(TM)` tokens (case-insensitive), collapses whitespace, and lowercases.
pub fn normalize_cpu_name(name: &str) -> String {
    let mut stripped = String::with_capacity(name.len());
    let mut rest = name;
    while !rest.is_empty() {
        let lower_prefix = rest.as_bytes().first().copied().unwrap_or_default() == b'(';
        if lower_prefix {
            if rest.len() >= 3 && rest.as_bytes()[..3].eq_ignore_ascii_case(b"(r)") {
                rest = &rest[3..];
                continue;
            }
            if rest.len() >= 4 && rest.as_bytes()[..4].eq_ignore_ascii_case(b"(tm)") {
                rest = &rest[4..];
                continue;
            }
        }
        let Some(ch) = rest.chars().next() else {
            break;
        };
        stripped.push(ch);
        rest = &rest[ch.len_utf8()..];
    }

    let mut out = String::with_capacity(stripped.len());
    let mut pending_space = false;
    for ch in stripped.chars() {
        if ch.is_whitespace() {
            if !out.is_empty() {
                pending_space = true;
            }
        } else {
            if pending_space {
                out.push(' ');
                pending_space = false;
            }
            out.extend(ch.to_lowercase());
        }
    }
    out
}

/// Detects a reference CPU from a raw OS CPU brand string using word-boundary suffix matching.
pub fn detect_cpu(name: &str) -> Option<&'static CpuReference> {
    let cleaned = normalize_cpu_name(name);
    REFERENCE_CPUS.iter().find(|cpu| {
        let short = cpu
            .name
            .strip_prefix("AMD ")
            .or_else(|| cpu.name.strip_prefix("Intel Core "))
            .unwrap_or(cpu.name)
            .to_ascii_lowercase();
        let mut start = 0;
        while let Some(rel) = cleaned[start..].find(&short) {
            let idx = start + rel;
            let end = idx + short.len();
            let leading_ok = cleaned[..idx]
                .chars()
                .next_back()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            let trailing_ok = cleaned[end..]
                .chars()
                .next()
                .is_none_or(|c| !c.is_ascii_alphanumeric());
            if leading_ok && trailing_ok {
                return true;
            }
            let step = cleaned[idx..].chars().next().map_or(1, char::len_utf8);
            start = idx + step;
        }
        false
    })
}

/// Finds a reference CPU by exact catalog name.
pub fn find_reference_cpu(name: &str) -> Option<&'static CpuReference> {
    REFERENCE_CPUS.iter().find(|cpu| cpu.name == name)
}

/// Returns the Geekbench reference URL for a catalog CPU name (falling back to Ryzen 5 3600).
pub fn cpu_source(name: &str) -> String {
    let slug = find_reference_cpu(name).map_or(DEFAULT_CPU_SLUG, |c| c.slug);
    format!("{GEEKBENCH_SOURCE}{slug}")
}

/// Compares `actual_name` against `minimum` and `recommended` reference CPUs using a ±10% margin.
pub fn compare_cpu(actual_name: &str, minimum: &str, recommended: &str) -> CpuComparison {
    let (Some(actual), Some(min), Some(rec)) = (
        detect_cpu(actual_name),
        find_reference_cpu(minimum),
        find_reference_cpu(recommended),
    ) else {
        return CpuComparison::Unknown;
    };

    compare_scores(actual.score, min.score, rec.score)
}

/// Compares raw scores against minimum and recommended scores using the exact v1.5 ±10% thresholds.
pub fn compare_scores(actual: u32, minimum: u32, recommended: u32) -> CpuComparison {
    let score = f64::from(actual);
    let rec = f64::from(recommended);
    let min = f64::from(minimum);
    if score > rec * 1.1 {
        CpuComparison::AboveRecommended
    } else if score >= rec * 0.9 {
        CpuComparison::MeetsRecommended
    } else if score >= min * 0.9 {
        CpuComparison::MeetsMinimum
    } else {
        CpuComparison::BelowMinimum
    }
}

/// High-level hardware recommendation ported from Voztra v1.5 `requirements.ts`.
#[derive(Debug, Clone, PartialEq)]
pub struct ModelRequirement {
    pub minimum: &'static str,
    pub recommended: &'static str,
    /// Minimum and recommended system RAM in GiB.
    pub ram_gib: [u32; 2],
    /// Minimum and recommended process RAM core range in GiB.
    pub core_gib: [f64; 2],
    /// Minimum and recommended GPU display labels.
    pub gpu: [String; 2],
    /// Minimum and recommended GPU VRAM in GiB.
    pub vram_gib: [u32; 2],
    /// Minimum and recommended GPU-mode process RAM range in GiB.
    pub gpu_core_gib: [f64; 2],
}

const R3600: &str = "AMD Ryzen 5 3600";
const R5600: &str = "AMD Ryzen 5 5600";
const R7600: &str = "AMD Ryzen 5 7600";
const R5950: &str = "AMD Ryzen 9 5950X";
const I3_1115G4: &str = "Intel Core i3-1115G4";
const I3_12100: &str = "Intel Core i3-12100";

fn base_requirement(model: &ModelId) -> ModelRequirement {
    let large = || ModelRequirement {
        minimum: R7600,
        recommended: R5950,
        ram_gib: [16, 32],
        core_gib: [5.0, 9.0],
        gpu: [
            "RTX 3060 12 GB".to_string(),
            "RTX 4060 Ti 16 GB".to_string(),
        ],
        vram_gib: [8, 12],
        gpu_core_gib: [3.0, 6.0],
    };

    match model {
        ModelId::Tiny => ModelRequirement {
            minimum: I3_1115G4,
            recommended: R3600,
            ram_gib: [4, 8],
            core_gib: [0.4, 1.0],
            gpu: ["GTX 1650 4 GB".to_string(), "RTX 2060 6 GB".to_string()],
            vram_gib: [2, 4],
            gpu_core_gib: [0.5, 1.5],
        },
        ModelId::Base => ModelRequirement {
            minimum: R3600,
            recommended: R5600,
            ram_gib: [4, 8],
            core_gib: [0.6, 1.5],
            gpu: ["GTX 1650 4 GB".to_string(), "RTX 2060 6 GB".to_string()],
            vram_gib: [2, 4],
            gpu_core_gib: [0.6, 2.0],
        },
        ModelId::Small => ModelRequirement {
            minimum: R3600,
            recommended: R7600,
            ram_gib: [8, 16],
            core_gib: [1.5, 3.0],
            gpu: ["GTX 1660 6 GB".to_string(), "RTX 3060 12 GB".to_string()],
            vram_gib: [4, 6],
            gpu_core_gib: [1.0, 3.0],
        },
        ModelId::Medium => ModelRequirement {
            minimum: R5600,
            recommended: R5950,
            ram_gib: [8, 16],
            core_gib: [3.0, 6.0],
            gpu: ["RTX 2060 6 GB".to_string(), "RTX 3060 12 GB".to_string()],
            vram_gib: [6, 8],
            gpu_core_gib: [2.0, 5.0],
        },
        ModelId::LargeV1 | ModelId::LargeV2 | ModelId::LargeV3 | ModelId::Custom(_) => large(),
        ModelId::Turbo => ModelRequirement {
            minimum: R5600,
            recommended: R7600,
            ram_gib: [8, 16],
            core_gib: [3.0, 5.0],
            gpu: ["RTX 2060 6 GB".to_string(), "RTX 3060 12 GB".to_string()],
            vram_gib: [6, 8],
            gpu_core_gib: [2.0, 5.0],
        },
    }
}

fn gpu_label_capacity_gb(label: &str) -> u32 {
    let bytes = label.as_bytes();
    let mut best = 0u32;
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i].is_ascii_digit() {
            let start = i;
            while i < bytes.len() && bytes[i].is_ascii_digit() {
                i += 1;
            }
            if label[i..].starts_with(" GB")
                && let Ok(val) = label[start..i].parse::<u32>()
            {
                best = val;
            }
        } else {
            i += 1;
        }
    }
    best
}

/// Computes v1.5-equivalent requirements adjusted for execution device and compute type.
pub fn estimate(model: &ModelId, gpu: bool, compute_type: &str) -> ModelRequirement {
    let base = base_requirement(model);
    let factor = if gpu {
        1.0
    } else {
        match compute_type {
            "float32" => 1.8,
            "int16" => 1.35,
            "float16" | "bfloat16" => 1.4,
            _ => 1.0,
        }
    };

    let vram_factor = if compute_type == "float32" {
        1.8
    } else if compute_type.starts_with("int8") {
        0.8
    } else {
        1.0
    };

    let vram_gib = [
        (f64::from(base.vram_gib[0]) * vram_factor).ceil() as u32,
        (f64::from(base.vram_gib[1]) * vram_factor).ceil() as u32,
    ];

    let base_core = if gpu {
        base.gpu_core_gib
    } else {
        base.core_gib
    };
    let core_gib = [
        (base_core[0] * factor * 10.0).round() / 10.0,
        (base_core[1] * factor * 10.0).round() / 10.0,
    ];

    let ram_gib = if compute_type == "float32" {
        [base.ram_gib[0] * 2, base.ram_gib[1] * 2]
    } else {
        base.ram_gib
    };

    let gpu_labels = [0, 1].map(|idx| {
        let label = &base.gpu[idx];
        let capacity = gpu_label_capacity_gb(label);
        if capacity >= vram_gib[idx] {
            label.clone()
        } else {
            format!("placa com {} GiB de VRAM ou mais", vram_gib[idx])
        }
    });

    ModelRequirement {
        minimum: if gpu { I3_12100 } else { base.minimum },
        recommended: if gpu { R3600 } else { base.recommended },
        ram_gib,
        core_gib,
        gpu: gpu_labels,
        vram_gib,
        gpu_core_gib: base.gpu_core_gib,
    }
}

/// Byte-level RAM and VRAM estimate for a `(ModelId, ModelQuantization)` pair.
///
/// Designed for `MemoryPreview` and Stage B VRAM pre-checks across `Q4_0`,
/// `Q5_0`, `Q5_1`, `Q8_0`, and `F16`. All byte fields strictly increase with
/// quantization weight rank.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MemoryEstimate {
    /// Approximate GGML model weight size on disk/memory in bytes.
    pub model_bytes: u64,
    /// Minimum runtime RAM required on CPU in bytes (weights + runtime buffers).
    pub ram_min_bytes: u64,
    /// Comfortable recommended runtime RAM on CPU in bytes.
    pub ram_recommended_bytes: u64,
    /// Minimum VRAM required on GPU in bytes (weights + KV/compute buffers).
    pub vram_min_bytes: u64,
    /// Comfortable recommended VRAM on GPU in bytes.
    pub vram_recommended_bytes: u64,
}

impl MemoryEstimate {
    /// Minimum RAM estimate expressed in GiB.
    pub fn ram_min_gib(&self) -> f64 {
        self.ram_min_bytes as f64 / GIB as f64
    }

    /// Recommended RAM estimate expressed in GiB.
    pub fn ram_recommended_gib(&self) -> f64 {
        self.ram_recommended_bytes as f64 / GIB as f64
    }

    /// Minimum VRAM estimate expressed in GiB.
    pub fn vram_min_gib(&self) -> f64 {
        self.vram_min_bytes as f64 / GIB as f64
    }

    /// Recommended VRAM estimate expressed in GiB.
    pub fn vram_recommended_gib(&self) -> f64 {
        self.vram_recommended_bytes as f64 / GIB as f64
    }
}

/// Approximate unquantized F16 GGML weight bytes and runtime overhead per model family.
fn model_memory_profile(model: &ModelId) -> (u64, u64, u64) {
    // (f16_weight_bytes, ram_overhead_bytes, vram_overhead_bytes)
    match model {
        ModelId::Tiny => (78 * MIB, 512 * MIB, 384 * MIB),
        ModelId::Base => (148 * MIB, 512 * MIB, 384 * MIB),
        ModelId::Small => (488 * MIB, 768 * MIB, 512 * MIB),
        ModelId::Medium => (1530 * MIB, 1024 * MIB, 768 * MIB),
        ModelId::Turbo => (1620 * MIB, 1024 * MIB, 768 * MIB),
        ModelId::LargeV1 | ModelId::LargeV2 | ModelId::LargeV3 | ModelId::Custom(_) => {
            (3100 * MIB, 1536 * MIB, 1024 * MIB)
        }
    }
}

/// Estimates disk/weight size, RAM, and VRAM requirements for a `(ModelId, ModelQuantization)`.
///
/// Guarantees strict monotonicity across `Q4_0 < Q5_0 < Q5_1 < Q8_0 < F16`.
pub fn estimate_quantized_memory(
    model: &ModelId,
    quantization: ModelQuantization,
) -> MemoryEstimate {
    let (f16_bytes, ram_overhead, vram_overhead) = model_memory_profile(model);
    let model_bytes = (f16_bytes as f64 * quantization.size_multiplier()).round() as u64;
    let ram_min_bytes = model_bytes + ram_overhead;
    let ram_recommended_bytes = model_bytes * 2 + ram_overhead + (512 * MIB);
    let vram_min_bytes = model_bytes + vram_overhead;
    let vram_recommended_bytes = model_bytes.saturating_mul(3) / 2 + vram_overhead + (512 * MIB);

    MemoryEstimate {
        model_bytes,
        ram_min_bytes,
        ram_recommended_bytes,
        vram_min_bytes,
        vram_recommended_bytes,
    }
}

/// Result of a VRAM pre-check before loading a quantized Whisper model on GPU.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum MemoryFit {
    Recommended,
    Minimum,
    Insufficient,
    Unknown,
}

/// Checks whether `free_vram_bytes` can safely host `(model, quantization)`.
pub fn check_vram_fit(
    model: &ModelId,
    quantization: ModelQuantization,
    free_vram_bytes: Option<u64>,
) -> MemoryFit {
    let Some(free) = free_vram_bytes else {
        return MemoryFit::Unknown;
    };
    let estimate = estimate_quantized_memory(model, quantization);
    if free >= estimate.vram_recommended_bytes {
        MemoryFit::Recommended
    } else if free >= estimate.vram_min_bytes {
        MemoryFit::Minimum
    } else {
        MemoryFit::Insufficient
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reference_table_has_exact_13_cpus_and_scores() {
        assert_eq!(REFERENCE_DATE, "14/09/2026");
        assert_eq!(REFERENCE_CPUS.len(), 13);
        let expected = [
            ("Intel Core i3-1115G4", 2437),
            ("AMD Ryzen 5 3600", 7358),
            ("AMD Ryzen 5 5600", 9178),
            ("AMD Ryzen 5 7600", 13189),
            ("AMD Ryzen 9 5950X", 15297),
            ("Intel Core i3-12100", 6983),
            ("Intel Core i5-12400", 8641),
            ("Intel Core i5-12400F", 9435),
            ("Intel Core i7-12700K", 15497),
            ("AMD Ryzen 7 5700X", 10727),
            ("AMD Ryzen 5 5600X", 9249),
            ("AMD Ryzen 5 7600X", 13668),
            ("AMD Ryzen 7 7700", 15250),
        ];
        for (cpu, (name, score)) in REFERENCE_CPUS.iter().zip(expected) {
            assert_eq!(cpu.name, name);
            assert_eq!(cpu.score, score);
            assert!(cpu.source_url().starts_with(GEEKBENCH_SOURCE));
        }
    }

    #[test]
    fn normalization_strips_trademarks_and_collapses_spaces() {
        assert_eq!(
            normalize_cpu_name("Intel(R) Core(TM)  i5-12400F   CPU @ 2.50GHz"),
            "intel core i5-12400f cpu @ 2.50ghz"
        );
        assert_eq!(
            normalize_cpu_name("AMD Ryzen(tm) 5   5600X  6-Core Processor"),
            "amd ryzen 5 5600x 6-core processor"
        );
    }

    #[test]
    fn detect_cpu_respects_word_boundary_suffixes() {
        let i5 = detect_cpu("12th Gen Intel(R) Core(TM) i5-12400").unwrap();
        assert_eq!(i5.name, "Intel Core i5-12400");
        assert_eq!(i5.score, 8641);

        let i5f = detect_cpu("12th Gen Intel(R) Core(TM) i5-12400F").unwrap();
        assert_eq!(i5f.name, "Intel Core i5-12400F");
        assert_eq!(i5f.score, 9435);

        let r5 = detect_cpu("AMD Ryzen 5 5600 6-Core Processor").unwrap();
        assert_eq!(r5.name, "AMD Ryzen 5 5600");
        assert_eq!(r5.score, 9178);

        let r5x = detect_cpu("AMD Ryzen 5 5600X 6-Core Processor").unwrap();
        assert_eq!(r5x.name, "AMD Ryzen 5 5600X");
        assert_eq!(r5x.score, 9249);

        let r7600x = detect_cpu("AMD Ryzen 5 7600X 6-Core Processor").unwrap();
        assert_eq!(r7600x.name, "AMD Ryzen 5 7600X");
        assert_eq!(r7600x.score, 13668);

        assert!(detect_cpu("Apple M4 Max").is_none());
        assert!(detect_cpu("AMD Ryzen 5 5600G").is_none());
        assert!(detect_cpu("Intel(R) Core(TM) i5-12400T").is_none());
        assert!(detect_cpu("Custom xi5-12400").is_none());
    }

    #[test]
    fn compare_cpu_ten_percent_boundaries() {
        // Unknown CPU
        assert_eq!(
            compare_cpu("Unknown CPU 9999", R3600, R7600),
            CpuComparison::Unknown
        );

        // Exact ±10% score boundaries for min=1000, rec=2000
        assert_eq!(
            compare_scores(2201, 1000, 2000),
            CpuComparison::AboveRecommended
        );
        assert_eq!(
            compare_scores(2200, 1000, 2000),
            CpuComparison::MeetsRecommended
        );
        assert_eq!(
            compare_scores(1800, 1000, 2000),
            CpuComparison::MeetsRecommended
        );
        assert_eq!(
            compare_scores(1799, 1000, 2000),
            CpuComparison::MeetsMinimum
        );
        assert_eq!(compare_scores(900, 1000, 2000), CpuComparison::MeetsMinimum);
        assert_eq!(compare_scores(899, 1000, 2000), CpuComparison::BelowMinimum);

        // Real CPU comparisons
        assert_eq!(
            compare_cpu("Intel Core i7-12700K", R3600, R7600),
            CpuComparison::AboveRecommended
        );
        assert_eq!(
            compare_cpu("AMD Ryzen 5 5600", R3600, R5600),
            CpuComparison::MeetsRecommended
        );
        assert_eq!(
            compare_cpu("AMD Ryzen 5 3600", R3600, R7600),
            CpuComparison::MeetsMinimum
        );
        assert_eq!(
            compare_cpu("Intel Core i3-1115G4", R3600, R7600),
            CpuComparison::BelowMinimum
        );
    }

    #[test]
    fn quantization_memory_estimates_strictly_increase() {
        let mut models = ModelId::BUILTIN.to_vec();
        models.push(ModelId::Custom("custom-ggml".to_string()));

        for model in models {
            let estimates: Vec<MemoryEstimate> = ModelQuantization::ALL
                .iter()
                .map(|q| estimate_quantized_memory(&model, *q))
                .collect();

            for pair in estimates.windows(2) {
                let lo = pair[0];
                let hi = pair[1];
                assert!(
                    lo.model_bytes < hi.model_bytes,
                    "{model}: model_bytes did not strictly increase"
                );
                assert!(
                    lo.ram_min_bytes < hi.ram_min_bytes,
                    "{model}: ram_min_bytes did not strictly increase"
                );
                assert!(
                    lo.ram_recommended_bytes < hi.ram_recommended_bytes,
                    "{model}: ram_recommended_bytes did not strictly increase"
                );
                assert!(
                    lo.vram_min_bytes < hi.vram_min_bytes,
                    "{model}: vram_min_bytes did not strictly increase"
                );
                assert!(
                    lo.vram_recommended_bytes < hi.vram_recommended_bytes,
                    "{model}: vram_recommended_bytes did not strictly increase"
                );
            }
        }
    }

    #[test]
    fn vram_fit_classification_matches_thresholds() {
        let est = estimate_quantized_memory(&ModelId::Medium, ModelQuantization::Q8_0);
        assert_eq!(
            check_vram_fit(&ModelId::Medium, ModelQuantization::Q8_0, None),
            MemoryFit::Unknown
        );
        assert_eq!(
            check_vram_fit(
                &ModelId::Medium,
                ModelQuantization::Q8_0,
                Some(est.vram_recommended_bytes)
            ),
            MemoryFit::Recommended
        );
        assert_eq!(
            check_vram_fit(
                &ModelId::Medium,
                ModelQuantization::Q8_0,
                Some(est.vram_min_bytes)
            ),
            MemoryFit::Minimum
        );
        assert_eq!(
            check_vram_fit(
                &ModelId::Medium,
                ModelQuantization::Q8_0,
                Some(est.vram_min_bytes.saturating_sub(1))
            ),
            MemoryFit::Insufficient
        );
    }

    #[test]
    fn v15_estimate_scales_fp32_and_int8_correctly() {
        let small_f32 = estimate(&ModelId::Small, true, "float32");
        assert_eq!(small_f32.vram_gib, [8, 11]);
        assert!(small_f32.gpu[0].contains("8 GiB"));
        assert_eq!(small_f32.minimum, I3_12100);
        assert_eq!(small_f32.recommended, R3600);

        let small_int8 = estimate(&ModelId::Small, true, "int8_float16");
        assert_eq!(small_int8.vram_gib, [4, 5]);
        assert_eq!(small_int8.gpu[0], "GTX 1660 6 GB");
    }

    #[test]
    fn cpu_source_uses_default_slug_for_unknown() {
        assert_eq!(
            cpu_source("Intel Core i3-1115G4"),
            "https://browser.geekbench.com/processors/intel-core-i3-1115g4"
        );
        assert_eq!(
            cpu_source("Nonexistent"),
            "https://browser.geekbench.com/processors/amd-ryzen-5-3600"
        );
    }
}
