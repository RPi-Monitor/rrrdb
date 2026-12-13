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
//!   is rejected.

use std::time::{SystemTime, UNIX_EPOCH};

use crate::api::Timestamp;
use crate::error::Error;
use crate::format::{fits_time_t, TIME_T_SIZE};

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
    /// Start of the step containing `last_up` (`last_up - last_up % step`).
    pub proc_pdp_st: i64,
    /// Start of the step containing `at` (`at - at % step`).
    pub occu_pdp_st: i64,
    /// Seconds of the interval `[last_up, at)` falling before the last step
    /// boundary (`occu_pdp_st - last_up`), or the whole `elapsed` when no
    /// boundary was crossed. As `f64` like the oracle (usec support).
    pub pre_int: f64,
    /// Seconds of the interval falling after the last step boundary
    /// (`at % step`), or 0 when no boundary was crossed.
    pub post_int: f64,
    /// Number of step boundaries crossed: `(occu_pdp_st - proc_pdp_st) / step`.
    pub elapsed_pdp_st: u64,
    /// Absolute step index of the step containing `last_up`
    /// (`proc_pdp_st / step`).
    pub proc_pdp_cnt: u64,
}

/// Resolves `ts` to an absolute timestamp and validates it against the file's
/// `last_up` and base `pdp_step`.
///
/// Returns [`Error::InvalidTimestamp`] when:
/// - the resolved time does not fit in a native `time_t` (ADR-007);
/// - the resolved time is not strictly greater than `last_up`;
/// - the elapsed time `at - last_up` overflows (both ends at the extremes of
///   the `i64` range).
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
            // Invariant policy (ADR-026, audit action A6): a system clock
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

    // Invariant (ADR-026, audit action A6): pdp_step > 0 is guaranteed by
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
    let step_i = i64::try_from(pdp_step).map_err(|_| {
        Error::InvalidTimestamp(format!("base step (pdp_step) {pdp_step} exceeds i64::MAX"))
    })?;

    let steps_elapsed = elapsed / pdp_step;
    let step_offset = elapsed % pdp_step;

    // Absolute step boundaries (rrdtool 1.11.0 calculate_elapsed_steps).
    // Rust's `%` on i64 is truncated like C's, so the formulas match the
    // oracle for negative timestamps too.
    // Plain subtraction (checked_sub removed, P101b): step_i > 0 was
    // enforced above and the truncated remainder takes the operand's sign
    // with |r| <= |operand|, so x - x % step_i rounds x toward zero to a
    // multiple of step_i and always lies between 0 and x - it cannot
    // overflow for any i64 x (ADR-026 invariant policy).
    let proc_pdp_st = last_up - last_up % step_i;
    debug_assert_eq!(proc_pdp_st % step_i, 0);
    let occu_pdp_st = at - at % step_i;
    debug_assert_eq!(occu_pdp_st % step_i, 0);
    let (pre_int, post_int) = if occu_pdp_st > proc_pdp_st {
        let pre = occu_pdp_st.checked_sub(last_up).ok_or_else(|| {
            Error::InvalidTimestamp(format!("elapsed before boundary from {last_up} overflows"))
        })?;
        (pre as f64, (at % step_i) as f64)
    } else {
        (elapsed as f64, 0.0)
    };
    // Cannot overflow either (P101b): when occu_pdp_st > proc_pdp_st the
    // gap is <= occu_pdp_st if proc_pdp_st >= 0, or <= the checked pre
    // above if proc_pdp_st < 0 (then last_up < 0, so its remainder is
    // non-positive); otherwise both boundaries round toward zero and the
    // elapsed check above bounds their gap.
    let elapsed_diff = occu_pdp_st - proc_pdp_st;
    let elapsed_pdp_st = (elapsed_diff / step_i) as u64;
    // C unsigned arithmetic wraps a negative absolute PDP index into u64.
    // This keeps pre-epoch foreign files from panicking or failing to write.
    let proc_pdp_cnt = (proc_pdp_st / step_i) as u64;

    Ok(ResolvedTime {
        at,
        elapsed,
        steps_elapsed,
        step_offset,
        proc_pdp_st,
        occu_pdp_st,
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

    #[test]
    fn negative_last_up_uses_wrapping_unsigned_step_index() {
        let r = resolve_update_time(-10, 10, Timestamp::At(10)).unwrap();
        assert_eq!(r.elapsed, 20);
        assert_eq!(r.proc_pdp_cnt, u64::MAX);
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn pdp_step_above_i64_max_is_rejected() {
        let err = resolve_update_time(0, i64::MAX as u64 + 1, Timestamp::At(1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("i64::MAX")),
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
    fn step_boundary_before_last_up_overflow_is_rejected() {
        // last_up = i64::MIN, step = 10, at = -1: elapsed = i64::MAX fits,
        // occu_pdp_st = 0 and proc_pdp_st = i64::MIN + 8, but
        // pre = occu_pdp_st - last_up = 0 - i64::MIN overflows.
        let err = resolve_update_time(i64::MIN, 10, Timestamp::At(-1)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("overflows")),
            "got {err:?}"
        );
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
