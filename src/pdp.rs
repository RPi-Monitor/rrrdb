//! Primary Data Point (PDP) computation (P42), matching the rrdtool 1.11.0
//! oracle (`update_pdp_prep`, `process_pdp_st`, `simple_update` in
//! `rrd_update.c`).
//!
//! The oracle model, verified against the installed oracle (RRDtool 1.11.0):
//! - `pdp_new = rate * interval` where `interval = at - last_up` (the whole
//!   elapsed time, in seconds). For `GAUGE`, `rate = value`; for `DERIVE`,
//!   `rate = (value - last_ds) / interval` (so `pdp_new` is the raw diff).
//! - The min/max bounds are checked on the **rate**, not the raw value; an
//!   out-of-bounds rate makes `pdp_new` unknown (NaN).
//! - If `interval > heartbeat`, `last_ds` is forced to `"U"` before the
//!   diff (so `DERIVE` yields unknown) and `pdp_new` is NaN.
//! - `pdp_prep.scratch[PDP_val]` accumulates `rate * seconds` for the
//!   current (not yet completed) step; `scratch[PDP_unkn_sec_cnt]` counts
//!   unknown seconds of the current step.
//! - When step boundaries are crossed (`elapsed_pdp_st > 0`),
//!   `process_pdp_st` computes one `pdp_temp` for the whole update:
//!   `pdp_temp = PDP_val / (elapsed_pdp_st * step - unknown_sec - pre_unknown)`,
//!   or NaN when `interval > heartbeat` or `unknown_sec > step / 2`.
//! - When no boundary is crossed, `simple_update` just accumulates.

use crate::api::{DsType, UpdateValue};
use crate::format::{PDP_UNKN_SEC_CNT, PDP_VAL};
use crate::reader::{DsDefInfo, PdpPrepState};

/// Result of `update_pdp_prep` for one DS: the `pdp_new` value
/// (`rate * interval`, NaN when unknown) and the new `last_ds` string.
#[derive(Debug, Clone, PartialEq)]
pub struct PdpNew {
    /// `rate * interval` for this update (NaN = unknown).
    pub pdp_new: f64,
    /// New `last_ds` string to store (`"U"` or the value's string form).
    pub last_ds: String,
}

/// Formats a raw submitted value as the `last_ds` string (max 29 chars + NUL
/// in the file; we keep the shortest round-trip representation and truncate
/// defensively, like the oracle's `strncpy(..., LAST_DS_LEN - 1)`).
fn format_last_ds(v: f64) -> String {
    let mut s = format!("{v}");
    // LAST_DS_LEN is 30 in the file (29 chars + NUL); keep at most 29.
    s.truncate(29);
    s
}

/// Parses a float like C `strtod`: skips leading whitespace, then parses an
/// optional sign, digits, optional fraction and optional exponent. Returns
/// 0.0 when no valid numeric prefix exists (strtod semantics).
pub(crate) fn strtod_prefix(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    while i < b.len() && (b[i] as char).is_whitespace() {
        i += 1;
    }
    let start = i;
    if i < b.len() && (b[i] == b'+' || b[i] == b'-') {
        i += 1;
    }
    let mut digits = 0;
    while i < b.len() && b[i].is_ascii_digit() {
        i += 1;
        digits += 1;
    }
    if i < b.len() && b[i] == b'.' {
        i += 1;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
            digits += 1;
        }
    }
    if digits == 0 {
        return 0.0;
    }
    let mut end = i;
    if end < b.len() && (b[end] == b'e' || b[end] == b'E') {
        let mut j = end + 1;
        if j < b.len() && (b[j] == b'+' || b[j] == b'-') {
            j += 1;
        }
        let exp_start = j;
        while j < b.len() && b[j].is_ascii_digit() {
            j += 1;
        }
        if j > exp_start {
            end = j;
        }
    }
    s[start..end].parse::<f64>().unwrap_or(0.0)
}

/// Computes `pdp_new` and the new `last_ds` for one DS (rrdtool 1.11.0
/// `update_pdp_prep`).
///
/// `interval` is the elapsed time in seconds (`at - last_up`, always > 0).
pub fn compute_pdp_new(
    ds: &DsDefInfo,
    pdp: &PdpPrepState,
    value: UpdateValue,
    interval: f64,
) -> PdpNew {
    let mrhb = ds.heartbeat as f64;
    // When the heartbeat is exceeded, the oracle forces last_ds to "U"
    // before computing the diff (so DERIVE yields unknown).
    let last_ds_eff = if mrhb < interval {
        "U"
    } else {
        pdp.last_ds.as_str()
    };

    let mut pdp_new = f64::NAN;
    let mut rate = f64::NAN;
    if let UpdateValue::Value(v) = value {
        if mrhb >= interval {
            match ds.ds_type {
                DsType::Gauge => {
                    pdp_new = v * interval;
                    rate = v;
                }
                DsType::Derive => {
                    if last_ds_eff != "U" {
                        let last_v = strtod_prefix(last_ds_eff);
                        pdp_new = v - last_v;
                        rate = pdp_new / interval;
                    }
                }
            }
            // Bounds are checked on the rate (oracle: "make sure pdp_temp is
            // neither too large or too small"); an out-of-bounds rate makes
            // pdp_new unknown.
            if !rate.is_nan() {
                let above_max = ds.max.is_some_and(|max| rate > max);
                let below_min = ds.min.is_some_and(|min| rate < min);
                if above_max || below_min {
                    pdp_new = f64::NAN;
                }
            }
        }
    }

    let last_ds = match value {
        UpdateValue::Unknown => "U".to_string(),
        UpdateValue::Value(v) => format_last_ds(v),
    };
    PdpNew { pdp_new, last_ds }
}

/// Processes one update that crossed `elapsed_pdp_st` step boundaries
/// (rrdtool 1.11.0 `process_pdp_st`). Returns the `pdp_temp` value (one per
/// update, applied to every crossed step) and the new `pdp_prep` state.
///
/// - `interval`, `pre_int`, `post_int` are in seconds (f64 like the oracle);
/// - `diff_pdp_st = elapsed_pdp_st * pdp_step` is the number of seconds in
///   the crossed full steps.
#[allow(clippy::too_many_arguments)]
pub fn process_pdp_st(
    ds: &DsDefInfo,
    pdp: &PdpPrepState,
    last_ds: String,
    interval: f64,
    pre_int: f64,
    post_int: f64,
    elapsed_pdp_st: u64,
    pdp_step: u64,
    pdp_new: f64,
) -> (f64, PdpPrepState) {
    let mut scratch = pdp.scratch;
    let mrhb = ds.heartbeat as f64;

    let pre_unknown = if pdp_new.is_nan() { pre_int } else { 0.0 };
    if !pdp_new.is_nan() {
        if scratch[PDP_VAL].is_nan() {
            scratch[PDP_VAL] = 0.0;
        }
        scratch[PDP_VAL] += pdp_new / interval * pre_int;
    }

    let unkn = if scratch[PDP_UNKN_SEC_CNT].is_nan() {
        0
    } else {
        scratch[PDP_UNKN_SEC_CNT].max(0.0) as u64
    };
    let diff_pdp_st = elapsed_pdp_st.saturating_mul(pdp_step);
    let pdp_temp = if interval > mrhb || (pdp_step as f64 / 2.0) < unkn as f64 {
        f64::NAN
    } else {
        scratch[PDP_VAL] / (diff_pdp_st as f64 - unkn as f64 - pre_unknown)
    };

    // Make pdp_prep ready for the next run.
    if pdp_new.is_nan() {
        scratch[PDP_UNKN_SEC_CNT] = post_int.floor();
        scratch[PDP_VAL] = f64::NAN;
    } else {
        scratch[PDP_UNKN_SEC_CNT] = 0.0;
        scratch[PDP_VAL] = pdp_new / interval * post_int;
    }

    (pdp_temp, PdpPrepState { last_ds, scratch })
}

/// Accumulates an update that crossed no step boundary (rrdtool 1.11.0
/// `simple_update`): the whole interval belongs to the current step.
pub fn simple_update(
    pdp: &PdpPrepState,
    last_ds: String,
    interval: f64,
    pdp_new: f64,
) -> PdpPrepState {
    let mut scratch = pdp.scratch;
    if pdp_new.is_nan() {
        let add = interval.floor().max(0.0) as u64;
        let cur = if scratch[PDP_UNKN_SEC_CNT].is_nan() {
            0
        } else {
            scratch[PDP_UNKN_SEC_CNT].max(0.0) as u64
        };
        scratch[PDP_UNKN_SEC_CNT] = cur.saturating_add(add) as f64;
    } else if scratch[PDP_VAL].is_nan() {
        scratch[PDP_VAL] = pdp_new;
    } else {
        scratch[PDP_VAL] += pdp_new;
    }
    PdpPrepState { last_ds, scratch }
}

/// Scratch array with only `PDP_val` set to NaN (fresh prep state helper).
#[cfg(test)]
pub(crate) fn fresh_scratch() -> [f64; crate::reader::SCRATCH_LEN] {
    let mut s = [0.0; crate::reader::SCRATCH_LEN];
    s[PDP_VAL] = f64::NAN;
    s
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

    fn derive_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat,
            min,
            max,
        }
    }

    fn fresh_pdp() -> PdpPrepState {
        PdpPrepState {
            last_ds: "U".into(),
            scratch: fresh_scratch(),
        }
    }

    fn pdp_with(last_ds: &str, unknown_sec: f64, value: f64) -> PdpPrepState {
        let mut scratch = [0.0; crate::reader::SCRATCH_LEN];
        scratch[PDP_UNKN_SEC_CNT] = unknown_sec;
        scratch[PDP_VAL] = value;
        PdpPrepState {
            last_ds: last_ds.into(),
            scratch,
        }
    }

    // --- strtod_prefix ---

    #[test]
    fn strtod_prefix_parses_plain_and_exponent_forms() {
        assert_eq!(strtod_prefix("42"), 42.0);
        assert_eq!(strtod_prefix("-1.5"), -1.5);
        assert_eq!(strtod_prefix("1e3"), 1000.0);
        assert_eq!(strtod_prefix("  2.5e-2"), 0.025);
        assert_eq!(strtod_prefix("12abc"), 12.0);
        assert_eq!(strtod_prefix("abc"), 0.0);
        assert_eq!(strtod_prefix("U"), 0.0);
        assert_eq!(strtod_prefix(""), 0.0);
        assert_eq!(strtod_prefix(".5"), 0.5);
        assert_eq!(strtod_prefix("1e"), 1.0); // no exponent digits → prefix is "1"
                                              // Uppercase exponent marker must be recognized too (kills the
                                              // `b[end] == b'E'` → `!=` mutant).
        assert_eq!(strtod_prefix("1.5E3"), 1500.0);
        assert_eq!(strtod_prefix("2E-1"), 0.2);
        // Sign and exponent-sign combinations (branch coverage).
        assert_eq!(strtod_prefix("+5"), 5.0);
        assert_eq!(strtod_prefix("1e+3"), 1000.0);
        assert_eq!(strtod_prefix("1E+2"), 100.0);
        assert_eq!(strtod_prefix("-2.5E-1"), -0.25);
        assert_eq!(strtod_prefix("   "), 0.0); // whitespace only
        assert_eq!(strtod_prefix("1e+"), 1.0); // sign, no exponent digits
    }

    // --- compute_pdp_new ---

    #[test]
    fn gauge_pdp_new_is_value_times_interval() {
        let ds = gauge_ds(600, None, None);
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(42.0), 15.0);
        assert_eq!(r.pdp_new, 630.0);
        assert_eq!(r.last_ds, "42");
    }

    #[test]
    fn unknown_submission_yields_nan_and_last_ds_u() {
        let ds = gauge_ds(600, None, None);
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Unknown, 10.0);
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "U");
    }

    #[test]
    fn heartbeat_exceeded_yields_nan_even_for_known_value() {
        let ds = gauge_ds(20, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("42", 0.0, 0.0),
            UpdateValue::Value(84.0),
            40.0,
        );
        assert!(r.pdp_new.is_nan());
        // last_ds is still updated to the submitted value (oracle-verified).
        assert_eq!(r.last_ds, "84");
    }

    #[test]
    fn heartbeat_at_limit_is_known() {
        let ds = gauge_ds(20, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("42", 0.0, 0.0),
            UpdateValue::Value(84.0),
            20.0,
        );
        assert_eq!(r.pdp_new, 84.0 * 20.0);
    }

    #[test]
    fn derive_at_heartbeat_limit_is_known() {
        // interval == heartbeat: NOT exceeded (strict <). The oracle keeps
        // last_ds (does not force "U"), so the diff is computed. Kills the
        // `mrhb < interval` → `==` / `<=` mutants in compute_pdp_new.
        let ds = derive_ds(20, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            20.0,
        );
        assert_eq!(r.pdp_new, 150.0, "interval == heartbeat → known diff");
    }

    #[test]
    fn derive_rate_bounds_checked_on_rate_not_diff() {
        // rate = (250-100)/10 = 15 ≤ max 20 → known. The `/` → `*` mutant
        // would compute rate = 150*10 = 1500 > 20 → NaN, killing it.
        let ds = derive_ds(600, None, Some(20.0));
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 150.0, "rate 15 within [_, 20] → known");
        // rate = (50-100)/10 = -5 < min 0 → NaN.
        let ds = derive_ds(600, Some(0.0), None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(50.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan(), "rate -5 < min 0 → NaN");
    }

    #[test]
    fn derive_first_update_is_unknown_no_previous() {
        let ds = derive_ds(600, None, None);
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(100.0), 10.0);
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "100");
    }

    #[test]
    fn derive_pdp_new_is_raw_diff() {
        let ds = derive_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            15.0,
        );
        assert_eq!(r.pdp_new, 150.0); // raw diff, not divided by interval
    }

    #[test]
    fn derive_heartbeat_exceeded_forces_u_before_diff() {
        let ds = derive_ds(20, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            40.0,
        );
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn gauge_bounds_checked_on_value() {
        let ds = gauge_ds(600, Some(0.0), Some(100.0));
        assert!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(-5.0), 10.0)
                .pdp_new
                .is_nan()
        );
        assert!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(200.0), 10.0)
                .pdp_new
                .is_nan()
        );
        // Boundaries are inclusive.
        assert_eq!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(0.0), 10.0).pdp_new,
            0.0
        );
        assert_eq!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(100.0), 10.0).pdp_new,
            1000.0
        );
    }

    #[test]
    fn derive_bounds_checked_on_rate_not_raw_value() {
        // min = 0: a negative rate (counter reset) is unknown even though the
        // raw counter value is positive.
        let ds = derive_ds(600, Some(0.0), None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("250", 0.0, 0.0),
            UpdateValue::Value(100.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan(), "rate (100-250)/10 = -15 < min 0");
        // Positive rate within bounds: raw diff 150, rate 15.
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 150.0);
    }

    #[test]
    fn derive_rate_above_max_is_unknown() {
        let ds = derive_ds(600, None, Some(10.0));
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan(), "rate 15 > max 10");
    }

    #[test]
    fn last_ds_is_truncated_to_29_chars() {
        let ds = gauge_ds(600, None, None);
        // 1e30 formats as a 31-char string, longer than 29 → must truncate.
        let v = 1e30f64;
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(v), 10.0);
        assert!(r.last_ds.len() <= 29);
    }

    // --- process_pdp_st ---

    #[test]
    fn process_pdp_st_full_step_gauge() {
        // last_up aligned, one step crossed: pdp_temp = value.
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("42", 0.0, 0.0);
        let (t, st) = process_pdp_st(&ds, &pdp, "84".into(), 10.0, 10.0, 0.0, 1, 10, 840.0);
        assert_eq!(t, 84.0);
        assert_eq!(st.scratch[PDP_VAL], 0.0); // post_int = 0
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 0.0);
        assert_eq!(st.last_ds, "84");
    }

    #[test]
    fn process_pdp_st_partial_post_int_accumulates() {
        // last_up = +5 inside the step, at = +15: pre_int = 5, post_int = 5.
        // pdp_new = 84 * 10 = 840. PDP_val = 0 + 840/10*5 = 420.
        // pdp_temp = 420 / (10 - 0 - 0) = 42. New PDP_val = 840/10*5 = 420.
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("42", 0.0, 0.0);
        let (t, st) = process_pdp_st(&ds, &pdp, "84".into(), 10.0, 5.0, 5.0, 1, 10, 840.0);
        assert_eq!(t, 42.0);
        assert_eq!(st.scratch[PDP_VAL], 420.0);
    }

    #[test]
    fn process_pdp_st_interpolates_accumulated_value() {
        // SEQ 3 oracle case: PDP_val = 420 carried over, pdp_new = 7.5*15 = 112.5,
        // interval = 15, pre_int = 15, elapsed = 2 steps → diff = 20.
        // PDP_val = 420 + 112.5/15*15 = 532.5; pdp_temp = 532.5/20 = 26.625.
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("84", 0.0, 420.0);
        let (t, _) = process_pdp_st(&ds, &pdp, "7.5".into(), 15.0, 15.0, 0.0, 2, 10, 112.5);
        assert_eq!(t, 26.625);
    }

    #[test]
    fn process_pdp_st_unknown_pdp_new_makes_pdp_temp_nan_via_pre_unknown() {
        // pdp_new NaN, pre_int = 10, elapsed = 1 step: denominator = 10 - 0 - 10 = 0
        // → 0/0 = NaN (matches oracle probe C).
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("42", 0.0, 0.0);
        let (t, st) = process_pdp_st(&ds, &pdp, "U".into(), 15.0, 10.0, 5.0, 1, 10, f64::NAN);
        assert!(t.is_nan());
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 5.0); // floor(post_int)
        assert!(st.scratch[PDP_VAL].is_nan());
    }

    #[test]
    fn process_pdp_st_unknown_sec_over_half_step_makes_nan() {
        // unknown_sec = 8 > step/2 = 5 → NaN (oracle probe v2).
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("U", 8.0, 0.0);
        let (t, _) = process_pdp_st(&ds, &pdp, "84".into(), 7.0, 2.0, 5.0, 1, 10, 168.0);
        assert!(t.is_nan());
    }

    #[test]
    fn process_pdp_st_unknown_sec_at_half_step_is_known() {
        // unknown_sec = 5, step/2 = 5 → 5 < 5 false → known (oracle probe v3):
        // PDP_val = 0 + 84*7/7*... wait: pdp_new = 84*7 = 588, interval = 7,
        // pre_int = 7 → PDP_val = 588/7*7 = 588; pdp_temp = 588/(10-5-0) = 117.6?
        // Use the exact v3 numbers: last_up=+15, at=+22 → interval=7, pre_int=5,
        // post_int=2, elapsed=1. pdp_new = 84*7 = 588. PDP_val = 588/7*5 = 420.
        // pdp_temp = 420/(10-5-0) = 84 ✓ (oracle row = 84).
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("U", 5.0, 0.0);
        let (t, st) = process_pdp_st(&ds, &pdp, "84".into(), 7.0, 5.0, 2.0, 1, 10, 588.0);
        assert_eq!(t, 84.0);
        assert_eq!(st.scratch[PDP_VAL], 588.0 / 7.0 * 2.0);
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 0.0);
    }

    #[test]
    fn process_pdp_st_nan_unknown_sec_counts_as_zero() {
        // scratch[PDP_UNKN_SEC_CNT] = NaN encodes 0 (u_cnt union semantics).
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("42", f64::NAN, 0.0);
        let (t, st) = process_pdp_st(&ds, &pdp, "84".into(), 10.0, 10.0, 0.0, 1, 10, 840.0);
        assert_eq!(t, 84.0, "NaN unknown_sec treated as 0");
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 0.0);
    }

    #[test]
    fn process_pdp_st_heartbeat_exceeded_makes_nan() {
        let ds = gauge_ds(20, None, None);
        let pdp = pdp_with("42", 0.0, 0.0);
        // interval = 40 > mrhb = 20 → NaN even with known pdp_new.
        let (t, _) = process_pdp_st(&ds, &pdp, "84".into(), 40.0, 30.0, 10.0, 4, 10, 84.0 * 40.0);
        assert!(t.is_nan());
    }

    #[test]
    fn process_pdp_st_at_heartbeat_limit_is_known() {
        // interval == mrhb: NOT > mrhb → pdp_temp is computed, not NaN.
        // Kills the `interval > mrhb` → `>=` mutant.
        let ds = gauge_ds(10, None, None);
        let pdp = pdp_with("42", 0.0, 0.0);
        let (t, _) = process_pdp_st(&ds, &pdp, "84".into(), 10.0, 10.0, 0.0, 1, 10, 840.0);
        assert_eq!(t, 84.0, "interval == heartbeat → known pdp_temp");
    }

    #[test]
    fn process_pdp_st_nan_accumulated_value_resets_to_zero() {
        // If PDP_val is NaN (previous unknown), it is treated as 0 before adding.
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with("U", 0.0, f64::NAN);
        let (t, _) = process_pdp_st(&ds, &pdp, "84".into(), 10.0, 10.0, 0.0, 1, 10, 840.0);
        assert_eq!(t, 84.0);
    }

    // --- simple_update ---

    #[test]
    fn simple_update_accumulates_known_pdp_new() {
        let pdp = pdp_with("42", 0.0, 100.0);
        let st = simple_update(&pdp, "84".into(), 5.0, 420.0);
        assert_eq!(st.scratch[PDP_VAL], 520.0);
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 0.0);
        assert_eq!(st.last_ds, "84");
    }

    #[test]
    fn simple_update_nan_pdp_new_initializes_value() {
        let pdp = pdp_with("U", 0.0, f64::NAN);
        let st = simple_update(&pdp, "84".into(), 5.0, 420.0);
        assert_eq!(st.scratch[PDP_VAL], 420.0);
    }

    #[test]
    fn simple_update_unknown_accumulates_unknown_sec() {
        let pdp = pdp_with("42", 3.0, 100.0);
        let st = simple_update(&pdp, "U".into(), 5.0, f64::NAN);
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 8.0);
        assert_eq!(st.scratch[PDP_VAL], 100.0); // value untouched
        assert_eq!(st.last_ds, "U");
    }

    #[test]
    fn simple_update_nan_unknown_sec_counts_as_zero() {
        // NaN u_cnt encodes 0: 0 + floor(5) = 5.
        let pdp = pdp_with("U", f64::NAN, f64::NAN);
        let st = simple_update(&pdp, "U".into(), 5.0, f64::NAN);
        assert_eq!(st.scratch[PDP_UNKN_SEC_CNT], 5.0);
    }
}
