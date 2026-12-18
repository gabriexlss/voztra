//! Usage partitioning without double counting application usage inside "other".

/// Percentage breakdown of a resource capacity (`app_pct + other_pct + free_pct == 100`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct UsageSplit {
    pub app_pct: f64,
    pub other_pct: f64,
    pub free_pct: f64,
}

#[inline]
fn finite_non_neg(value: f64) -> f64 {
    if value.is_finite() {
        value.max(0.0)
    } else {
        0.0
    }
}

/// Normalizes a `(total, used, app)` sample into non-overlapping percentages.
///
/// Exact port of Voztra v1.5 `splitUsage`:
/// - Non-finite or negative values are treated as `0.0`.
/// - Zero capacity returns `{ app_pct: 0.0, other_pct: 0.0, free_pct: 100.0 }`.
/// - `used` is clamped to `[0.0, total]`.
/// - `app` is clamped to `[0.0, occupied]`, preventing double counting in `other`.
pub fn split_usage(total: f64, used: f64, app: Option<f64>) -> UsageSplit {
    let capacity = finite_non_neg(total);
    if capacity == 0.0 {
        return UsageSplit {
            app_pct: 0.0,
            other_pct: 0.0,
            free_pct: 100.0,
        };
    }

    let occupied = finite_non_neg(used).min(capacity);
    let owned = finite_non_neg(app.unwrap_or(0.0)).min(occupied);

    UsageSplit {
        app_pct: (owned / capacity) * 100.0,
        other_pct: ((occupied - owned) / capacity) * 100.0,
        free_pct: ((capacity - occupied) / capacity) * 100.0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn assert_sums_to_100(split: UsageSplit) {
        assert!(split.app_pct.is_finite());
        assert!(split.other_pct.is_finite());
        assert!(split.free_pct.is_finite());
        assert!(split.app_pct >= 0.0);
        assert!(split.other_pct >= 0.0);
        assert!(split.free_pct >= 0.0);
        let sum = split.app_pct + split.other_pct + split.free_pct;
        assert!((sum - 100.0).abs() < 1e-9, "expected sum 100, got {sum}");
    }

    #[test]
    fn normal_partition_without_double_counting() {
        let s = split_usage(100.0, 60.0, Some(25.0));
        assert!((s.app_pct - 25.0).abs() < 1e-9);
        assert!((s.other_pct - 35.0).abs() < 1e-9);
        assert!((s.free_pct - 40.0).abs() < 1e-9);
        assert_sums_to_100(s);
    }

    #[test]
    fn none_app_assigns_all_used_to_other() {
        let s = split_usage(200.0, 50.0, None);
        assert_eq!(s.app_pct, 0.0);
        assert!((s.other_pct - 25.0).abs() < 1e-9);
        assert!((s.free_pct - 75.0).abs() < 1e-9);
        assert_sums_to_100(s);
    }

    #[test]
    fn app_exceeding_used_is_clamped_to_used() {
        let s = split_usage(100.0, 40.0, Some(75.0));
        assert!((s.app_pct - 40.0).abs() < 1e-9);
        assert_eq!(s.other_pct, 0.0);
        assert!((s.free_pct - 60.0).abs() < 1e-9);
        assert_sums_to_100(s);
    }

    #[test]
    fn used_exceeding_total_is_clamped_to_total() {
        let s = split_usage(100.0, 150.0, Some(120.0));
        assert!((s.app_pct - 100.0).abs() < 1e-9);
        assert_eq!(s.other_pct, 0.0);
        assert_eq!(s.free_pct, 0.0);
        assert_sums_to_100(s);
    }

    #[test]
    fn zero_and_invalid_capacity_return_all_free() {
        for total in [0.0, -50.0, f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            let s = split_usage(total, 50.0, Some(10.0));
            assert_eq!(
                s,
                UsageSplit {
                    app_pct: 0.0,
                    other_pct: 0.0,
                    free_pct: 100.0,
                }
            );
        }
    }

    #[test]
    fn nan_and_infinity_used_or_app_are_sanitized() {
        let s1 = split_usage(100.0, f64::NAN, Some(20.0));
        assert_eq!(s1.app_pct, 0.0);
        assert_eq!(s1.other_pct, 0.0);
        assert_eq!(s1.free_pct, 100.0);
        assert_sums_to_100(s1);

        let s2 = split_usage(100.0, f64::INFINITY, Some(20.0));
        assert_eq!(s2.app_pct, 0.0);
        assert_eq!(s2.other_pct, 0.0);
        assert_eq!(s2.free_pct, 100.0);
        assert_sums_to_100(s2);

        let s3 = split_usage(100.0, 50.0, Some(f64::NAN));
        assert_eq!(s3.app_pct, 0.0);
        assert!((s3.other_pct - 50.0).abs() < 1e-9);
        assert!((s3.free_pct - 50.0).abs() < 1e-9);
        assert_sums_to_100(s3);

        let s4 = split_usage(100.0, 50.0, Some(f64::INFINITY));
        assert_eq!(s4.app_pct, 0.0);
        assert!((s4.other_pct - 50.0).abs() < 1e-9);
        assert!((s4.free_pct - 50.0).abs() < 1e-9);
        assert_sums_to_100(s4);

        let s5 = split_usage(100.0, -10.0, Some(-5.0));
        assert_eq!(s5.app_pct, 0.0);
        assert_eq!(s5.other_pct, 0.0);
        assert_eq!(s5.free_pct, 100.0);
        assert_sums_to_100(s5);
    }
}
