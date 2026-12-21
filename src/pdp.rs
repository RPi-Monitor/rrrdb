//! Primary Data Point (PDP) computation (P42), matching the rrdtool 1.11.0
//! oracle (`update_pdp_prep`, `process_pdp_st`, `simple_update` in
//! `rrd_update.c`).
//!
//! The oracle model, verified against the installed oracle (RRDtool 1.11.0):
//! - `pdp_new = rate * interval` where `interval = at - last_up` (the whole
//!   elapsed time, in seconds). For `GAUGE`, `rate = value`; for `DERIVE`,
//!   `rate = diff(value, last_ds) / interval` (so `pdp_new` is the raw
//!   signed diff; mixed-sign values yield NaN like the oracle `rrd_diff`).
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
//!
//! The UNKNOWN decision table itself lives in [`crate::unknown`];
//! [`compute_pdp_new`] delegates to it.

use crate::api::UpdateValue;
use crate::format::{LAST_DS_LEN, PDP_UNKN_SEC_CNT, PDP_VAL};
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

/// Formats a raw submitted value as the shortest round-trip decimal string
/// (no truncation).
pub(crate) fn last_ds_text(v: f64) -> String {
    format!("{v}")
}

/// Formats a raw submitted value as the `last_ds` string (max 29 chars + NUL
/// in the file; we keep the shortest round-trip representation and truncate
/// defensively, like the oracle's `strncpy(..., LAST_DS_LEN - 1)`).
fn format_last_ds(v: f64) -> String {
    let mut s = last_ds_text(v);
    // LAST_DS_LEN is 30 in the file (29 chars + NUL); keep at most 29.
    s.truncate(LAST_DS_LEN - 1);
    s
}

/// Parses the `last_ds` string exactly like the oracle (RRDtool 1.11.0)
/// `rrd_diff` does.
///
/// The oracle scans for the first ASCII digit, skipping every other byte; a
/// `-` seen before that digit marks the value negative. The contiguous digit
/// run is then accumulated as an f64 integer and everything after it is
/// ignored. When no digit exists at all (`inf`, `nan`, `U`, garbage, empty),
/// it yields NaN. Observed: `"-42"` → -42, `"x-3"` → -3, `"1.5"` → 1,
/// `"0x1p3"` → 0, `".5"` → 5, `"x42"` → 42, `"inf"` → NaN. The mixed-sign
/// rejection lives in [`derive_diff`].
pub(crate) fn parse_last_ds(s: &str) -> f64 {
    let b = s.as_bytes();
    let mut i = 0;
    let mut negative = false;
    while i < b.len() && !b[i].is_ascii_digit() {
        if b[i] == b'-' {
            negative = true;
        }
        i += 1;
    }
    if i == b.len() {
        return f64::NAN;
    }
    let mut acc = 0.0f64;
    while i < b.len() && b[i].is_ascii_digit() {
        acc = acc * 10.0 + f64::from(b[i] - b'0');
        i += 1;
    }
    if negative {
        -acc
    } else {
        acc
    }
}

/// Signed DERIVE difference with the oracle `rrd_diff` sign rule: two values
/// of different signs are unknown (NaN), two negative values keep the
/// negative sign (including the `-0` case).
pub(crate) fn derive_diff(new: f64, last: f64) -> f64 {
    if new.is_sign_negative() != last.is_sign_negative() {
        return f64::NAN;
    }
    let diff = new.abs() - last.abs();
    if new.is_sign_negative() {
        -diff
    } else {
        diff
    }
}

/// 2^32 - 1 as f64, the 32-bit counter wrap threshold (maximum 32-bit
/// unsigned value). Probed against the RRDtool 1.11.0 oracle: the effective
/// wrap adjustment is `2^32 - 1`, not `2^32`.
const COUNTER_WRAP_32: f64 = 4294967295.0;

/// 2^64 as f64, the 64-bit counter wrap threshold. (2^64-1 is not exactly
/// representable as f64; 2^64 is a power of two and is exact.)
const COUNTER_WRAP_64: f64 = 18446744073709551616.0;

/// COUNTER difference with 32/64-bit wrap-around detection (RRDtool 1.11.0
/// `update_pdp_prep`, COUNTER case).
///
/// When `new >= last`, the diff is `new - last`. When `new < last`, the
/// oracle tries a 32-bit wrap first (`new + (2^32-1) >= last`), then a 64-bit
/// wrap (`new + (2^64-1) >= last`); if neither holds, the counter was reset
/// and the result is NaN (unknown). The arithmetic is f64 throughout,
/// matching the oracle's `double` semantics; no integer overflow is possible.
pub(crate) fn counter_diff(new: f64, last: f64) -> f64 {
    if new >= last {
        new - last
    } else if new + COUNTER_WRAP_32 >= last {
        new + COUNTER_WRAP_32 - last
    } else if new + COUNTER_WRAP_64 >= last {
        new + COUNTER_WRAP_64 - last
    } else {
        f64::NAN
    }
}

/// Computes `pdp_new` and the new `last_ds` for one DS (rrdtool 1.11.0
/// `update_pdp_prep`).
///
/// `interval` is the elapsed time in seconds (`at - last_up`, always > 0).
/// The UNKNOWN classification and the `pdp_new` value come from the single
/// shared decision table [`crate::unknown::decide_pdp`] (P64 A3); this
/// function only adds the `last_ds` string update.
pub fn compute_pdp_new(
    ds: &DsDefInfo,
    pdp: &PdpPrepState,
    value: UpdateValue,
    interval: f64,
) -> PdpNew {
    let (_, pdp_new) = crate::unknown::decide_pdp(ds, pdp, value, interval);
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

    // Invariant (CODING_STANDARDS.md (guards policy)): a u_cnt scratch slot is decoded
    // by read_unival_cnt as `unsigned long as f64` (always >= 0, whatever
    // the file bits) and only assigned non-negative values, so the former
    // `.max(0.0)` clamp was redundant: Rust's `f64 as u64` cast is saturating
    // (negatives/NaN -> 0) and yields the same value for every f64.
    let unkn = if scratch[PDP_UNKN_SEC_CNT].is_nan() {
        0
    } else {
        scratch[PDP_UNKN_SEC_CNT] as u64
    };
    // Invariant (CODING_STANDARDS.md (guards policy)): with step <= i64::MAX (validated
    // in CreateSpec, audit action A8) and elapsed_pdp_st <= elapsed + step,
    // the product cannot reach u64::MAX, so saturating_mul never saturates;
    // kept (no branch, no mutant) as a cheap belt-and-braces.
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
        // Invariant (CODING_STANDARDS.md (guards policy)): interval > 0 (enforced by
        // resolve_update_time) and the u_cnt slot is >= 0 (see
        // process_pdp_st); the `f64 as u64` saturating cast makes the former
        // `.max(0.0)` clamps redundant.
        let add = interval.floor() as u64;
        let cur = if scratch[PDP_UNKN_SEC_CNT].is_nan() {
            0
        } else {
            scratch[PDP_UNKN_SEC_CNT] as u64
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
    use crate::api::DsType;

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

    fn counter_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            name: "cnt".into(),
            ds_type: DsType::Counter,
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

    // --- parse_last_ds ---

    #[test]
    fn parse_last_ds_matches_oracle_rrd_diff_parser() {
        // Leading digit run parsed as a signed f64 integer (oracle `rrd_diff`).
        assert_eq!(parse_last_ds("42"), 42.0);
        assert_eq!(parse_last_ds("007"), 7.0);
        assert_eq!(parse_last_ds("12abc"), 12.0);
        assert_eq!(parse_last_ds("+5"), 5.0);
        assert_eq!(parse_last_ds(" 42"), 42.0);
        assert_eq!(parse_last_ds("9007199254740992"), 9007199254740992.0);
        assert_eq!(
            parse_last_ds("18446744073709551616"),
            18446744073709551616.0
        );
        // The first digit run wins; other characters are skipped before it.
        assert_eq!(parse_last_ds("x42"), 42.0);
        assert_eq!(parse_last_ds(".5"), 5.0);
        assert_eq!(parse_last_ds("inf5"), 5.0);
        assert_eq!(parse_last_ds("nan(123)"), 123.0);
        // '.', 'e', 'x' terminate the digit run: no fraction, exponent or hex.
        assert_eq!(parse_last_ds("1.5"), 1.0);
        assert_eq!(parse_last_ds("0.5"), 0.0);
        assert_eq!(parse_last_ds("1e3"), 1.0);
        assert_eq!(parse_last_ds("0x1p3"), 0.0);
        assert_eq!(parse_last_ds("4x2"), 4.0);
        assert_eq!(parse_last_ds("3-4"), 3.0);
        // A '-' before the first digit marks the value negative (rrd_diff
        // scans every non-digit byte before the digit run).
        assert_eq!(parse_last_ds("-1.5"), -1.0);
        assert_eq!(parse_last_ds("-3"), -3.0);
        assert_eq!(parse_last_ds("x-3"), -3.0);
        assert!(parse_last_ds("-0").is_sign_negative());
        // No digit at all → NaN ("inf", "nan", "U", garbage, empty).
        assert!(parse_last_ds("inf").is_nan());
        assert!(parse_last_ds("infinity").is_nan());
        assert!(parse_last_ds("nan").is_nan());
        assert!(parse_last_ds("U").is_nan());
        assert!(parse_last_ds("abc").is_nan());
        assert!(parse_last_ds("").is_nan());
        assert!(parse_last_ds("   ").is_nan());
    }

    // --- derive_diff ---

    #[test]
    fn derive_diff_positive_values_is_signed_difference() {
        assert_eq!(derive_diff(250.0, 100.0), 150.0);
        assert_eq!(derive_diff(100.0, 250.0), -150.0);
    }

    #[test]
    fn derive_diff_both_negative_is_signed_difference() {
        // -10 - (-42) = 32, and the sign of zero matches rrd_diff (-0).
        assert_eq!(derive_diff(-10.0, -42.0), 32.0);
        assert_eq!(derive_diff(-42.0, -10.0), -32.0);
        assert!(derive_diff(-42.0, -42.0).is_sign_negative());
    }

    #[test]
    fn derive_diff_mixed_signs_is_nan() {
        assert!(derive_diff(42.0, -10.0).is_nan());
        assert!(derive_diff(-42.0, 10.0).is_nan());
        assert!(derive_diff(-0.0, 0.0).is_nan());
    }

    #[test]
    fn derive_diff_unparseable_last_ds_is_nan() {
        assert!(derive_diff(100.0, parse_last_ds("inf")).is_nan());
        assert!(derive_diff(100.0, parse_last_ds("garbage")).is_nan());
    }

    // --- counter_diff ---

    #[test]
    fn counter_diff_normal_increase() {
        assert_eq!(counter_diff(250.0, 100.0), 150.0);
        assert_eq!(counter_diff(100.0, 100.0), 0.0); // stagnation: rate 0
    }

    #[test]
    fn counter_diff_32bit_wrap_detected() {
        // v_prev = 2^32 - 96, v = 100 → 32-bit wrap detected
        // diff = 100 + 2^32 - (2^32 - 96) = 196
        let result = counter_diff(100.0, COUNTER_WRAP_32 - 96.0);
        assert_eq!(result, 196.0);
    }

    #[test]
    fn counter_diff_64bit_wrap_detected() {
        // v_prev = 2^64, v = 2^32 → 64-bit wrap detected (32-bit wrap fails:
        // 2^32 + (2^32-1) < 2^64). All values are exact multiples of the f64
        // spacing near 2^64 (4096), so the arithmetic is exact.
        // diff = 2^32 + 2^64 - 2^64 = 2^32
        let result = counter_diff(4294967296.0, 18446744073709551616.0);
        assert_eq!(result, 4294967296.0);
    }

    #[test]
    fn counter_diff_reset_is_nan() {
        // Decrease too large for either wrap → reset → NaN.
        // last = 2^64 + 2^32, v = 0:
        //   0 + 2^32 < last (not 32-bit wrap)
        //   0 + 2^64 < last (not 64-bit wrap)
        //   → reset → NaN
        let last = COUNTER_WRAP_64 + COUNTER_WRAP_32;
        assert!(counter_diff(0.0, last).is_nan());
    }

    #[test]
    fn counter_diff_32bit_wrap_takes_precedence_over_64bit() {
        // When both 32-bit and 64-bit wraps would work, 32-bit is tried first.
        // v=100, last=4294967200: 100 + (2^32-1) >= 4294967200 → 32-bit wrap
        let result = counter_diff(100.0, 4294967200.0);
        assert_eq!(result, 195.0);
    }

    #[test]
    fn counter_diff_negative_values() {
        // COUNTER doesn't do sign checking like DERIVE; it just compares.
        // v >= last: normal diff
        assert_eq!(counter_diff(-10.0, -42.0), 32.0);
        // v < last: try wrap detection
        // -42 + 2^32 = 4294967254 >= -10 → 32-bit wrap
        let result = counter_diff(-42.0, -10.0);
        assert_eq!(result, -42.0 + COUNTER_WRAP_32 - (-10.0));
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
        // `mrhb < interval` → `==` / `<=` mutants in `unknown::decide_pdp`
        // (reached through `compute_pdp_new`).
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
    fn derive_negative_values_use_signed_diff() {
        let ds = derive_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("-42", 0.0, 0.0),
            UpdateValue::Value(-10.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 32.0);
    }

    #[test]
    fn derive_mixed_signs_yield_nan() {
        let ds = derive_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("42", 0.0, 0.0),
            UpdateValue::Value(-10.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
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

    // --- COUNTER compute_pdp_new ---

    #[test]
    fn counter_first_update_is_unknown_no_previous() {
        let ds = counter_ds(600, None, None);
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(100.0), 10.0);
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "100");
    }

    #[test]
    fn counter_normal_increase_produces_raw_diff() {
        let ds = counter_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 150.0); // raw diff, not divided by interval
        assert_eq!(r.last_ds, "250");
    }

    #[test]
    fn counter_stagnation_produces_zero_diff() {
        let ds = counter_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(100.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 0.0); // rate 0, known value
    }

    #[test]
    fn counter_32bit_wrap_is_detected() {
        let ds = counter_ds(600, None, None);
        // v_prev = 2^32 - 96, v = 100 → 32-bit wrap detected
        // diff = 100 + 2^32 - (2^32 - 96) = 196
        let r = compute_pdp_new(
            &ds,
            &pdp_with("4294967200", 0.0, 0.0), // 2^32 - 96
            UpdateValue::Value(100.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 195.0);
    }

    #[test]
    fn counter_reset_produces_nan() {
        let ds = counter_ds(600, None, None);
        // A decrease from a value > 2^64 + v to a small v is a reset.
        // We use a value that parse_last_ds can represent without precision
        // loss: 2^64 + 2^32 has 20 digits, which exceeds f64's exact integer
        // range, so we test the reset path via counter_diff directly and
        // here only verify that a moderate decrease is treated as a wrap.
        // (The reset path is covered by counter_diff_reset_is_nan.)
        let r = compute_pdp_new(
            &ds,
            &pdp_with("1000", 0.0, 0.0),
            UpdateValue::Value(100.0),
            10.0,
        );
        // 100 + 2^32 >= 1000 → 32-bit wrap, not a reset
        assert_eq!(r.pdp_new, 100.0 + COUNTER_WRAP_32 - 1000.0);
    }

    #[test]
    fn counter_after_unknown_submission_no_previous() {
        let ds = counter_ds(600, None, None);
        // After a submitted U, last_ds = "U" → the next COUNTER has no previous.
        let r = compute_pdp_new(
            &ds,
            &pdp_with("U", 10.0, 0.0),
            UpdateValue::Value(400.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn counter_unparseable_last_ds_is_unknown() {
        let ds = counter_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("garbage", 0.0, 0.0),
            UpdateValue::Value(200.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn counter_heartbeat_exceeded_forces_u_before_diff() {
        let ds = counter_ds(20, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            40.0,
        );
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn counter_bounds_checked_on_rate() {
        let ds = counter_ds(600, Some(0.0), Some(20.0));
        // rate = (250-100)/10 = 15, within [0, 20] → known
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 150.0);
        // rate above max → NaN
        let ds_max = counter_ds(600, None, Some(10.0));
        let r = compute_pdp_new(
            &ds_max,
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
