//! Round Robin Archive (RRA) update logic (P44).
//!
//! When an update advances the file clock by `steps_elapsed` base steps,
//! each step produces one PDP that is pushed into every RRA. A RRA
//! accumulates PDPs in its `cdp_prep` scratch until `pdp_cnt` PDPs have been
//! seen; then a CDP (Consolidated Data Point) is computed with the archive's
//! consolidation function and written into the ring buffer at `cur_row`,
//! which then advances circularly (`(cur_row + 1) % row_cnt`).
//!
//! Oracle-verified semantics (rrdtool 1.9.0):
//! - `cdp_prep.scratch[0]` = accumulated primary value (sum for AVERAGE,
//!   max for MAX, min for MIN, last value for LAST);
//! - `cdp_prep.scratch[1]` = number of unknown PDPs in the current interval;
//! - `cdp_prep.scratch[2]` = total number of PDPs accumulated in the current
//!   interval (known + unknown);
//! - when `scratch[2] == pdp_cnt`, the CDP is consolidated: if
//!   `unkn / pdp_cnt > xff` the CDP is NaN (unknown), otherwise the
//!   consolidation function is applied;
//! - AVERAGE divides the accumulated sum by the number of **known** PDPs
//!   (`pdp_cnt - unkn`);
//! - intermediate steps of a time jump (no data) are unknown PDPs.

use crate::api::ConsolidationFunction;
use crate::reader::{RraDefInfo, SCRATCH_LEN};
use crate::unknown::is_unknown;

/// Index of the accumulated primary value in `cdp_prep.scratch`.
pub const CDP_VAL: usize = 0;
/// Index of the unknown-PDP counter in `cdp_prep.scratch`.
pub const CDP_UNKN_CNT: usize = 1;
/// Index of the total accumulated-PDP counter in `cdp_prep.scratch`.
pub const CDP_PDP_CNT: usize = 2;

/// Result of pushing one or more PDPs into one RRA.
#[derive(Debug, Clone, PartialEq)]
pub struct RraPushResult {
    /// New `cdp_prep.scratch` values after the push.
    pub scratch: [f64; SCRATCH_LEN],
    /// New `rra_ptr.cur_row` after the push.
    pub cur_row: u64,
    /// CDP values written to the ring during this push (one per
    /// consolidation that completed). Empty if no CDP was completed.
    pub written: Vec<f64>,
}

/// Accumulates one PDP value into a CDP scratch array, according to the
/// consolidation function. Returns the updated scratch.
///
/// The scratch layout is:
/// - `scratch[CDP_VAL]` = accumulated primary value;
/// - `scratch[CDP_UNKN_CNT]` = unknown PDP count;
/// - `scratch[CDP_PDP_CNT]` = total PDP count (known + unknown).
pub fn accumulate_pdp(
    cf: ConsolidationFunction,
    scratch: &[f64; SCRATCH_LEN],
    pdp_value: f64,
) -> [f64; SCRATCH_LEN] {
    let mut s = *scratch;
    s[CDP_PDP_CNT] = (s[CDP_PDP_CNT].max(0.0) as u64).saturating_add(1) as f64;
    if is_unknown(pdp_value) {
        s[CDP_UNKN_CNT] = (s[CDP_UNKN_CNT].max(0.0) as u64).saturating_add(1) as f64;
    } else {
        s[CDP_VAL] = match cf {
            ConsolidationFunction::Average => {
                let base = if is_unknown(s[CDP_VAL]) {
                    0.0
                } else {
                    s[CDP_VAL]
                };
                base + pdp_value
            }
            ConsolidationFunction::Maximum => {
                if is_unknown(s[CDP_VAL]) {
                    pdp_value
                } else {
                    s[CDP_VAL].max(pdp_value)
                }
            }
            ConsolidationFunction::Minimum => {
                if is_unknown(s[CDP_VAL]) {
                    pdp_value
                } else {
                    s[CDP_VAL].min(pdp_value)
                }
            }
            ConsolidationFunction::Last => pdp_value,
        };
    }
    s
}

/// Consolidates the accumulated scratch into a final CDP value.
///
/// Returns NaN when the fraction of unknown PDPs exceeds `xff`
/// (`unkn / pdp_cnt > xff`). Otherwise applies the consolidation function:
/// - AVERAGE: `sum / (pdp_cnt - unkn)` (average over known PDPs only);
/// - MAX / MIN / LAST: the accumulated primary value as-is.
pub fn consolidate(
    cf: ConsolidationFunction,
    scratch: &[f64; SCRATCH_LEN],
    pdp_cnt: u64,
    xff: f64,
) -> f64 {
    let unkn = scratch[CDP_UNKN_CNT].max(0.0) as u64;
    let total = scratch[CDP_PDP_CNT].max(0.0) as u64;
    // Use the actual accumulated count when it is smaller than pdp_cnt
    // (defensive: consolidation is only called when total == pdp_cnt).
    let denom = total.max(1);
    if (unkn as f64) / (denom as f64) > xff {
        return f64::NAN;
    }
    let known = pdp_cnt.saturating_sub(unkn);
    match cf {
        ConsolidationFunction::Average => {
            if known == 0 {
                f64::NAN
            } else {
                scratch[CDP_VAL] / known as f64
            }
        }
        ConsolidationFunction::Maximum
        | ConsolidationFunction::Minimum
        | ConsolidationFunction::Last => scratch[CDP_VAL],
    }
}

/// Resets a CDP scratch array to its initial (empty) state.
pub fn reset_scratch() -> [f64; SCRATCH_LEN] {
    let mut s = [0.0; SCRATCH_LEN];
    s[CDP_VAL] = f64::NAN;
    s
}

/// Pushes `steps` PDPs (all carrying `pdp_value`) into one RRA.
///
/// `scratch` is the current `cdp_prep.scratch` of this (DS, RRA) pair and
/// `cur_row` the current ring pointer. Returns the new scratch, the new
/// `cur_row`, and every CDP value written to the ring (in order).
///
/// Each PDP is accumulated; whenever the accumulated count reaches
/// `rra.pdp_cnt`, a CDP is consolidated, "written" (returned in `written`),
/// `cur_row` advances circularly, and the scratch is reset.
pub fn push_pdps(
    rra: &RraDefInfo,
    scratch: &[f64; SCRATCH_LEN],
    cur_row: u64,
    pdp_value: f64,
    steps: u64,
) -> RraPushResult {
    let mut s = *scratch;
    let mut row = cur_row;
    let mut written = Vec::new();
    for _ in 0..steps {
        s = accumulate_pdp(rra.cf, &s, pdp_value);
        let accumulated = s[CDP_PDP_CNT].max(0.0) as u64;
        if accumulated >= rra.pdp_cnt {
            let cdp = consolidate(rra.cf, &s, rra.pdp_cnt, rra.xff);
            written.push(cdp);
            row = (row + 1) % rra.row_cnt;
            s = reset_scratch();
        }
    }
    RraPushResult {
        scratch: s,
        cur_row: row,
        written,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rra(cf: ConsolidationFunction, pdp_cnt: u64, row_cnt: u64, xff: f64) -> RraDefInfo {
        RraDefInfo {
            cf,
            row_cnt,
            pdp_cnt,
            xff,
        }
    }

    fn fresh_scratch() -> [f64; SCRATCH_LEN] {
        reset_scratch()
    }

    // --- accumulate_pdp ---

    #[test]
    fn accumulate_average_sums_known_pdps() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Average, &s, 10.0);
        assert_eq!(s[CDP_VAL], 10.0);
        assert_eq!(s[CDP_UNKN_CNT], 0.0);
        assert_eq!(s[CDP_PDP_CNT], 1.0);
        s = accumulate_pdp(ConsolidationFunction::Average, &s, 20.0);
        assert_eq!(s[CDP_VAL], 30.0);
        assert_eq!(s[CDP_PDP_CNT], 2.0);
    }

    #[test]
    fn accumulate_average_counts_unknowns_separately() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Average, &s, 10.0);
        s = accumulate_pdp(ConsolidationFunction::Average, &s, f64::NAN);
        assert_eq!(s[CDP_VAL], 10.0, "unknown does not add to the sum");
        assert_eq!(s[CDP_UNKN_CNT], 1.0);
        assert_eq!(s[CDP_PDP_CNT], 2.0);
    }

    #[test]
    fn accumulate_max_keeps_the_maximum() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Maximum, &s, 10.0);
        assert_eq!(s[CDP_VAL], 10.0);
        s = accumulate_pdp(ConsolidationFunction::Maximum, &s, 5.0);
        assert_eq!(s[CDP_VAL], 10.0);
        s = accumulate_pdp(ConsolidationFunction::Maximum, &s, 42.0);
        assert_eq!(s[CDP_VAL], 42.0);
    }

    #[test]
    fn accumulate_min_keeps_the_minimum() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Minimum, &s, 10.0);
        assert_eq!(s[CDP_VAL], 10.0);
        s = accumulate_pdp(ConsolidationFunction::Minimum, &s, 50.0);
        assert_eq!(s[CDP_VAL], 10.0);
        s = accumulate_pdp(ConsolidationFunction::Minimum, &s, 3.0);
        assert_eq!(s[CDP_VAL], 3.0);
    }

    #[test]
    fn accumulate_last_keeps_the_last_known_value() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Last, &s, 10.0);
        assert_eq!(s[CDP_VAL], 10.0);
        s = accumulate_pdp(ConsolidationFunction::Last, &s, 99.0);
        assert_eq!(s[CDP_VAL], 99.0);
        // Unknown does not overwrite the last known value for LAST?
        // Oracle: LAST accumulates the last PDP regardless; an unknown PDP
        // increments the unknown counter but does not change CDP_VAL.
        s = accumulate_pdp(ConsolidationFunction::Last, &s, f64::NAN);
        assert_eq!(
            s[CDP_VAL], 99.0,
            "unknown PDP does not change LAST accumulator"
        );
        assert_eq!(s[CDP_UNKN_CNT], 1.0);
    }

    #[test]
    fn accumulate_max_with_unknown_keeps_previous_max() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Maximum, &s, 10.0);
        s = accumulate_pdp(ConsolidationFunction::Maximum, &s, f64::NAN);
        assert_eq!(s[CDP_VAL], 10.0, "unknown does not lower the max");
        assert_eq!(s[CDP_UNKN_CNT], 1.0);
    }

    #[test]
    fn accumulate_min_with_unknown_keeps_previous_min() {
        let mut s = fresh_scratch();
        s = accumulate_pdp(ConsolidationFunction::Minimum, &s, 10.0);
        s = accumulate_pdp(ConsolidationFunction::Minimum, &s, f64::NAN);
        assert_eq!(s[CDP_VAL], 10.0, "unknown does not raise the min");
        assert_eq!(s[CDP_UNKN_CNT], 1.0);
    }

    #[test]
    fn accumulate_handles_nan_scratch_val_defensively() {
        // If scratch[CDP_VAL] is NaN (initial state) and CF is AVERAGE,
        // treat base as 0.
        let mut s = [0.0; SCRATCH_LEN];
        s[CDP_VAL] = f64::NAN;
        s = accumulate_pdp(ConsolidationFunction::Average, &s, 5.0);
        assert_eq!(s[CDP_VAL], 5.0);
    }

    #[test]
    fn accumulate_saturates_counters_on_overflow() {
        let mut s = fresh_scratch();
        s[CDP_PDP_CNT] = u64::MAX as f64;
        s[CDP_UNKN_CNT] = u64::MAX as f64;
        s = accumulate_pdp(ConsolidationFunction::Average, &s, f64::NAN);
        assert_eq!(s[CDP_PDP_CNT], u64::MAX as f64, "saturating_add on pdp_cnt");
        assert_eq!(
            s[CDP_UNKN_CNT],
            u64::MAX as f64,
            "saturating_add on unkn_cnt"
        );
    }

    #[test]
    fn accumulate_handles_negative_scratch_counters() {
        // Defensive: negative counters clamp to 0 via .max(0.0) when
        // incremented. A known PDP does not touch the unknown counter.
        let mut s = fresh_scratch();
        s[CDP_PDP_CNT] = -5.0;
        s[CDP_UNKN_CNT] = -3.0;
        s = accumulate_pdp(ConsolidationFunction::Average, &s, 7.0);
        assert_eq!(s[CDP_PDP_CNT], 1.0, "pdp_cnt clamps to 0 then +1");
        assert_eq!(s[CDP_UNKN_CNT], -3.0, "known PDP leaves unkn_cnt untouched");
        assert_eq!(s[CDP_VAL], 7.0);
        // An unknown PDP clamps the unkn counter.
        s = accumulate_pdp(ConsolidationFunction::Average, &s, f64::NAN);
        assert_eq!(s[CDP_UNKN_CNT], 1.0, "unkn_cnt clamps to 0 then +1");
    }

    // --- consolidate ---

    #[test]
    fn consolidate_average_divides_by_known_count() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 30.0; // sum of 10 + 20
        s[CDP_UNKN_CNT] = 0.0;
        s[CDP_PDP_CNT] = 2.0;
        let cdp = consolidate(ConsolidationFunction::Average, &s, 2, 0.5);
        assert_eq!(cdp, 15.0);
    }

    #[test]
    fn consolidate_average_with_unknowns_divides_by_known_only() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 30.0; // sum of known PDPs
        s[CDP_UNKN_CNT] = 2.0; // 2 unknown out of 4
        s[CDP_PDP_CNT] = 4.0;
        // xff = 0.5: unkn/total = 2/4 = 0.5, NOT > 0.5 → known
        // AVERAGE = 30 / (4 - 2) = 15
        let cdp = consolidate(ConsolidationFunction::Average, &s, 4, 0.5);
        assert_eq!(cdp, 15.0);
    }

    #[test]
    fn consolidate_xff_exceeded_returns_nan() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 30.0;
        s[CDP_UNKN_CNT] = 3.0; // 3 unknown out of 4
        s[CDP_PDP_CNT] = 4.0;
        // unkn/total = 3/4 = 0.75 > xff 0.5 → NaN
        let cdp = consolidate(ConsolidationFunction::Average, &s, 4, 0.5);
        assert!(cdp.is_nan());
    }

    #[test]
    fn consolidate_xff_at_boundary_is_known() {
        // unkn/total == xff exactly → NOT > xff → known (strict >).
        let mut s = fresh_scratch();
        s[CDP_VAL] = 10.0;
        s[CDP_UNKN_CNT] = 1.0;
        s[CDP_PDP_CNT] = 2.0;
        // 1/2 = 0.5, xff = 0.5 → 0.5 > 0.5 is false → known
        let cdp = consolidate(ConsolidationFunction::Average, &s, 2, 0.5);
        assert_eq!(cdp, 10.0); // 10 / (2-1) = 10
    }

    #[test]
    fn consolidate_max_returns_accumulated_max() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 42.0;
        s[CDP_UNKN_CNT] = 0.0;
        s[CDP_PDP_CNT] = 3.0;
        let cdp = consolidate(ConsolidationFunction::Maximum, &s, 3, 0.5);
        assert_eq!(cdp, 42.0);
    }

    #[test]
    fn consolidate_min_returns_accumulated_min() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 3.0;
        s[CDP_UNKN_CNT] = 0.0;
        s[CDP_PDP_CNT] = 3.0;
        let cdp = consolidate(ConsolidationFunction::Minimum, &s, 3, 0.5);
        assert_eq!(cdp, 3.0);
    }

    #[test]
    fn consolidate_last_returns_accumulated_last() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 99.0;
        s[CDP_UNKN_CNT] = 0.0;
        s[CDP_PDP_CNT] = 3.0;
        let cdp = consolidate(ConsolidationFunction::Last, &s, 3, 0.5);
        assert_eq!(cdp, 99.0);
    }

    #[test]
    fn consolidate_average_with_all_unknown_returns_nan() {
        // xff = 1.0 is not allowed (xff < 1), but if all PDPs are unknown
        // and xff is high enough, known = 0 → division by zero → NaN.
        let mut s = fresh_scratch();
        s[CDP_VAL] = 0.0;
        s[CDP_UNKN_CNT] = 4.0;
        s[CDP_PDP_CNT] = 4.0;
        // unkn/total = 1.0 > xff 0.9 → NaN (xff check fires first)
        let cdp = consolidate(ConsolidationFunction::Average, &s, 4, 0.9);
        assert!(cdp.is_nan());
    }

    #[test]
    fn consolidate_average_known_zero_returns_nan() {
        // Defensive: if known == 0 but xff check passed (shouldn't happen
        // with valid xff < 1, but guards division by zero).
        let mut s = fresh_scratch();
        s[CDP_VAL] = 0.0;
        s[CDP_UNKN_CNT] = 0.0;
        s[CDP_PDP_CNT] = 0.0; // degenerate
        let cdp = consolidate(ConsolidationFunction::Average, &s, 0, 0.0);
        assert!(cdp.is_nan());
    }

    #[test]
    fn consolidate_uses_actual_count_when_smaller_than_pdp_cnt() {
        // Defensive: denom = max(total, 1) for the xff ratio.
        let mut s = fresh_scratch();
        s[CDP_VAL] = 10.0;
        s[CDP_UNKN_CNT] = 0.0;
        s[CDP_PDP_CNT] = 1.0;
        let cdp = consolidate(ConsolidationFunction::Average, &s, 5, 0.5);
        // unkn/denom = 0/1 = 0, not > 0.5 → known; AVERAGE = 10 / (5-0) = 2
        assert_eq!(cdp, 2.0);
    }

    #[test]
    fn consolidate_handles_negative_counters_defensively() {
        let mut s = fresh_scratch();
        s[CDP_VAL] = 10.0;
        s[CDP_UNKN_CNT] = -1.0; // clamps to 0
        s[CDP_PDP_CNT] = -1.0; // clamps to 0, denom = max(0,1) = 1
        let cdp = consolidate(ConsolidationFunction::Maximum, &s, 3, 0.5);
        assert_eq!(cdp, 10.0);
    }

    // --- push_pdps ---

    #[test]
    fn push_one_pdp_into_pdp_cnt_1_rra_writes_immediately() {
        let r = rra(ConsolidationFunction::Average, 1, 10, 0.5);
        let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 1);
        assert_eq!(res.written, vec![42.0]);
        assert_eq!(res.cur_row, 1);
        // Scratch is reset after consolidation.
        assert!(res.scratch[CDP_VAL].is_nan());
        assert_eq!(res.scratch[CDP_PDP_CNT], 0.0);
    }

    #[test]
    fn push_pdp_cnt_3_accumulates_then_consolidates() {
        let r = rra(ConsolidationFunction::Average, 3, 10, 0.5);
        let s0 = fresh_scratch();
        // Push 2 PDPs: no consolidation yet.
        let res = push_pdps(&r, &s0, 0, 10.0, 2);
        assert!(res.written.is_empty());
        assert_eq!(res.cur_row, 0);
        assert_eq!(res.scratch[CDP_PDP_CNT], 2.0);
        assert_eq!(res.scratch[CDP_VAL], 20.0);
        // Push 1 more PDP: consolidation fires.
        let res2 = push_pdps(&r, &res.scratch, res.cur_row, 20.0, 1);
        assert_eq!(res2.written, vec![(20.0 + 20.0) / 3.0]); // (10+10+20)/3
        assert_eq!(res2.cur_row, 1);
    }

    #[test]
    fn push_multiple_steps_at_once_consolidates_multiple_cdps() {
        // pdp_cnt = 2, push 5 steps of value 10 → 2 CDPs written (steps 2 and 4),
        // 1 PDP remaining in scratch.
        let r = rra(ConsolidationFunction::Average, 2, 10, 0.5);
        let res = push_pdps(&r, &fresh_scratch(), 0, 10.0, 5);
        assert_eq!(res.written, vec![10.0, 10.0]);
        assert_eq!(res.cur_row, 2);
        assert_eq!(res.scratch[CDP_PDP_CNT], 1.0, "1 PDP left over");
        assert_eq!(res.scratch[CDP_VAL], 10.0);
    }

    #[test]
    fn push_wraps_around_the_ring() {
        // row_cnt = 3, cur_row = 2, push 2 PDPs with pdp_cnt = 1 →
        // writes at row 2, then row 0 (wrap).
        let r = rra(ConsolidationFunction::Last, 1, 3, 0.5);
        let res = push_pdps(&r, &fresh_scratch(), 2, 42.0, 2);
        assert_eq!(res.written, vec![42.0, 42.0]);
        assert_eq!(res.cur_row, 1, "2 → 0 (wrap) → 1");
    }

    #[test]
    fn push_zero_steps_is_a_noop() {
        let r = rra(ConsolidationFunction::Average, 1, 10, 0.5);
        let s = fresh_scratch();
        let res = push_pdps(&r, &s, 5, 42.0, 0);
        assert!(res.written.is_empty());
        assert_eq!(res.cur_row, 5);
        // NaN != NaN, so compare bit patterns for CDP_VAL.
        assert_eq!(res.scratch[CDP_VAL].to_bits(), s[CDP_VAL].to_bits());
        assert_eq!(res.scratch[CDP_UNKN_CNT..], s[CDP_UNKN_CNT..]);
    }

    #[test]
    fn push_zero_steps_preserves_a_known_scratch_val() {
        // Covers the false branches of the is_nan() checks above: with a
        // non-NaN CDP_VAL in the input scratch, zero steps must leave it
        // unchanged (and non-NaN).
        let r = rra(ConsolidationFunction::Average, 1, 10, 0.5);
        let mut s = fresh_scratch();
        s[CDP_VAL] = 42.0;
        s[CDP_PDP_CNT] = 1.0;
        let res = push_pdps(&r, &s, 3, 99.0, 0);
        assert!(res.written.is_empty());
        assert_eq!(res.cur_row, 3);
        assert!(!res.scratch[CDP_VAL].is_nan());
        assert_eq!(res.scratch[CDP_VAL], 42.0, "scratch unchanged with 0 steps");
        assert_eq!(res.scratch[CDP_PDP_CNT], 1.0);
    }

    #[test]
    fn push_unknown_pdp_with_xff_exceeded_writes_nan() {
        // pdp_cnt = 2, xff = 0.5: push 1 known + 1 unknown → unkn/total = 1/2 = 0.5,
        // NOT > 0.5 → known. Push 2 unknowns → 2/2 = 1.0 > 0.5 → NaN.
        let r = rra(ConsolidationFunction::Average, 2, 10, 0.5);
        let res = push_pdps(&r, &fresh_scratch(), 0, f64::NAN, 2);
        assert_eq!(res.written.len(), 1);
        assert!(res.written[0].is_nan(), "all-unknown CDP must be NaN");
    }

    #[test]
    fn push_mixed_known_unknown_within_xff_consolidates_known() {
        // pdp_cnt = 4, xff = 0.5: 1 unknown + 3 known → unkn/total = 1/4 = 0.25 ≤ 0.5
        // → AVERAGE = sum / (4-1) = 60/3 = 20
        let r = rra(ConsolidationFunction::Average, 4, 10, 0.5);
        let s0 = fresh_scratch();
        let res = push_pdps(&r, &s0, 0, f64::NAN, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 20.0, 3);
        assert_eq!(res.written, vec![20.0]);
    }

    #[test]
    fn push_max_cf_consolidates_max_of_pdps() {
        let r = rra(ConsolidationFunction::Maximum, 3, 10, 0.5);
        let s0 = fresh_scratch();
        let res = push_pdps(&r, &s0, 0, 10.0, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 42.0, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 5.0, 1);
        assert_eq!(res.written, vec![42.0]);
    }

    #[test]
    fn push_min_cf_consolidates_min_of_pdps() {
        let r = rra(ConsolidationFunction::Minimum, 3, 10, 0.5);
        let s0 = fresh_scratch();
        let res = push_pdps(&r, &s0, 0, 10.0, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 42.0, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 5.0, 1);
        assert_eq!(res.written, vec![5.0]);
    }

    #[test]
    fn push_last_cf_consolidates_last_pdp() {
        let r = rra(ConsolidationFunction::Last, 3, 10, 0.5);
        let s0 = fresh_scratch();
        let res = push_pdps(&r, &s0, 0, 10.0, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 42.0, 1);
        let res = push_pdps(&r, &res.scratch, res.cur_row, 99.0, 1);
        assert_eq!(res.written, vec![99.0]);
    }

    #[test]
    fn push_exactly_at_ring_boundary_wraps_to_zero() {
        // row_cnt = 5, cur_row = 4, pdp_cnt = 1, push 1 → writes at 4, cur_row = 0.
        let r = rra(ConsolidationFunction::Average, 1, 5, 0.5);
        let res = push_pdps(&r, &fresh_scratch(), 4, 42.0, 1);
        assert_eq!(res.written, vec![42.0]);
        assert_eq!(res.cur_row, 0, "must wrap to 0 after the last row");
    }

    #[test]
    fn push_time_jump_creates_unknown_intermediate_pdps() {
        // Simulate a time jump: steps_elapsed = 5, pdp_cnt = 2.
        // The PDP value is NaN (heartbeat exceeded or no data) for all steps.
        // 5 steps → 2 CDPs written (both NaN if xff exceeded), 1 PDP left.
        let r = rra(ConsolidationFunction::Average, 2, 10, 0.5);
        let res = push_pdps(&r, &fresh_scratch(), 0, f64::NAN, 5);
        assert_eq!(res.written.len(), 2);
        assert!(res.written[0].is_nan());
        assert!(res.written[1].is_nan());
        assert_eq!(res.cur_row, 2);
        assert_eq!(res.scratch[CDP_PDP_CNT], 1.0);
    }

    #[test]
    fn reset_scratch_returns_nan_val_and_zero_counters() {
        let s = reset_scratch();
        assert!(s[CDP_VAL].is_nan());
        assert_eq!(s[CDP_UNKN_CNT], 0.0);
        assert_eq!(s[CDP_PDP_CNT], 0.0);
        assert_eq!(&s[3..], &[0.0; SCRATCH_LEN - 3]);
    }
}
