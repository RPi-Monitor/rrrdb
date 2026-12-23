//! UNKNOWN semantics for `update` (P43).
//!
//! In the RRD model, `U` (unknown) is a first-class value, **never zero**.
//! This module formalizes the decision table that determines whether a PDP
//! is unknown, and why. It is the single source of truth for the UNKNOWN
//! classification: both [`classify_pdp`] and [`crate::pdp::compute_pdp_new`]
//! delegate to [`decide_pdp`].
//!
//! Oracle-verified rules (rrdtool 1.11.0, `update_pdp_prep` in rrd_update.c):
//! - an `UpdateValue::Unknown` submission always yields an unknown PDP;
//! - `interval > heartbeat` yields an unknown PDP (heartbeat exceeded; the
//!   oracle forces `last_ds` to `"U"` before computing the diff);
//! - the min/max bounds are checked on the **rate**, not the raw value;
//! - `ABSOLUTE` computes `rate = v / interval` directly without reading
//!   `last_ds` (no baseline needed; `U` and decreasing values need no special
//!   handling);
//! - `DERIVE` with `last_ds == "U"` (no previous known value) yields unknown;
//! - `DERIVE` parses `last_ds` with the oracle's `rrd_diff` parser (probed in
//!   P64 A4 and re-read from `rrd_diff.c` in P102): the first digit run is
//!   read as a signed integer (a `-` before it sets the sign) and the diff is
//!   unknown when the two values have different signs; a string without
//!   digits (`inf`, `nan`, garbage) yields an unknown PDP;
//! - `DDERIVE` computes a signed double-precision difference and allows
//!   negative rates; an unparseable stored baseline aborts the update;
//! - `DCOUNTER` parses both the submitted canonical decimal and `last_ds` with
//!   the oracle's `rrd_strtod` parser and treats a direction reversal
//!   (positive decreasing or negative increasing) as a reset; crossing zero
//!   and reaching zero are not resets. An unparseable stored `last_ds` aborts
//!   the update like the oracle, whereas a `last_ds` starting with `U` yields
//!   an unknown PDP.

use crate::api::{DsType, UpdateValue};
use crate::error::Error;
use crate::pdp::{
    counter_diff, dcounter_diff, dderive_diff, derive_diff, format_last_ds, parse_dcounter_values,
    parse_last_ds,
};
use crate::reader::{DsDefInfo, PdpPrepState};
#[cfg(test)]
use crate::time_seq::ResolvedTime;

/// Returns `true` when `v` represents an unknown value (NaN) in the RRD
/// model. `U` is stored as NaN in the file; it is never zero.
// P64 A16/CA-3: only used by this module's tests now that the engine modules
// are private.
#[cfg(test)]
fn is_unknown(v: f64) -> bool {
    v.is_nan()
}

/// Why a PDP is unknown. Every unknown PDP has exactly one reason, decided
/// by [`classify_pdp`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnknownReason {
    /// The submitted value was `U` (`UpdateValue::Unknown`).
    SubmittedUnknown,
    /// The elapsed time exceeded the DS heartbeat.
    HeartbeatExceeded,
    /// The computed rate is NaN, below `min` or above `max`.
    OutOfBounds,
    /// `DERIVE`, `COUNTER`, `DCOUNTER` or `DDERIVE` with no previous known
    /// value (`last_ds == "U"` or, for `DCOUNTER`, starting with `U`).
    NoPreviousValue,
}

/// The single shared UNKNOWN decision table (P64 A3): decides whether the
/// PDP for one update is unknown, why, and the resulting `pdp_new` value.
///
/// Returns `(Some(reason), f64::NAN)` when the PDP is unknown, `(None,
/// pdp_new)` when it is known. Both [`classify_pdp`] and
/// [`crate::pdp::compute_pdp_new`] delegate here, so the classification and
/// the computed value can never diverge.
///
/// The decision order matches the oracle: submitted `U` first, then
/// heartbeat, then (for known values) the DS-type-specific rate computation
/// and the min/max bounds check on the rate.
pub(crate) fn decide_pdp(
    ds: &DsDefInfo,
    pdp: &PdpPrepState,
    value: UpdateValue,
    interval: f64,
) -> Result<(Option<UnknownReason>, f64), Error> {
    let mrhb = ds.heartbeat as f64;

    // 1. Submitted U → always unknown.
    let v = match value {
        UpdateValue::Unknown => return Ok((Some(UnknownReason::SubmittedUnknown), f64::NAN)),
        UpdateValue::Value(v) => v,
    };

    // 2. Heartbeat exceeded → unknown (the oracle forces last_ds to "U"
    //    before the diff, so DERIVE also yields unknown here).
    if mrhb < interval {
        return Ok((Some(UnknownReason::HeartbeatExceeded), f64::NAN));
    }

    // 3. Known value: compute pdp_new and the rate like the oracle.
    let (pdp_new, rate) = match ds.ds_type {
        DsType::Gauge => (v * interval, v),
        DsType::Absolute => (v, v / interval),
        DsType::Derive => {
            if pdp.last_ds == "U" {
                return Ok((Some(UnknownReason::NoPreviousValue), f64::NAN));
            }
            // Oracle `rrd_diff`: signed last_ds, mixed signs → NaN, which
            // makes the rate NaN → unknown below.
            let last_v = parse_last_ds(&pdp.last_ds);
            let pdp_new = derive_diff(v, last_v);
            (pdp_new, pdp_new / interval)
        }
        DsType::Counter => {
            if pdp.last_ds == "U" {
                return Ok((Some(UnknownReason::NoPreviousValue), f64::NAN));
            }
            // Oracle `rrd_diff` parser: a string without digits yields NaN,
            // which makes counter_diff return NaN → OutOfBounds below.
            let last_v = parse_last_ds(&pdp.last_ds);
            let pdp_new = counter_diff(v, last_v);
            (pdp_new, pdp_new / interval)
        }
        DsType::DCounter => {
            if pdp.last_ds.starts_with('U') {
                return Ok((Some(UnknownReason::NoPreviousValue), f64::NAN));
            }
            // The oracle parses the submitted token, then the stored
            // `last_ds`, with its naive `rrd_strtod`. The crate's canonical
            // token (`format!("{v}")`) is what the oracle would have stored,
            // so re-parsing it reproduces the oracle's rounding even when it
            // differs from the typed `f64` input.
            let new_text = format_last_ds(v);
            let (newval, oldval) = parse_dcounter_values(&new_text, &pdp.last_ds)?;
            let pdp_new = dcounter_diff(newval, oldval);
            (pdp_new, pdp_new / interval)
        }
        DsType::DDerive => {
            if pdp.last_ds.starts_with('U') {
                return Ok((Some(UnknownReason::NoPreviousValue), f64::NAN));
            }
            let new_text = format_last_ds(v);
            let pdp_new = dderive_diff(&new_text, &pdp.last_ds)?;
            (pdp_new, pdp_new / interval)
        }
        // Invariant: `COMPUTE` PDPs are derived from other DS rather than an
        // update value, and validation rejects `COMPUTE` as an input DS.
        DsType::Compute => unreachable!(
            "DS type {} has no input PDP computation; validation should reject it as an input DS",
            ds.ds_type.as_str()
        ),
    };

    // 4. Min/max bounds are checked on the rate; NaN rate → unknown (a NaN
    //    rate always comes with a NaN pdp_new here).
    let below_min = ds.min.is_some_and(|min| rate < min);
    let above_max = ds.max.is_some_and(|max| rate > max);
    if rate.is_nan() || below_min || above_max {
        return Ok((Some(UnknownReason::OutOfBounds), f64::NAN));
    }

    Ok((None, pdp_new))
}

/// Classifies whether the PDP for one update is unknown, and why.
///
/// Returns `Some(reason)` when `pdp_new` will be unknown (NaN), `None` when
/// it will be a known value. Delegates to the shared decision table
/// [`decide_pdp`], which also produces the `pdp_new` value used by
/// [`crate::pdp::compute_pdp_new`].
// P64 A16/CA-3: only used by this module's tests now that the engine modules
// are private.
#[cfg(test)]
fn classify_pdp(
    ds: &DsDefInfo,
    pdp: &PdpPrepState,
    value: UpdateValue,
    resolved: &ResolvedTime,
) -> Option<UnknownReason> {
    decide_pdp(ds, pdp, value, resolved.elapsed as f64)
        .unwrap()
        .0
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gauge_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat,
            min,
            max,
        }
    }

    fn derive_ds(heartbeat: u64) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat,
            min: None,
            max: None,
        }
    }

    fn counter_ds(heartbeat: u64) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "cnt".into(),
            ds_type: DsType::Counter,
            heartbeat,
            min: None,
            max: None,
        }
    }

    fn dcounter_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "dcnt".into(),
            ds_type: DsType::DCounter,
            heartbeat,
            min,
            max,
        }
    }

    fn absolute_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "abs".into(),
            ds_type: DsType::Absolute,
            heartbeat,
            min,
            max,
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
        crate::time_seq::resolve_update_time(at - elapsed as i64, 10, crate::api::Timestamp::At(at))
            .unwrap()
    }

    // --- is_unknown ---

    #[test]
    fn is_unknown_true_for_nan() {
        assert!(is_unknown(f64::NAN));
    }

    #[test]
    fn is_unknown_false_for_any_real_number() {
        assert!(!is_unknown(0.0));
        assert!(!is_unknown(-1.5));
        assert!(!is_unknown(1e300));
        assert!(!is_unknown(f64::INFINITY));
        assert!(!is_unknown(f64::NEG_INFINITY));
    }

    // --- Exhaustive decision table ---

    // 1. Submitted U → SubmittedUnknown (whatever the type, heartbeat, bounds)

    #[test]
    fn classify_submitted_unknown_gauge() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::SubmittedUnknown));
    }

    #[test]
    fn classify_submitted_unknown_derive() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::SubmittedUnknown));
    }

    #[test]
    fn classify_submitted_unknown_takes_precedence_over_heartbeat() {
        // Submitted U with exceeded heartbeat → SubmittedUnknown (not HeartbeatExceeded)
        let ds = gauge_ds(5, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1100, 100));
        assert_eq!(r, Some(UnknownReason::SubmittedUnknown));
    }

    #[test]
    fn classify_submitted_unknown_takes_precedence_over_bounds() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::SubmittedUnknown));
    }

    // 2. Heartbeat exceeded → HeartbeatExceeded (known value)

    #[test]
    fn classify_heartbeat_exceeded_gauge() {
        let ds = gauge_ds(20, None, None);
        let pdp = pdp_with_last("42", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(84.0), &resolved(1050, 40));
        assert_eq!(r, Some(UnknownReason::HeartbeatExceeded));
    }

    #[test]
    fn classify_heartbeat_exceeded_derive() {
        let ds = derive_ds(20);
        let pdp = pdp_with_last("100", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1050, 40));
        assert_eq!(r, Some(UnknownReason::HeartbeatExceeded));
    }

    #[test]
    fn classify_heartbeat_at_limit_is_known() {
        // elapsed == heartbeat → NOT exceeded (strict >)
        let ds = gauge_ds(20, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(42.0), &resolved(1020, 20));
        assert_eq!(r, None);
    }

    #[test]
    fn classify_heartbeat_one_over_is_unknown() {
        let ds = gauge_ds(20, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(42.0), &resolved(1021, 21));
        assert_eq!(r, Some(UnknownReason::HeartbeatExceeded));
    }

    // 3. First DERIVE update (last_ds == "U") → NoPreviousValue

    #[test]
    fn classify_derive_first_update_no_previous() {
        let ds = derive_ds(600);
        let pdp = fresh_pdp(); // last_ds = "U"
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::NoPreviousValue));
    }

    #[test]
    fn classify_derive_after_unknown_submission_no_previous() {
        // After a submitted U, last_ds = "U" → the next DERIVE has no previous.
        let ds = derive_ds(600);
        let pdp = pdp_with_last("U", 10.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(400.0), &resolved(1030, 10));
        assert_eq!(r, Some(UnknownReason::NoPreviousValue));
    }

    // 4. last_ds without digits (oracle, P64 A4) → NaN → rate NaN → OutOfBounds

    #[test]
    fn classify_derive_unparseable_last_ds_is_unknown() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("garbage", 0.0);
        // The oracle's last_ds parser yields NaN for "garbage" (probed), so
        // rate = (200 - NaN) / 10 = NaN → unknown.
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_derive_negative_values_same_sign_is_known() {
        // rrd_diff accepts two negative integers: -10 - (-42) = 32.
        let ds = derive_ds(600);
        let pdp = pdp_with_last("-42", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(-10.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(-10.0), 10.0).unwrap();
        assert_eq!(pdp_new, 32.0);
    }

    #[test]
    fn classify_derive_mixed_signs_is_unknown() {
        // rrd_diff returns NaN when the signs differ (P102, oracle 1.11.0).
        let ds = derive_ds(600);
        let pdp = pdp_with_last("-42", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));

        let pdp = pdp_with_last("42", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(-10.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_derive_fractional_last_ds_uses_integer_part() {
        // The oracle parses "1.5" as 1 (no fraction support), probed in P64 A4.
        let ds = derive_ds(600);
        let pdp = pdp_with_last("1.5", 0.0);
        // rate = (200 - 1) / 10 = 19.9, no bounds → known
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(200.0), 10.0).unwrap();
        assert_eq!(pdp_new, 199.0);
    }

    // --- COUNTER classification ---

    #[test]
    fn classify_counter_first_update_no_previous() {
        let ds = counter_ds(600);
        let pdp = fresh_pdp(); // last_ds = "U"
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::NoPreviousValue));
    }

    #[test]
    fn classify_counter_normal_increase_is_known() {
        let ds = counter_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(250.0), 10.0).unwrap();
        assert_eq!(pdp_new, 150.0);
    }

    #[test]
    fn classify_counter_stagnation_is_known() {
        let ds = counter_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(100.0), 10.0).unwrap();
        assert_eq!(pdp_new, 0.0);
    }

    #[test]
    fn classify_counter_32bit_overflow_addend_is_known() {
        let ds = counter_ds(600);
        // Baseline just below the 32-bit wrap threshold: addend - 95.
        // 100 - (addend - 95) + addend = 195.
        let baseline = format!("{}", crate::pdp::COUNTER_WRAP_32_ADDEND - 95.0);
        let pdp = pdp_with_last(&baseline, 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(100.0), 10.0).unwrap();
        assert_eq!(pdp_new, 195.0);
    }

    #[test]
    fn classify_counter_moderate_decrease_gets_32bit_addend() {
        let ds = counter_ds(600);
        let pdp = pdp_with_last("1000", 0.0);
        // 100 - 1000 is negative, so the 32-bit addend applies:
        // diff = 100 - 1000 + 4294967295 = 4294966395.
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(100.0), 10.0).unwrap();
        assert_eq!(pdp_new, 4294966395.0);
    }

    #[test]
    fn classify_counter_unparseable_last_ds_is_unknown() {
        let ds = counter_ds(600);
        let pdp = pdp_with_last("garbage", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_counter_after_unknown_no_previous() {
        let ds = counter_ds(600);
        let pdp = pdp_with_last("U", 10.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(400.0), &resolved(1030, 10));
        assert_eq!(r, Some(UnknownReason::NoPreviousValue));
    }

    // --- DCOUNTER classification ---

    #[test]
    fn classify_dcounter_first_update_no_previous() {
        let ds = dcounter_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(10.5), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::NoPreviousValue));
    }

    #[test]
    fn classify_dderive_uses_signed_fractional_difference() {
        let ds = dcounter_ds(600, None, None);
        let pdp = pdp_with_last("10.25", 0.0);
        let (reason, pdp_new) = decide_pdp(
            &DsDefInfo {
                expression: None,
                ds_type: DsType::DDerive,
                ..ds
            },
            &pdp,
            UpdateValue::Value(8.5),
            10.0,
        )
        .unwrap();
        assert_eq!(reason, None);
        assert_eq!(pdp_new, -1.75);
    }

    #[test]
    fn classify_dderive_checks_bounds_on_rate() {
        let ds = DsDefInfo {
            expression: None,
            ds_type: DsType::DDerive,
            min: Some(-0.2),
            max: Some(0.2),
            ..dcounter_ds(600, None, None)
        };
        let pdp = pdp_with_last("10.25", 0.0);
        assert_eq!(
            classify_pdp(&ds, &pdp, UpdateValue::Value(8.5), &resolved(1020, 10)),
            None
        );
    }

    #[test]
    fn classify_dderive_missing_baseline_is_unknown() {
        let ds = DsDefInfo {
            expression: None,
            ds_type: DsType::DDerive,
            ..dcounter_ds(600, None, None)
        };
        let pdp = pdp_with_last("U", 0.0);
        assert_eq!(
            classify_pdp(&ds, &pdp, UpdateValue::Value(8.5), &resolved(1020, 10)),
            Some(UnknownReason::NoPreviousValue)
        );
    }

    #[test]
    fn classify_dderive_unreadable_baseline_is_rejected() {
        let ds = DsDefInfo {
            expression: None,
            ds_type: DsType::DDerive,
            ..dcounter_ds(600, None, None)
        };
        let pdp = pdp_with_last("bad", 0.0);
        assert!(matches!(
            decide_pdp(&ds, &pdp, UpdateValue::Value(8.5), 10.0),
            Err(Error::CorruptFile(_))
        ));
    }

    #[test]
    fn classify_dcounter_last_ds_starting_with_u_no_previous() {
        let ds = dcounter_ds(600, None, None);
        let pdp = pdp_with_last("Uforeign", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(10.5), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::NoPreviousValue));
    }

    #[test]
    fn classify_dcounter_increase_and_direction_reversal() {
        let ds = dcounter_ds(600, None, None);
        let pdp = pdp_with_last("10", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(10.5), &resolved(1020, 10));
        assert_eq!(r, None);
        let (_, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(10.5), 10.0).unwrap();
        assert_eq!(pdp_new, 0.5);

        let pdp = pdp_with_last("10.5", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(10.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));

        // Negative counter becoming more negative is an increase; moving
        // toward zero is a reset.
        let pdp = pdp_with_last("-10", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(-10.5), &resolved(1020, 10));
        assert_eq!(r, None);
        let pdp = pdp_with_last("-10.5", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(-10.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_dcounter_bounds_checked_on_rate() {
        let ds = dcounter_ds(600, Some(0.0), Some(20.0));
        let pdp = pdp_with_last("100", 0.0);
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r, None);
        let ds_max = dcounter_ds(600, None, Some(10.0));
        let r = classify_pdp(
            &ds_max,
            &pdp,
            UpdateValue::Value(250.0),
            &resolved(1020, 10),
        );
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_dcounter_unparseable_last_ds_is_error_except_when_parse_skipped() {
        let ds = dcounter_ds(600, None, None);
        let pdp = pdp_with_last("garbage", 0.0);
        let err = decide_pdp(&ds, &pdp, UpdateValue::Value(10.0), 10.0).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("last_ds 'garbage'")),
            "got {err:?}"
        );
        // Submitted U skips parsing.
        let r = decide_pdp(&ds, &pdp, UpdateValue::Unknown, 10.0).unwrap();
        assert_eq!(r.0, Some(UnknownReason::SubmittedUnknown));
        assert!(r.1.is_nan());
        // Heartbeat exceeded forces last_ds to "U" before parsing.
        let ds_hb = dcounter_ds(20, None, None);
        let r = decide_pdp(&ds_hb, &pdp, UpdateValue::Value(10.0), 40.0).unwrap();
        assert_eq!(r.0, Some(UnknownReason::HeartbeatExceeded));
        assert!(r.1.is_nan());
    }

    // --- ABSOLUTE classification ---

    #[test]
    fn classify_absolute_first_decreasing_u_and_ignores_last_ds() {
        let ds = absolute_ds(600, None, None);
        // First value with last_ds = "U" computes v / Δt immediately (no baseline).
        let (reason, pdp_new) =
            decide_pdp(&ds, &fresh_pdp(), UpdateValue::Value(100.0), 10.0).unwrap();
        assert_eq!(reason, None);
        assert_eq!(pdp_new, 100.0);

        // Decreasing, negative and zero values are not special cases; garbage last_ds is ignored.
        let pdp = pdp_with_last("garbage", 0.0);
        for v in [50.0, -20.0, 0.0] {
            let (reason, pdp_new) = decide_pdp(&ds, &pdp, UpdateValue::Value(v), 10.0).unwrap();
            assert_eq!(reason, None);
            assert_eq!(pdp_new, v);
        }

        let r = classify_pdp(&ds, &pdp, UpdateValue::Unknown, &resolved(1030, 10));
        assert_eq!(r, Some(UnknownReason::SubmittedUnknown));
    }

    #[test]
    fn classify_absolute_heartbeat_and_rate_bounds() {
        // Heartbeat: equal is known, exceeded is unknown.
        let ds_hb = absolute_ds(20, None, None);
        let pdp = fresh_pdp();
        assert_eq!(
            classify_pdp(&ds_hb, &pdp, UpdateValue::Value(100.0), &resolved(1020, 20)),
            None
        );
        assert_eq!(
            classify_pdp(&ds_hb, &pdp, UpdateValue::Value(100.0), &resolved(1041, 21)),
            Some(UnknownReason::HeartbeatExceeded)
        );

        // Bounds apply to the rate v / Δt, not the raw value.
        // interval = 10, min = 2, max = 5:
        // - v = 10 -> rate = 1 < 2 -> OutOfBounds
        // - v = 20 -> rate = 2 == min -> known (also kills v % interval -> 0 < 2)
        // - v = 50 -> rate = 5 == max -> known (also kills v * interval -> 500 > 5)
        // - v = 80 -> rate = 8 > 5 -> OutOfBounds
        let ds_bounds = absolute_ds(600, Some(2.0), Some(5.0));
        assert_eq!(
            classify_pdp(
                &ds_bounds,
                &pdp,
                UpdateValue::Value(10.0),
                &resolved(1010, 10)
            ),
            Some(UnknownReason::OutOfBounds)
        );
        assert_eq!(
            classify_pdp(
                &ds_bounds,
                &pdp,
                UpdateValue::Value(20.0),
                &resolved(1010, 10)
            ),
            None
        );
        assert_eq!(
            classify_pdp(
                &ds_bounds,
                &pdp,
                UpdateValue::Value(50.0),
                &resolved(1010, 10)
            ),
            None
        );
        assert_eq!(
            classify_pdp(
                &ds_bounds,
                &pdp,
                UpdateValue::Value(80.0),
                &resolved(1010, 10)
            ),
            Some(UnknownReason::OutOfBounds)
        );
        assert_eq!(
            classify_pdp(
                &ds_bounds,
                &pdp,
                UpdateValue::Value(f64::NAN),
                &resolved(1010, 10)
            ),
            Some(UnknownReason::OutOfBounds)
        );
    }

    #[test]
    fn decide_pdp_compute_hits_invariant() {
        let pdp = fresh_pdp();
        let ds = DsDefInfo {
            expression: None,
            name: "u".into(),
            ds_type: DsType::Compute,
            heartbeat: 600,
            min: None,
            max: None,
        };
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            decide_pdp(&ds, &pdp, UpdateValue::Value(1.0), 10.0)
        }));
        assert!(result.is_err(), "expected invariant panic for Compute");
    }

    // 5. Outside min/max bounds → OutOfBounds

    #[test]
    fn classify_below_min_is_out_of_bounds() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(5.0), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_above_max_is_out_of_bounds() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_at_min_boundary_is_known() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(10.0), &resolved(1010, 10));
        assert_eq!(r, None);
    }

    #[test]
    fn classify_at_max_boundary_is_known() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(100.0), &resolved(1010, 10));
        assert_eq!(r, None);
    }

    #[test]
    fn classify_below_min_only_min_defined() {
        let ds = gauge_ds(600, Some(10.0), None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(5.0), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_above_max_only_max_defined() {
        let ds = gauge_ds(600, None, Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(200.0), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_derive_rate_out_of_bounds() {
        let ds = DsDefInfo {
            expression: None,
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat: 600,
            min: Some(0.0),
            max: Some(10.0),
        };
        let pdp = pdp_with_last("100", 0.0);
        // rate = (250-100)/10 = 15 > max 10 → OutOfBounds
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    // Guards the arithmetic operators in `decide_pdp` (reached through
    // `classify_pdp`) against mutation:
    // with max=20, the correct rate 15 is within bounds (None), but the
    // mutated rates (250+100)/10=35 or (250-100)*10=1500 exceed max → the
    // assertion None fails under mutation, killing the mutant.
    #[test]
    fn classify_derive_rate_within_bounds_distinguishes_operators() {
        let ds = DsDefInfo {
            expression: None,
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat: 600,
            min: Some(0.0),
            max: Some(20.0),
        };
        let pdp = pdp_with_last("100", 0.0);
        // rate = (250-100)/10 = 15, within [0, 20] → None
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r, None, "rate 15 must be within [0,20]");
    }

    // 6. Known value within bounds → None (known)

    #[test]
    fn classify_gauge_known_value_is_none() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(42.0), &resolved(1010, 10));
        assert_eq!(r, None);
    }

    #[test]
    fn classify_gauge_within_bounds_is_none() {
        let ds = gauge_ds(600, Some(10.0), Some(100.0));
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(50.0), &resolved(1010, 10));
        assert_eq!(r, None);
    }

    #[test]
    fn classify_derive_known_rate_is_none() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        // rate = (250-100)/10 = 15, no bounds → known
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r, None);
    }

    // NaN submitted as a known value → raw is NaN → OutOfBounds
    #[test]
    fn classify_nan_value_is_out_of_bounds() {
        let ds = gauge_ds(600, None, None);
        let pdp = fresh_pdp();
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(f64::NAN), &resolved(1010, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    #[test]
    fn classify_nan_value_derive_is_out_of_bounds() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        // (NaN - 100) / 10 = NaN → OutOfBounds
        let r = classify_pdp(&ds, &pdp, UpdateValue::Value(f64::NAN), &resolved(1020, 10));
        assert_eq!(r, Some(UnknownReason::OutOfBounds));
    }

    // 7. U propagation: known sequence → U → known

    #[test]
    fn classify_propagation_sequence_known_unknown_known() {
        let ds = gauge_ds(600, None, None);

        // Step 1: known value 42 → None
        let pdp0 = fresh_pdp();
        let r1 = classify_pdp(&ds, &pdp0, UpdateValue::Value(42.0), &resolved(1010, 10));
        assert_eq!(r1, None);

        // Step 2: submitted U → SubmittedUnknown, last_ds becomes "U"
        let pdp1 = pdp_with_last("42", 0.0);
        let r2 = classify_pdp(&ds, &pdp1, UpdateValue::Unknown, &resolved(1020, 10));
        assert_eq!(r2, Some(UnknownReason::SubmittedUnknown));

        // Step 3: known value 84, last_ds = "U" (GAUGE does not depend on last_ds) → None
        let pdp2 = pdp_with_last("U", 10.0);
        let r3 = classify_pdp(&ds, &pdp2, UpdateValue::Value(84.0), &resolved(1030, 10));
        assert_eq!(r3, None);
    }

    #[test]
    fn classify_propagation_derive_known_unknown_known() {
        let ds = derive_ds(600);

        // Step 1: 100, last_ds="U" → NoPreviousValue
        let pdp0 = fresh_pdp();
        let r1 = classify_pdp(&ds, &pdp0, UpdateValue::Value(100.0), &resolved(1010, 10));
        assert_eq!(r1, Some(UnknownReason::NoPreviousValue));

        // Step 2: 250, last_ds="100" → rate 15, known
        let pdp1 = pdp_with_last("100", 10.0);
        let r2 = classify_pdp(&ds, &pdp1, UpdateValue::Value(250.0), &resolved(1020, 10));
        assert_eq!(r2, None);

        // Step 3: submitted U → SubmittedUnknown, last_ds becomes "U" again
        let pdp2 = pdp_with_last("250", 0.0);
        let r3 = classify_pdp(&ds, &pdp2, UpdateValue::Unknown, &resolved(1030, 10));
        assert_eq!(r3, Some(UnknownReason::SubmittedUnknown));

        // Step 4: 400, last_ds="U" → NoPreviousValue (the U broke the chain)
        let pdp3 = pdp_with_last("U", 10.0);
        let r4 = classify_pdp(&ds, &pdp3, UpdateValue::Value(400.0), &resolved(1040, 10));
        assert_eq!(r4, Some(UnknownReason::NoPreviousValue));
    }

    // 8. Intervals without data: unknown_sec accumulates (tested via
    //    `simple_update`/`process_pdp_st`; here we only check the classification
    //    on several consecutive `U`)

    #[test]
    fn classify_consecutive_unknowns_all_submitted_unknown() {
        let ds = gauge_ds(600, None, None);
        let pdp = pdp_with_last("U", 5.0);
        for elapsed in [3u64, 7, 10] {
            let r = classify_pdp(
                &ds,
                &pdp,
                UpdateValue::Unknown,
                &resolved(1000 + elapsed as i64, elapsed),
            );
            assert_eq!(
                r,
                Some(UnknownReason::SubmittedUnknown),
                "elapsed={elapsed}"
            );
        }
    }

    // 9. decide_pdp (shared table): the pdp_new half of the tuple.

    #[test]
    fn decide_pdp_known_gauge_returns_value_times_interval() {
        let ds = gauge_ds(600, None, None);
        let r = decide_pdp(&ds, &fresh_pdp(), UpdateValue::Value(42.0), 10.0).unwrap();
        assert_eq!(r, (None, 420.0));
    }

    #[test]
    fn decide_pdp_known_derive_returns_raw_diff() {
        let ds = derive_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        // pdp_new is the raw diff (150), not rate * interval computed back.
        let r = decide_pdp(&ds, &pdp, UpdateValue::Value(250.0), 10.0).unwrap();
        assert_eq!(r, (None, 150.0));
    }

    #[test]
    fn decide_pdp_known_counter_returns_raw_diff() {
        let ds = counter_ds(600);
        let pdp = pdp_with_last("100", 0.0);
        // pdp_new is the raw diff (150), not rate * interval computed back.
        let r = decide_pdp(&ds, &pdp, UpdateValue::Value(250.0), 10.0).unwrap();
        assert_eq!(r, (None, 150.0));
    }

    #[test]
    fn decide_pdp_unknown_returns_nan_with_reason() {
        let ds = gauge_ds(600, None, None);
        let r = decide_pdp(&ds, &fresh_pdp(), UpdateValue::Unknown, 10.0).unwrap();
        assert_eq!(r.0, Some(UnknownReason::SubmittedUnknown));
        assert!(r.1.is_nan());
    }

    // 10. Consistency classify_pdp vs compute_pdp_new: classify_pdp returns
    //     Some exactly when compute_pdp_new returns a NaN pdp_new.

    #[test]
    fn classify_matches_compute_pdp_new_nan() {
        use crate::pdp::compute_pdp_new;
        // Baseline just below the 32-bit wrap threshold, for the overflow case.
        let overflow_baseline = format!("{}", crate::pdp::COUNTER_WRAP_32_ADDEND - 95.0);
        let cases: Vec<(DsDefInfo, PdpPrepState, UpdateValue, ResolvedTime)> = vec![
            (
                gauge_ds(600, None, None),
                fresh_pdp(),
                UpdateValue::Value(42.0),
                resolved(1010, 10),
            ),
            (
                gauge_ds(600, None, None),
                fresh_pdp(),
                UpdateValue::Unknown,
                resolved(1010, 10),
            ),
            (
                gauge_ds(20, None, None),
                pdp_with_last("42", 0.0),
                UpdateValue::Value(84.0),
                resolved(1050, 40),
            ),
            (
                gauge_ds(600, Some(10.0), Some(100.0)),
                fresh_pdp(),
                UpdateValue::Value(5.0),
                resolved(1010, 10),
            ),
            (
                derive_ds(600),
                fresh_pdp(),
                UpdateValue::Value(100.0),
                resolved(1010, 10),
            ),
            (
                derive_ds(600),
                pdp_with_last("100", 0.0),
                UpdateValue::Value(250.0),
                resolved(1020, 10),
            ),
            (
                derive_ds(600),
                pdp_with_last("garbage", 0.0),
                UpdateValue::Value(200.0),
                resolved(1020, 10),
            ),
            (
                counter_ds(600),
                fresh_pdp(),
                UpdateValue::Value(100.0),
                resolved(1010, 10),
            ),
            (
                counter_ds(600),
                pdp_with_last("100", 0.0),
                UpdateValue::Value(250.0),
                resolved(1020, 10),
            ),
            (
                counter_ds(600),
                pdp_with_last(&overflow_baseline, 0.0),
                UpdateValue::Value(100.0),
                resolved(1020, 10),
            ),
            (
                counter_ds(600),
                pdp_with_last("1000", 0.0),
                UpdateValue::Value(100.0),
                resolved(1020, 10),
            ),
            (
                counter_ds(600),
                pdp_with_last("garbage", 0.0),
                UpdateValue::Value(200.0),
                resolved(1020, 10),
            ),
            (
                dcounter_ds(600, None, None),
                fresh_pdp(),
                UpdateValue::Value(10.5),
                resolved(1010, 10),
            ),
            (
                dcounter_ds(600, None, None),
                pdp_with_last("10", 0.0),
                UpdateValue::Value(10.5),
                resolved(1020, 10),
            ),
            (
                dcounter_ds(600, None, None),
                pdp_with_last("10.5", 0.0),
                UpdateValue::Value(10.0),
                resolved(1020, 10),
            ),
        ];
        for (ds, pdp, val, res) in cases {
            let classified = classify_pdp(&ds, &pdp, val, &res);
            let computed = compute_pdp_new(&ds, &pdp, val, res.elapsed as f64).unwrap();
            assert_eq!(
                classified.is_some(),
                computed.pdp_new.is_nan(),
                "mismatch for ds={:?} val={:?} elapsed={}: classify={:?} compute={}",
                ds.ds_type,
                val,
                res.elapsed,
                classified,
                computed.pdp_new
            );
        }
    }
}
