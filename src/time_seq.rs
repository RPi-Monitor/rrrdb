//! Temporal sequence validation for `update` (P41).
//!
//! [`resolve_update_time`] turns a [`Timestamp`] (current time or explicit)
//! into a validated, absolute update time and computes the alignment
//! boundaries on the base `step`: how many seconds elapsed since the file's
//! `last_up`, how many whole steps were crossed, and the offset inside the
//! current step.
//!
//! Rules (rrdtool oracle semantics):
//! - the update time must be **strictly greater** than `last_up` (an update
//!   at or before the last update is rejected with [`Error::InvalidTimestamp`]);
//! - the resolved time must fit in a native `time_t` (ADR-007);
//! - `Timestamp::Now` uses the system clock; a clock before the Unix epoch
//!   resolves to 0 (defensive fallback, CODING_STANDARDS.md).

use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::Timestamp;
use crate::error::Error;
use crate::format::{fits_time_t, fits_ulong, TIME_T_SIZE, ULONG_SIZE};

/// Reinterprets a native unsigned value as the matching signed C `long`
/// (sign-extended to `i64`).
fn native_signed(v: usize) -> i64 {
    v as isize as i64
}

/// A validated update time, resolved against a file's `last_up` and `step`.
///
/// Besides `elapsed`, this carries the absolute step-boundary fields used by
/// the rrdtool 1.11.0 oracle (`calculate_elapsed_steps` in rrd_update.c):
/// PDP steps are aligned to absolute multiples of `pdp_step` since the Unix
/// epoch, **not** relative to `last_up`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ResolvedTime {
    /// Absolute update timestamp in seconds since the Unix epoch.
    pub at: i64,
    /// Seconds elapsed since the file's `last_up` (always > 0).
    pub elapsed: u64,
    /// Number of whole base steps elapsed since `last_up` (`elapsed / step`).
    pub steps_elapsed: u64,
    /// Offset in seconds inside the current step (`elapsed % step`, in `0..step`).
    pub step_offset: u64,
    /// Step boundary containing `last_up` (oracle unsigned `proc_pdp_st`,
    /// reinterpreted as C `(long)`; negative for most pre-epoch values).
    pub proc_pdp_st: i64,
    /// Step boundary containing `at` (oracle unsigned `occu_pdp_st`,
    /// reinterpreted as C `(long)`; negative for most pre-epoch values).
    pub occu_pdp_st: i64,
    /// Seconds of the interval `[last_up, at)` falling before the last step
    /// boundary (`(long) occu_pdp_st - last_up`), or the whole `elapsed` when
    /// `occu_pdp_st <= proc_pdp_st` in native unsigned comparison (no boundary
    /// crossed, or unsigned wraparound across the epoch, P116). As `f64` like
    /// the oracle (usec support).
    pub pre_int: f64,
    /// Seconds of the interval falling after the last step boundary
    /// (oracle unsigned `occu_pdp_age`), or 0 when `occu_pdp_st <= proc_pdp_st`
    /// in native unsigned comparison (no boundary crossed, or unsigned
    /// wraparound across the epoch, P116).
    pub post_int: f64,
    /// Number of step boundaries crossed: unsigned
    /// `(occu_pdp_st - proc_pdp_st) / step` (wrapping subtraction).
    pub elapsed_pdp_st: u64,
    /// Absolute unsigned step index of the step containing `last_up`
    /// (`proc_pdp_st / step`).
    pub proc_pdp_cnt: u64,
}

/// Resolves `ts` to an absolute timestamp and validates it against the file's
/// `last_up` and base `pdp_step`.
///
/// Returns [`Error::InvalidTimestamp`] when:
/// - the resolved time does not fit in a native `time_t` (ADR-007);
/// - the resolved time is not strictly greater than `last_up`;
/// - `last_up` does not fit in a native `time_t`;
/// - the elapsed time `at - last_up` overflows (both ends at the extremes of
///   the `i64` range);
/// - `pdp_step` is zero, exceeds `i64::MAX`, or does not fit a native
///   `unsigned long`.
///
/// `Timestamp::Now` uses the system clock; a clock before the Unix epoch
/// (never happens in practice) resolves to 0.
pub fn resolve_update_time(
    last_up: i64,
    pdp_step: u64,
    ts: Timestamp,
) -> Result<ResolvedTime, Error> {
    let at = match ts {
        Timestamp::Now => {
            // Invariant policy (CODING_STANDARDS.md (guards policy)): a system clock
            // before the Unix epoch is not impossible (misconfigured host),
            // so the fallback to 0 stays as ordinary defensive code, not a
            // debug_assert. `as i64` is exact for any realistic timestamp
            // (year < 292 billion).
            SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_secs() as i64)
                .unwrap_or(0)
        }
        Timestamp::At(t) => t,
    };

    if !fits_time_t(at, TIME_T_SIZE) {
        return Err(Error::InvalidTimestamp(format!(
            "timestamp {at} exceeds the native time_t range"
        )));
    }

    if at <= last_up {
        return Err(Error::InvalidTimestamp(format!(
            "timestamp {at} is not after the last update {last_up}"
        )));
    }

    if !fits_time_t(last_up, TIME_T_SIZE) {
        return Err(Error::InvalidTimestamp(format!(
            "last_up timestamp {last_up} exceeds the native time_t range"
        )));
    }

    // at > last_up, but at - last_up may still overflow i64 when both are at
    // opposite extremes (e.g. at = i64::MAX, last_up = -1).
    let elapsed_i64 = at.checked_sub(last_up).ok_or_else(|| {
        Error::InvalidTimestamp(format!("elapsed time from {last_up} to {at} overflows"))
    })?;
    // at > last_up was checked above, so elapsed_i64 > 0 and the cast to u64
    // preserves the value exactly.
    let elapsed = elapsed_i64 as u64;

    // Invariant (CODING_STANDARDS.md (guards policy)): pdp_step > 0 is guaranteed by
    // RrdState validation (the reader rejects a zero step), so in production
    // this branch is unreachable. resolve_update_time is pub, though, so the
    // check stays as structured input validation for direct callers (and
    // avoids a division-by-zero panic); it is deliberately not converted to
    // debug_assert!.
    if pdp_step == 0 {
        return Err(Error::InvalidTimestamp(
            "base step (pdp_step) is zero".into(),
        ));
    }
    if pdp_step > i64::MAX as u64 {
        return Err(Error::InvalidTimestamp(format!(
            "base step (pdp_step) {pdp_step} exceeds i64::MAX"
        )));
    }
    if !fits_ulong(pdp_step, ULONG_SIZE) {
        return Err(Error::InvalidTimestamp(format!(
            "base step (pdp_step) {pdp_step} exceeds the native unsigned long range"
        )));
    }
    let step_native = pdp_step as usize;

    let steps_elapsed = elapsed / pdp_step;
    let step_offset = elapsed % pdp_step;

    // Absolute step boundaries (rrdtool 1.11.0 calculate_elapsed_steps).
    // The oracle mixes time_t with unsigned long: C's usual arithmetic
    // conversions turn `last_up % pdp_step` and the boundary subtraction into
    // native unsigned wrapping arithmetic. `usize` has the native unsigned
    // long width on the supported targets, so pre-epoch (negative) timestamps
    // reproduce the oracle instead of Rust signed remainders.
    let last_up_unsigned = last_up as usize;
    let at_unsigned = at as usize;
    let proc_pdp_age = last_up_unsigned % step_native;
    let proc_pdp_st_unsigned = last_up_unsigned - proc_pdp_age;
    let occu_pdp_age = at_unsigned % step_native;
    let occu_pdp_st_unsigned = at_unsigned - occu_pdp_age;

    let (pre_int, post_int) = if occu_pdp_st_unsigned > proc_pdp_st_unsigned {
        // C: `(long) occu_pdp_st - last_up`. Both signed native values; the
        // result cannot overflow for a validated increasing time pair.
        let occu_signed = native_signed(occu_pdp_st_unsigned);
        ((occu_signed - last_up) as f64, occu_pdp_age as f64)
    } else {
        (elapsed as f64, 0.0)
    };
    let elapsed_diff = occu_pdp_st_unsigned.wrapping_sub(proc_pdp_st_unsigned);
    let elapsed_pdp_st = (elapsed_diff / step_native) as u64;
    let proc_pdp_cnt = (proc_pdp_st_unsigned / step_native) as u64;

    Ok(ResolvedTime {
        at,
        elapsed,
        steps_elapsed,
        step_offset,
        proc_pdp_st: native_signed(proc_pdp_st_unsigned),
        occu_pdp_st: native_signed(occu_pdp_st_unsigned),
        pre_int,
        post_int,
        elapsed_pdp_st,
        proc_pdp_cnt,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // --- Timestamp::At: basic acceptance and rejection ---

    #[test]
    fn at_after_last_up_is_accepted() {
        let r = resolve_update_time(1000, 10, Timestamp::At(1001)).unwrap();
        assert_eq!(r.at, 1001);
        assert_eq!(r.elapsed, 1);
        assert_eq!(r.steps_elapsed, 0);
        assert_eq!(r.step_offset, 1);
    }

    #[test]
    fn at_equal_to_last_up_is_rejected() {
        let err = resolve_update_time(1000, 10, Timestamp::At(1000)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("not after")),
            "got {err:?}"
        );
    }

    #[test]
    fn at_before_last_up_is_rejected() {
        let err = resolve_update_time(1000, 10, Timestamp::At(999)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("not after")),
            "got {err:?}"
        );
        let err = resolve_update_time(1000, 10, Timestamp::At(0)).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
    }

    // --- Step alignment boundaries ---

    #[test]
    fn step_boundary_exact_multiple() {
        // elapsed = 20, step = 10 → exactly 2 steps, offset 0.
        let r = resolve_update_time(1000, 10, Timestamp::At(1020)).unwrap();
        assert_eq!(r.elapsed, 20);
        assert_eq!(r.steps_elapsed, 2);
        assert_eq!(r.step_offset, 0);
    }

    #[test]
    fn step_boundary_one_second_before() {
        // elapsed = 19, step = 10 → 1 step + 9 s offset.
        let r = resolve_update_time(1000, 10, Timestamp::At(1019)).unwrap();
        assert_eq!(r.steps_elapsed, 1);
        assert_eq!(r.step_offset, 9);
    }

    #[test]
    fn step_boundary_one_second_after() {
        // elapsed = 21, step = 10 → 2 steps + 1 s offset.
        let r = resolve_update_time(1000, 10, Timestamp::At(1021)).unwrap();
        assert_eq!(r.steps_elapsed, 2);
        assert_eq!(r.step_offset, 1);
    }

    #[test]
    fn second_boundary_within_first_step() {
        // elapsed = 1, step = 300 → 0 steps, offset 1.
        let r = resolve_update_time(0, 300, Timestamp::At(1)).unwrap();
        assert_eq!(r.steps_elapsed, 0);
        assert_eq!(r.step_offset, 1);
    }

    #[test]
    fn no_boundary_crossed_keeps_whole_interval_in_pre_int() {
        // last_up and at in the same step: occu_pdp_st == proc_pdp_st, so
        // pre_int = elapsed and post_int = 0 (kills the `>` → `>=` mutant
        // on the occu_pdp_st > proc_pdp_st comparison).
        let r = resolve_update_time(1005, 10, Timestamp::At(1008)).unwrap();
        assert_eq!(r.elapsed, 3);
        assert_eq!(r.elapsed_pdp_st, 0);
        assert_eq!(r.pre_int, 3.0);
        assert_eq!(r.post_int, 0.0);
    }

    #[test]
    fn boundary_crossed_splits_pre_post_int() {
        // last_up = 1005, at = 1012: occu_pdp_st = 1010 > proc_pdp_st = 1000.
        let r = resolve_update_time(1005, 10, Timestamp::At(1012)).unwrap();
        assert_eq!(r.elapsed, 7);
        assert_eq!(r.elapsed_pdp_st, 1);
        assert_eq!(r.pre_int, 5.0); // 1010 - 1005
        assert_eq!(r.post_int, 2.0); // 1012 % 10
    }

    #[test]
    fn large_time_jump_crosses_many_steps() {
        // 1 day = 86400 s, step = 10 → 8640 steps.
        let r = resolve_update_time(0, 10, Timestamp::At(86_400)).unwrap();
        assert_eq!(r.elapsed, 86_400);
        assert_eq!(r.steps_elapsed, 8_640);
        assert_eq!(r.step_offset, 0);
    }

    #[test]
    fn step_of_one_second_every_second_is_a_step() {
        let r = resolve_update_time(0, 1, Timestamp::At(42)).unwrap();
        assert_eq!(r.steps_elapsed, 42);
        assert_eq!(r.step_offset, 0);
    }

    // --- Native time_t range (ADR-007) ---

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn timestamp_at_native_max_is_accepted_on_64_bit() {
        // On 64-bit, i64::MAX fits in a time_t.
        let r = resolve_update_time(0, 10, Timestamp::At(i64::MAX)).unwrap();
        assert_eq!(r.at, i64::MAX);
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn timestamp_at_native_max_is_accepted_on_32_bit() {
        // On 32-bit, i32::MAX is the largest time_t value.
        let r = resolve_update_time(0, 10, Timestamp::At(i64::from(i32::MAX))).unwrap();
        assert_eq!(r.at, i64::from(i32::MAX));
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn timestamp_above_native_range_is_rejected_on_32_bit() {
        let err = resolve_update_time(0, 10, Timestamp::At(i64::from(i32::MAX) + 1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("time_t")),
            "got {err:?}"
        );
        let err = resolve_update_time(0, 10, Timestamp::At(i64::from(i32::MIN) - 1)).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
    }

    // --- Overflow of elapsed = at - last_up ---
    // Only reachable on 64-bit: on 32-bit both at and last_up fit in i32, so
    // their difference always fits in i64.

    // --- Pre-epoch native unsigned arithmetic (P116) ---

    /// `proc_pdp_st` for `last_up = -15` or `-10`, step 10: the unsigned
    /// value is `2^N - 16`, whose quotient by 10 depends on the native width.
    #[cfg(target_pointer_width = "64")]
    const PRE_EPOCH_PROC_PDP_CNT: u64 = 1_844_674_407_370_955_160;
    #[cfg(target_pointer_width = "32")]
    const PRE_EPOCH_PROC_PDP_CNT: u64 = 429_496_728;

    #[test]
    fn negative_last_up_uses_oracle_unsigned_step_index() {
        // Oracle calculate_elapsed_steps: last_up = -10 is 2^N - 10, whose
        // unsigned remainder modulo 10 is 6, so proc_pdp_st = 2^N - 16.
        let r = resolve_update_time(-10, 10, Timestamp::At(10)).unwrap();
        assert_eq!(r.elapsed, 20);
        assert_eq!(r.proc_pdp_st, -16);
        assert_eq!(r.occu_pdp_st, 10);
        assert_eq!(r.pre_int, 20.0);
        assert_eq!(r.post_int, 0.0);
        assert_eq!(r.elapsed_pdp_st, 2);
        assert_eq!(r.proc_pdp_cnt, PRE_EPOCH_PROC_PDP_CNT);
    }

    #[test]
    fn pre_epoch_update_crossing_epoch_uses_oracle_unsigned_arithmetic() {
        // last_up = -15, at = -5, step = 10: oracle gives proc_pdp_st = -16
        // (signed view), occu_pdp_st = -6, pre_int = 9, post_int = 1 and
        // elapsed_pdp_st = 1 (empirically verified against RRDtool 1.11.0).
        let r = resolve_update_time(-15, 10, Timestamp::At(-5)).unwrap();
        assert_eq!(r.elapsed, 10);
        assert_eq!(r.steps_elapsed, 1);
        assert_eq!(r.step_offset, 0);
        assert_eq!(r.proc_pdp_st, -16);
        assert_eq!(r.occu_pdp_st, -6);
        assert_eq!(r.pre_int, 9.0);
        assert_eq!(r.post_int, 1.0);
        assert_eq!(r.elapsed_pdp_st, 1);
        assert_eq!(r.proc_pdp_cnt, PRE_EPOCH_PROC_PDP_CNT);
    }

    #[test]
    fn pre_epoch_update_to_positive_uses_oracle_unsigned_arithmetic() {
        // last_up = -15, at = 5, step = 10: occu_pdp_st = 0 is unsigned-less
        // than proc_pdp_st (2^N - 16), so the whole interval goes to pre_int
        // and the wrapped boundary gap (16) yields elapsed_pdp_st = 1.
        let r = resolve_update_time(-15, 10, Timestamp::At(5)).unwrap();
        assert_eq!(r.elapsed, 20);
        assert_eq!(r.proc_pdp_st, -16);
        assert_eq!(r.occu_pdp_st, 0);
        assert_eq!(r.pre_int, 20.0);
        assert_eq!(r.post_int, 0.0);
        assert_eq!(r.elapsed_pdp_st, 1);
        assert_eq!(r.proc_pdp_cnt, PRE_EPOCH_PROC_PDP_CNT);
    }

    #[test]
    fn pdp_step_above_i64_max_is_rejected() {
        let err = resolve_update_time(0, i64::MAX as u64 + 1, Timestamp::At(1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("i64::MAX")),
            "got {err:?}"
        );
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn pdp_step_at_i64_max_is_rejected_as_ulong_on_32_bit() {
        // On 32-bit, i64::MAX exceeds the native unsigned long, so the
        // unsigned-long validation must answer rather than the redundant
        // i64::MAX check.
        let err = resolve_update_time(0, i64::MAX as u64, Timestamp::At(1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("unsigned long")),
            "got {err:?}"
        );
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn pdp_step_at_i64_max_is_accepted() {
        let r = resolve_update_time(0, i64::MAX as u64, Timestamp::At(1)).unwrap();
        assert_eq!(r.steps_elapsed, 0);
        assert_eq!(r.step_offset, 1);
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn pdp_step_above_native_ulong_is_rejected_on_32_bit() {
        let err = resolve_update_time(0, u64::from(u32::MAX) + 1, Timestamp::At(1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("unsigned long")),
            "got {err:?}"
        );
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn elapsed_overflow_when_at_max_and_last_up_negative() {
        // at = i64::MAX, last_up = -1 → at - last_up = i64::MAX + 1 overflows.
        let err = resolve_update_time(-1, 10, Timestamp::At(i64::MAX)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("overflows")),
            "got {err:?}"
        );
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn pre_epoch_min_last_up_uses_oracle_unsigned_arithmetic() {
        // last_up = i64::MIN, step = 10, at = -1: unsigned proc_pdp_st is
        // 2^63 - 8 (signed positive), occu_pdp_st is 2^64 - 6 (signed -6),
        // so pre_int = -6 - i64::MIN = 2^63 - 6 (fits signed long).
        let r = resolve_update_time(i64::MIN, 10, Timestamp::At(-1)).unwrap();
        assert_eq!(r.elapsed, i64::MAX as u64);
        assert_eq!(r.proc_pdp_st, 9_223_372_036_854_775_800);
        assert_eq!(r.occu_pdp_st, -6);
        assert_eq!(r.pre_int, 9_223_372_036_854_775_802_u64 as f64);
        assert_eq!(r.post_int, 5.0);
        assert_eq!(r.elapsed_pdp_st, 922_337_203_685_477_581);
        assert_eq!(r.proc_pdp_cnt, 922_337_203_685_477_580);
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn last_up_below_native_time_t_range_is_rejected_on_32_bit() {
        // at fits in a 32-bit time_t and is after last_up, but last_up
        // itself is below i32::MIN. Only reachable through a direct call:
        // a decoded file's last_up always fits the native time_t.
        let err = resolve_update_time(i64::from(i32::MIN) - 1, 10, Timestamp::At(0)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("last_up timestamp")),
            "got {err:?}"
        );
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn elapsed_at_extreme_but_valid() {
        // at = i64::MAX, last_up = 0 → elapsed = i64::MAX, fits in u64.
        let r = resolve_update_time(0, 10, Timestamp::At(i64::MAX)).unwrap();
        assert_eq!(r.elapsed, i64::MAX as u64);
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn elapsed_at_native_extreme_on_32_bit() {
        // at = i32::MAX, last_up = 0 → elapsed = i32::MAX as u64.
        let r = resolve_update_time(0, 10, Timestamp::At(i64::from(i32::MAX))).unwrap();
        assert_eq!(r.elapsed, i32::MAX as u64);
    }

    // --- Zero step guard ---

    #[test]
    fn zero_step_is_rejected() {
        let err = resolve_update_time(0, 0, Timestamp::At(1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("step")),
            "got {err:?}"
        );
    }

    // --- Timestamp::Now ---

    #[test]
    fn now_resolves_to_current_time() {
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let r = resolve_update_time(0, 10, Timestamp::Now).unwrap();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        assert!(
            before <= r.at && r.at <= after,
            "at={} not in [{before}, {after}]",
            r.at
        );
        assert!(r.elapsed > 0);
    }

    #[test]
    fn now_rejected_when_last_up_is_in_the_future() {
        // last_up far in the future → now <= last_up → rejected.
        let err = resolve_update_time(i64::MAX - 1, 10, Timestamp::Now).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("not after")),
            "got {err:?}"
        );
    }
}
