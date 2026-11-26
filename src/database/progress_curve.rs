//! Turns "how many dump entries are done" into "how far through the restore's time".
//!
//! Entries cost wildly different amounts: hundreds of schema items finish in a second,
//! while a few big table loads and index builds take most of the time, and `pg_restore`
//! does not say which are big. A count-based percentage therefore races ahead and then
//! stalls. A *curve* fixes that: `curve[k]` is the share of the total restore time that
//! had passed when entry fraction `(k + 1) / N` was done. It is relative, so it holds for
//! a dump of any size; only the shape matters. After every finished restore the app stores
//! that restore's own curve for the database, and uses it next time. Before there is one,
//! a typical curve is used.

use std::time::Duration;

use crate::constants::{DEFAULT_RESTORE_CURVE, RESTORE_CURVE_POINTS};

/// Fewer entries than curve points would make the curve meaningless.
const MIN_ITEMS_FOR_CURVE: usize = RESTORE_CURVE_POINTS;

/// Builds a curve from the moment (since the data restore began) each entry finished.
/// `None` when the restore was too small or too short to say anything.
pub fn build_curve(finish_offsets: &[Duration]) -> Option<Vec<f32>> {
    if finish_offsets.len() < MIN_ITEMS_FOR_CURVE {
        return None;
    }
    let mut offsets = finish_offsets.to_vec();
    offsets.sort();
    let total_seconds = offsets.last()?.as_secs_f64();
    if total_seconds <= 0.0 {
        return None;
    }
    let count = offsets.len();
    let curve = (1..=RESTORE_CURVE_POINTS)
        .map(|point| {
            let last_index = (count * point / RESTORE_CURVE_POINTS).clamp(1, count) - 1;
            (offsets[last_index].as_secs_f64() / total_seconds) as f32
        })
        .collect();
    Some(curve)
}

/// Share of the restore time expected to have passed when `item_fraction` (0..=1) of the
/// entries are done. Linear between curve points.
pub fn time_fraction_at(curve: &[f32], item_fraction: f64) -> f64 {
    if curve.is_empty() {
        return item_fraction.clamp(0.0, 1.0);
    }
    let position = item_fraction.clamp(0.0, 1.0) * curve.len() as f64;
    let whole = position.floor() as usize;
    if whole >= curve.len() {
        return 1.0;
    }
    let before = if whole == 0 {
        0.0
    } else {
        f64::from(curve[whole - 1])
    };
    let after = f64::from(curve[whole]);
    before + (after - before) * (position - whole as f64)
}

pub fn default_curve() -> Vec<f32> {
    DEFAULT_RESTORE_CURVE.to_vec()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seconds(values: impl IntoIterator<Item = u64>) -> Vec<Duration> {
        values.into_iter().map(Duration::from_secs).collect()
    }

    #[test]
    fn too_few_entries_give_no_curve() {
        assert_eq!(build_curve(&seconds(1..10)), None);
    }

    #[test]
    fn evenly_spaced_entries_give_a_straight_curve() {
        let curve = build_curve(&seconds(1..=100)).unwrap();
        assert_eq!(curve.len(), RESTORE_CURVE_POINTS);
        assert!((time_fraction_at(&curve, 0.5) - 0.5).abs() < 0.03);
        assert!((time_fraction_at(&curve, 1.0) - 1.0).abs() < 1e-6);
    }

    #[test]
    fn a_cheap_start_and_slow_end_is_remembered() {
        // 90 entries in the first second, the last 10 take the remaining 99 seconds.
        let mut offsets = vec![Duration::from_millis(500); 90];
        offsets.extend((1..=10).map(|step| Duration::from_secs(step * 10)));
        let curve = build_curve(&offsets).unwrap();
        assert!(time_fraction_at(&curve, 0.9) < 0.02);
        assert!(time_fraction_at(&curve, 0.95) > 0.4);
    }

    #[test]
    fn lookup_is_monotonic_and_bounded() {
        let curve = default_curve();
        let mut previous = 0.0;
        for step in 0..=100 {
            let value = time_fraction_at(&curve, f64::from(step) / 100.0);
            assert!(value >= previous && value <= 1.0);
            previous = value;
        }
        assert_eq!(time_fraction_at(&curve, 0.0), 0.0);
        assert_eq!(time_fraction_at(&[], 0.4), 0.4);
    }
}
