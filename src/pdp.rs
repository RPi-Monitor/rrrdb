//! Primary Data Point (PDP) computation for `update` (P42).
//!
//! [`compute_pdp`] turns one submitted [`UpdateValue`] at a validated
//! [`ResolvedTime`] into the new PDP state of a data source: the PDP value
//! (NaN = unknown), the accumulated unknown seconds, and the new `last_ds`
//! string. The formula depends on the DS type (ADR-003: `GAUGE` and `DERIVE`
//! only in V1), the heartbeat, and the min/max bounds.
//!
//! Oracle-verified semantics (rrdtool 1.9.0):
//! - `GAUGE`: the PDP value is the submitted value as-is.
//! - `DERIVE`: the PDP value is `(v − last_v) / elapsed`; if `last_ds` is
//!   `"U"` (no previous known value), the PDP is unknown.
//! - If `elapsed > heartbeat`, the PDP is unknown (heartbeat exceeded).
//! - If the computed PDP is below `min` or above `max`, it becomes unknown.
//! - An `UpdateValue::Unknown` always yields an unknown PDP.
//! - `unknown_sec` accumulates `elapsed` while the PDP is unknown and resets
//!   to 0 as soon as a known PDP is computed.
//! - `last_ds` is always updated: `"U"` for an unknown submission, otherwise
//!   the string form of the submitted value (even when the heartbeat is
//!   exceeded or the value is out of bounds).

use crate::api::{DsType, UpdateValue};
use crate::reader::{DsDefInfo, PdpPrepState};
use crate::time_seq::ResolvedTime;

/// Result of one PDP computation: the new per-DS preparation state.
#[derive(Debug, Clone, PartialEq)]
pub struct PdpResult {
    /// New PDP value (`pdp_prep.scratch[1]`); NaN means unknown.
    pub value: f64,
    /// New unknown-seconds counter (`pdp_prep.scratch[0]`).
    pub unknown_sec: u64,
    /// New `last_ds` string (`pdp_prep.last_ds`).
    pub last_ds: String,
}

/// Formats a raw submitted value as the `last_ds` string (max 29 chars + NUL
/// in the file; we keep the shortest round-trip representation and truncate
/// defensively).
fn format_last_ds(v: f64) -> String {
    let mut s = format!("{v}");
    // LAST_DS_LEN is 30 in the file (29 chars + NUL); keep at most 29.
    s.truncate(29);
    s
}

/// Computes the new PDP state for one data source after an update.
///
/// `ds` is the data source definition, `pdp` its current preparation state
/// read from the file, `value` the submitted value, and `resolved` the
/// validated update time (P41).
///
/// The returned [`PdpResult`] holds the new `value` (NaN = unknown),
/// `unknown_sec`, and `last_ds` to store back into `pdp_prep`.
pub fn compute_pdp(
    ds: &DsDefInfo,
    pdp: &PdpPrepState,
    value: UpdateValue,
    resolved: &ResolvedTime,
) -> PdpResult {
    let elapsed = resolved.elapsed;
    let elapsed_f = elapsed as f64;
    let heartbeat_exceeded = elapsed > ds.heartbeat;

    let (pdp_value, is_unknown) = match value {
        UpdateValue::Unknown => (f64::NAN, true),
        // Heartbeat exceeded: the PDP is unknown, but last_ds is still
        // updated to the submitted value (oracle-verified).
        UpdateValue::Value(_) if heartbeat_exceeded => (f64::NAN, true),
        UpdateValue::Value(v) => {
            let raw = match ds.ds_type {
                DsType::Gauge => v,
                DsType::Derive => match pdp.last_ds.as_str() {
                    "U" => f64::NAN,
                    _ => match pdp.last_ds.parse::<f64>() {
                        Ok(last_v) => (v - last_v) / elapsed_f,
                        Err(_) => f64::NAN,
                    },
                },
            };
            // Apply min/max bounds: out-of-range → unknown.
            let below_min = ds.min.is_some_and(|min| raw < min);
            let above_max = ds.max.is_some_and(|max| raw > max);
            let out_of_bounds = raw.is_nan() || below_min || above_max;
            let bounded = match out_of_bounds {
                true => f64::NAN,
                false => raw,
            };
            (bounded, bounded.is_nan())
        }
    };

    let unknown_sec = match is_unknown {
        // Accumulate the elapsed seconds while unknown. The previous
        // unknown_sec is stored as f64 in scratch[0]; clamp to >= 0 (NaN
        // and negatives both clamp to 0 via f64::max).
        true => (pdp.scratch[0].max(0.0) as u64).saturating_add(elapsed),
        false => 0,
    };

    let last_ds = match value {
        UpdateValue::Unknown => "U".to_string(),
        UpdateValue::Value(v) => format_last_ds(v),
    };

    PdpResult {
        value: pdp_value,
        unknown_sec,
        last_ds,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gauge_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat,
            min,
            max,
        }
    }

    fn derive_ds(heartbeat: u64) -> DsDefInfo {
        DsDefInfo {
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat,
            min: None,
            max: None,
        }
    }

    fn fresh_pdp() -> PdpPrepState {
        PdpPrepState {
            last_ds: "U".into(),
            scratch: {
                let mut s = [0.0; crate::reader::SCRATCH_LEN];
                s[1] = f64::NAN;
                s
            },
        }
    }

    fn pdp_with_last(last_ds: &str, unknown_sec: f64) -> PdpPrepState {
        PdpPrepState {
            last_ds: last_ds.into(),
            scratch: {
                let mut s = [0.0; crate::reader::SCRATCH_LEN];
                s[0] = unknown_sec;
                s[1] = f64::NAN;
                s
            },
        }
    }

    fn resolved(at: i64, elapsed: u64) -> ResolvedTime {
        ResolvedTime {
            at,
            elapsed,
            steps_elapsed: elapsed / 10,
            step_offset: elapsed % 10,
        }
    }

    // --- GAUGE ---

    #[test]
    fn gauge_known_value_is_taken_as_is() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(42.0), &resolved(1010, 10));
        assert_eq!(r.value, 42.0);
        assert_eq!(r.unknown_sec, 0);
        assert_eq!(r.last_ds, "42");
    }

    #[test]
    fn gauge_unknown_value_yields_nan_and_accumulates_unknown_sec() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1005, 5));
        assert!(r.value.is_nan());
        assert_eq!(r.unknown_sec, 5);
        assert_eq!(r.last_ds, "U");
    }

    #[test]
    fn gauge_unknown_sec_accumulates_across_updates() {
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with_last("U", 5.0);
        let r = compute_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1008, 3));
        assert!(r.value.is_nan());
        assert_eq!(r.unknown_sec, 8);
    }

    #[test]
    fn gauge_known_value_resets_unknown_sec() {
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with_last("U", 8.0);
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(84.0), &resolved(1012, 4));
        assert_eq!(r.value, 84.0);
        assert_eq!(r.unknown_sec, 0);
        assert_eq!(r.last_ds, "84");
    }

    // --- DERIVE ---

    #[test]
    fn derive_first_update_is_unknown_no_previous() {
        let ds = derive_ds(600);
        let pdp = fresh_pdp(); // last_ds = "U"
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1010, 10));
        assert!(r.value.is_nan());
        assert_eq!(r.unknown_sec, 10);
        assert_eq!(r.last_ds, "100");
    }

    #[test]
    fn derive_rate_is_delta_over_elapsed() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        // (250 - 100) / 10 = 15
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r.value, 15.0);
        assert_eq!(r.unknown_sec, 0);
        assert_eq!(r.last_ds, "250");
    }

    #[test]
    fn derive_rate_with_unaligned_interval() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        // (250 - 100) / 15 = 10
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1025, 15));
        assert!((r.value - 10.0).abs() < 1e-12);
        assert_eq!(r.unknown_sec, 0);
    }

    #[test]
    fn derive_after_unknown_is_unknown_again() {
        // Oracle: 100, U, 400 → the U resets last_ds to "U", so the next
        // DERIVE has no previous and yields NaN.
        let ds = derive_ds(600);
        let pdp = pdp_with_last("U", 10.0); // after the U update
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(400.0), &resolved(1030, 10));
        assert!(r.value.is_nan());
        assert_eq!(r.last_ds, "400");
    }

    #[test]
    fn derive_unparseable_last_ds_yields_nan() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("garbage", 0.0);
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1020, 10));
        assert!(r.value.is_nan());
    }

    // --- Heartbeat ---

    #[test]
    fn heartbeat_exceeded_yields_unknown_but_updates_last_ds() {
        let ds = gauge_ds(20, None, None);
        let pdp = pdp_with_last("42", 0.0);
        // elapsed = 40 > heartbeat = 20
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(84.0), &resolved(1050, 40));
        assert!(r.value.is_nan());
        assert_eq!(r.unknown_sec, 40);
        assert_eq!(r.last_ds, "84");
    }

    #[test]
    fn heartbeat_exactly_at_limit_is_accepted() {
        let ds = gauge_ds(20, None, None);
        let pdp = fresh_pdp();
        // elapsed = 20 == heartbeat → NOT exceeded (strict >)
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(42.0), &resolved(1020, 20));
        assert_eq!(r.value, 42.0);
        assert_eq!(r.unknown_sec, 0);
    }

    #[test]
    fn heartbeat_one_second_over_is_unknown() {
        let ds = gauge_ds(20, None, None);
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(42.0), &resolved(1021, 21));
        assert!(r.value.is_nan());
        assert_eq!(r.unknown_sec, 21);
    }

    // --- Min / Max bounds ---

    #[test]
    fn value_below_min_becomes_unknown() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(5.0), &resolved(1010, 10));
        assert!(r.value.is_nan());
        assert_eq!(r.unknown_sec, 10);
        assert_eq!(r.last_ds, "5");
    }

    #[test]
    fn value_above_max_becomes_unknown() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1010, 10));
        assert!(r.value.is_nan());
        assert_eq!(r.last_ds, "200");
    }

    #[test]
    fn value_at_min_boundary_is_accepted() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(10.0), &resolved(1010, 10));
        assert_eq!(r.value, 10.0);
    }

    #[test]
    fn value_just_above_min_is_accepted() {
        // raw = 10.0000001 > min = 10.0 → not below_min. Guards `<` against
        // `<=` mutation: with `<=`, 10.0000001 <= 10.0 is false anyway, so use
        // a value infinitesimally above min where `<` and `<=` differ only at
        // exact equality — covered by value_at_min_boundary_is_accepted.
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(10.5), &resolved(1010, 10));
        assert_eq!(r.value, 10.5);
    }

    #[test]
    fn value_below_min_with_max_none_is_unknown() {
        // Only min defined: below_min = true, above_max = false (max is None).
        // Guards `||` against `&&`: with `&&`, true && false = false → not NaN.
        let ds = gauge_ds(600, Some(10.0), None);
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(5.0), &resolved(1010, 10));
        assert!(r.value.is_nan(), "got {}", r.value);
    }

    #[test]
    fn value_above_max_with_min_none_is_unknown() {
        // Only max defined: below_min = false (min is None), above_max = true.
        // Guards `||` against `&&`: with `&&`, false && true = false → not NaN.
        let ds = gauge_ds(600, None, Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1010, 10));
        assert!(r.value.is_nan(), "got {}", r.value);
    }

    #[test]
    fn value_within_bounds_with_both_defined_is_accepted() {
        // Both min and max defined, value inside: below_min = false,
        // above_max = false → accepted.
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(50.0), &resolved(1010, 10));
        assert_eq!(r.value, 50.0);
    }

    #[test]
    fn value_at_max_boundary_is_accepted() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1010, 10));
        assert_eq!(r.value, 100.0);
    }

    #[test]
    fn derive_rate_is_checked_against_bounds() {
        // DERIVE rate = (250-100)/10 = 15, bounds [0, 10] → 15 > 10 → NaN
        let ds = DsDefInfo {
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat: 600,
            min: Some(0.0),
            max: Some(10.0),
        };
        let pdp = pdp_with_last("100", 0.0);
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert!(r.value.is_nan());
    }

    // --- last_ds formatting ---

    #[test]
    fn last_ds_uses_shortest_round_trip_format() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(3.5), &resolved(1010, 10));
        assert_eq!(r.last_ds, "3.5");
        // Round-trip: parsing last_ds gives back the exact value.
        assert_eq!(r.last_ds.parse::<f64>().unwrap(), 3.5);
    }

    #[test]
    fn last_ds_is_truncated_to_29_chars() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        // A very long representation (many digits).
        let v = 1.0 / 3.0;
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(v), &resolved(1010, 10));
        assert!(r.last_ds.len() <= 29);
    }

    #[test]
    fn last_ds_truncates_values_longer_than_29_chars() {
        // 1e-100 formats as "0.000...0001" with ~100 zeros → well over 29 chars.
        // Guards the `s.len() > 29` truncation against `==` mutation: with `==`,
        // a 100-char string would NOT be truncated and len would stay 100.
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(1e-100), &resolved(1010, 10));
        assert_eq!(r.last_ds.len(), 29, "last_ds='{}'", r.last_ds);
    }

    #[test]
    fn last_ds_keeps_values_of_exactly_29_chars() {
        // A value whose shortest round-trip representation is exactly 29 chars
        // must be kept as-is (not truncated). Guards `>` against `>=` mutation:
        // with `>=`, a 29-char string would enter the truncation branch, but
        // s[..29] == s so the result is identical — this test documents that
        // boundary and also covers the else branch at len == 29.
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        // Find a value with exactly 29 chars: 1e-27 → "0.000000000000000000000000001" (29 chars).
        let v = 1e-27;
        let s = format!("{v}");
        assert_eq!(
            s.len(),
            29,
            "expected 29 chars, got {s:?} (len {})",
            s.len()
        );
        let r = compute_pdp(&ds, &pdp, UpdateValue::Value(v), &resolved(1010, 10));
        assert_eq!(r.last_ds.len(), 29);
        assert_eq!(r.last_ds, s);
    }

    // --- unknown_sec edge cases ---

    #[test]
    fn unknown_sec_handles_nan_previous_scratch() {
        let ds = gauge_ds(600, None, None);
        let mut pdp = fresh_pdp();
        pdp.scratch[0] = f64::NAN; // defensive: treat as 0
        let r = compute_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1005, 5));
        assert_eq!(r.unknown_sec, 5);
    }

    #[test]
    fn unknown_sec_handles_negative_previous_scratch() {
        let ds = gauge_ds(600, None, None);
        let mut pdp = fresh_pdp();
        pdp.scratch[0] = -3.0; // defensive: treat as 0
        let r = compute_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1005, 5));
        assert_eq!(r.unknown_sec, 5);
    }

    #[test]
    fn unknown_sec_saturates_on_overflow() {
        let ds = gauge_ds(600, None, None);
        let mut pdp = fresh_pdp();
        pdp.scratch[0] = u64::MAX as f64;
        let r = compute_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1005, 5));
        assert_eq!(r.unknown_sec, u64::MAX); // saturating_add
    }
}
