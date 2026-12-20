//! Round Robin Archive (RRA) consolidation logic (P44), matching the
//! rrdtool 1.11.0 oracle (`update_all_cdp_prep`, `update_cdp`,
//! `initialize_cdp_val`, `initialize_carry_over`,
//! `calculate_cdp_val`, `reset_cdp`, `write_to_rras` in `rrd_update.c`).
//!
//! `cdp_prep` scratch layout (rrdtool 1.11.0 `cdp_par_en`):
//! - `scratch[CDP_VAL = 0]` = accumulated CDP value (`u_val`, double);
//! - `scratch[CDP_UNKN_PDP_CNT = 1]` = unknown PDP count (`u_cnt`, native
//!   unsigned long — encoded as integer bits on disk);
//! - `scratch[CDP_PRIMARY_VAL = 8]` = first CDP value of a bulk update;
//! - `scratch[CDP_SECONDARY_VAL = 9]` = fill-in value for the remaining rows
//!   of a bulk update.
//!
//! `cdp_prep` entries are stored **RRA-major** in the file:
//! `cdp_idx = rra_idx * ds_cnt + ds_idx`.
//!
//! Per update, each RRA writes `rra_step_cnt` rows (capped at `row_cnt`):
//! `cur_row` advances first (`(cur_row + 1) % row_cnt`), the first row gets
//! `CDP_primary_val`, the remaining rows get `CDP_secondary_val`.

use crate::api::ConsolidationFunction;
use crate::format::{CDP_PRIMARY_VAL, CDP_SECONDARY_VAL, CDP_UNKN_PDP_CNT, CDP_VAL};
use crate::reader::SCRATCH_LEN;

// P64 A16/CA-3: `CDP_VAL_IDX`/`CDP_UNKN_CNT` were only re-exports for
// integration tests; the internal code uses the `format::` constants
// directly. `CDP_PRIMARY`/`CDP_SECONDARY` stay (used in this module).
/// Index of the bulk-update primary value in `cdp_prep.scratch`.
pub const CDP_PRIMARY: usize = CDP_PRIMARY_VAL;
/// Index of the bulk-update secondary (fill-in) value in `cdp_prep.scratch`.
pub const CDP_SECONDARY: usize = CDP_SECONDARY_VAL;

/// `IFDNAN(x, d)`: `d` when `x` is NaN, else `x` (oracle macro).
fn ifdnan(x: f64, d: f64) -> f64 {
    if x.is_nan() {
        d
    } else {
        x
    }
}

/// `start_pdp_offset` of the oracle: number of PDPs still needed to complete
/// the current CDP (`pdp_cnt - proc_pdp_cnt % pdp_cnt`).
pub fn start_pdp_offset(pdp_cnt: u64, proc_pdp_cnt: u64) -> u64 {
    pdp_cnt - proc_pdp_cnt % pdp_cnt
}

/// `rra_step_cnt` of the oracle: how many rows of this RRA the update writes
/// (capped at `row_cnt`).
pub fn rra_step_cnt(row_cnt: u64, pdp_cnt: u64, elapsed_pdp_st: u64, start_pdp_offset: u64) -> u64 {
    if start_pdp_offset <= elapsed_pdp_st {
        ((elapsed_pdp_st - start_pdp_offset) / pdp_cnt + 1).min(row_cnt)
    } else {
        0
    }
}

/// `initialize_cdp_val` of the oracle: the primary value of the first CDP
/// written by this update.
fn initialize_cdp_val(
    scratch: &[f64; SCRATCH_LEN],
    cf: ConsolidationFunction,
    pdp_temp: f64,
    start_pdp_offset: u64,
    pdp_cnt: u64,
) -> f64 {
    // Invariant (CODING_STANDARDS.md (guards policy)): CDP_unkn_pdp_cnt is a u_cnt slot
    // (>= 0 by construction, see read_unival_cnt); the saturating
    // `f64 as u64` cast makes the former `.max(0.0)` clamp redundant.
    let unkn = if scratch[CDP_UNKN_PDP_CNT].is_nan() {
        0
    } else {
        scratch[CDP_UNKN_PDP_CNT] as u64
    };
    match cf {
        ConsolidationFunction::Average => {
            let cum = ifdnan(scratch[CDP_VAL], 0.0);
            let cur = ifdnan(pdp_temp, 0.0);
            // C unsigned arithmetic: pdp_cnt - unkn wraps when unkn > pdp_cnt.
            let denom = pdp_cnt.wrapping_sub(unkn);
            (cum + cur * start_pdp_offset as f64) / denom as f64
        }
        ConsolidationFunction::Maximum => {
            let cum = ifdnan(scratch[CDP_VAL], f64::NEG_INFINITY);
            let cur = ifdnan(pdp_temp, f64::NEG_INFINITY);
            if cur > cum {
                cur
            } else {
                cum
            }
        }
        ConsolidationFunction::Minimum => {
            let cum = ifdnan(scratch[CDP_VAL], f64::INFINITY);
            let cur = ifdnan(pdp_temp, f64::INFINITY);
            if cur < cum {
                cur
            } else {
                cum
            }
        }
        ConsolidationFunction::Last => pdp_temp,
    }
}

/// `initialize_carry_over` of the oracle: the new `CDP_val` after the update.
fn initialize_carry_over(
    pdp_temp: f64,
    cf: ConsolidationFunction,
    elapsed_pdp_st: u64,
    start_pdp_offset: u64,
    pdp_cnt: u64,
) -> f64 {
    let pdp_into_cdp_cnt = (elapsed_pdp_st - start_pdp_offset) % pdp_cnt;
    if pdp_into_cdp_cnt == 0 || pdp_temp.is_nan() {
        match cf {
            ConsolidationFunction::Maximum => f64::NEG_INFINITY,
            ConsolidationFunction::Minimum => f64::INFINITY,
            ConsolidationFunction::Average => 0.0,
            ConsolidationFunction::Last => f64::NAN,
        }
    } else {
        match cf {
            ConsolidationFunction::Average => pdp_temp * pdp_into_cdp_cnt as f64,
            _ => pdp_temp,
        }
    }
}

/// `calculate_cdp_val` of the oracle: accumulates `pdp_temp` into `cdp_val`
/// when no row is written by this update (`rra_step_cnt == 0`).
fn calculate_cdp_val(
    cdp_val: f64,
    pdp_temp: f64,
    elapsed_pdp_st: u64,
    cf: ConsolidationFunction,
) -> f64 {
    if cdp_val.is_nan() {
        let mut v = pdp_temp;
        if cf == ConsolidationFunction::Average {
            v *= elapsed_pdp_st as f64;
        }
        return v;
    }
    match cf {
        ConsolidationFunction::Average => cdp_val + pdp_temp * elapsed_pdp_st as f64,
        ConsolidationFunction::Minimum => {
            if pdp_temp < cdp_val {
                pdp_temp
            } else {
                cdp_val
            }
        }
        ConsolidationFunction::Maximum => {
            if pdp_temp > cdp_val {
                pdp_temp
            } else {
                cdp_val
            }
        }
        ConsolidationFunction::Last => pdp_temp,
    }
}

/// `update_cdp` of the oracle: updates one `cdp_prep.scratch` for an update
/// that crossed `elapsed_pdp_st` steps and writes `rra_step_cnt` rows.
///
/// Only called for RRAs with `pdp_cnt > 1` (for `pdp_cnt == 1` the oracle
/// uses `reset_cdp` / `update_aberrant_cdps`, see [`set_bulk_values`]).
/// Reads the `CDP_unkn_pdp_cnt` union member as an unsigned count
/// (NaN encodes 0). Invariant (CODING_STANDARDS.md (guards policy)): the slot is
/// decoded as `unsigned long as f64` (always >= 0, whatever the file bits)
/// and only assigned non-negative values; the saturating `f64 as u64` cast
/// maps any stray negative to 0, so no explicit clamp is needed.
fn unkn_of(s: &[f64; SCRATCH_LEN]) -> u64 {
    if s[CDP_UNKN_PDP_CNT].is_nan() {
        0
    } else {
        s[CDP_UNKN_PDP_CNT] as u64
    }
}

#[allow(clippy::too_many_arguments)]
pub fn update_cdp(
    scratch: &[f64; SCRATCH_LEN],
    cf: ConsolidationFunction,
    pdp_temp: f64,
    rra_step_cnt: u64,
    elapsed_pdp_st: u64,
    start_pdp_offset: u64,
    pdp_cnt: u64,
    xff: f64,
) -> [f64; SCRATCH_LEN] {
    let mut s = *scratch;
    if rra_step_cnt > 0 {
        if pdp_temp.is_nan() {
            s[CDP_UNKN_PDP_CNT] = unkn_of(&s).saturating_add(start_pdp_offset) as f64;
            s[CDP_SECONDARY] = f64::NAN;
        } else {
            s[CDP_SECONDARY] = pdp_temp;
        }
        if (unkn_of(&s) as f64) > pdp_cnt as f64 * xff {
            s[CDP_PRIMARY] = f64::NAN;
        } else {
            s[CDP_PRIMARY] = initialize_cdp_val(&s, cf, pdp_temp, start_pdp_offset, pdp_cnt);
        }
        s[CDP_VAL] = initialize_carry_over(pdp_temp, cf, elapsed_pdp_st, start_pdp_offset, pdp_cnt);
        s[CDP_UNKN_PDP_CNT] = if pdp_temp.is_nan() {
            ((elapsed_pdp_st - start_pdp_offset) % pdp_cnt) as f64
        } else {
            0.0
        };
    } else if pdp_temp.is_nan() {
        s[CDP_UNKN_PDP_CNT] = unkn_of(&s).saturating_add(elapsed_pdp_st) as f64;
    } else {
        s[CDP_VAL] = calculate_cdp_val(s[CDP_VAL], pdp_temp, elapsed_pdp_st, cf);
    }
    s
}

/// Sets the bulk-write values (`CDP_primary_val` / `CDP_secondary_val`) for
/// an RRA with `pdp_cnt == 1`, mirroring the oracle's `reset_cdp` (when
/// `elapsed_pdp_st > 2`) and `update_aberrant_cdps` (when `elapsed_pdp_st`
/// is 1 or 2): for the four supported CFs, `primary = pdp_temp`, and
/// `secondary = pdp_temp` as well when `elapsed_pdp_st == 2` (and on the
/// `reset_cdp` path `> 2`); at `elapsed_pdp_st == 1` the secondary is left
/// untouched.
pub fn set_bulk_values(scratch: &mut [f64; SCRATCH_LEN], pdp_temp: f64, elapsed_pdp_st: u64) {
    if elapsed_pdp_st > 2 {
        // reset_cdp (AVERAGE and the other supported CFs): both = pdp_temp.
        scratch[CDP_PRIMARY] = pdp_temp;
        scratch[CDP_SECONDARY] = pdp_temp;
    } else {
        // update_aberrant_cdps: j = elapsed_pdp_st down to 1, j < 3.
        scratch[CDP_PRIMARY] = pdp_temp;
        if elapsed_pdp_st == 2 {
            scratch[CDP_SECONDARY] = pdp_temp;
        }
    }
}

/// The value written to ring row `k` (0-based) of a bulk update: primary for
/// the first row, secondary for the rest (oracle `write_to_rras`).
pub fn bulk_row_value(scratch: &[f64; SCRATCH_LEN], k: u64) -> f64 {
    if k == 0 {
        scratch[CDP_PRIMARY]
    } else {
        scratch[CDP_SECONDARY]
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fresh_scratch() -> [f64; SCRATCH_LEN] {
        let mut s = [0.0; SCRATCH_LEN];
        s[CDP_VAL] = f64::NAN;
        s
    }

    // --- start_pdp_offset / rra_step_cnt ---

    #[test]
    fn start_pdp_offset_wraps_at_pdp_cnt() {
        assert_eq!(start_pdp_offset(6, 100), 6 - 100 % 6); // 6 - 4 = 2
        assert_eq!(start_pdp_offset(6, 102), 6); // 102 % 6 == 0 → 6
        assert_eq!(start_pdp_offset(1, 12345), 1);
    }

    #[test]
    fn rra_step_cnt_counts_rows_capped_at_row_cnt() {
        // pdp_cnt = 1: start_pdp_offset = 1, elapsed = 3 → (3-1)/1+1 = 3 rows.
        assert_eq!(rra_step_cnt(10, 1, 3, 1), 3);
        // Capped at row_cnt.
        assert_eq!(rra_step_cnt(2, 1, 5, 1), 2);
        // pdp_cnt = 6, proc_pdp_cnt % 6 = 4 → start = 2; elapsed = 8 → (8-2)/6+1 = 2.
        assert_eq!(rra_step_cnt(100, 6, 8, 2), 2);
        // start_pdp_offset > elapsed → 0 rows.
        assert_eq!(rra_step_cnt(100, 6, 1, 2), 0);
    }

    // --- update_cdp, rra_step_cnt > 0 branch ---

    #[test]
    fn update_cdp_average_primary_uses_start_pdp_offset() {
        // pdp_cnt = 6, start_pdp_offset = 2, pdp_temp = 30, unkn = 0, cdp_val = NaN.
        // primary = (0 + 30*2) / (6 - 0) = 10.
        let s = update_cdp(
            &fresh_scratch(),
            ConsolidationFunction::Average,
            30.0,
            1,
            2,
            2,
            6,
            0.5,
        );
        assert_eq!(s[CDP_PRIMARY], 10.0);
        assert_eq!(s[CDP_SECONDARY], 30.0);
        // carry over: pdp_into_cdp_cnt = (2-2) % 6 = 0 → AVERAGE → 0.
        assert_eq!(s[CDP_VAL], 0.0);
        assert_eq!(s[CDP_UNKN_PDP_CNT], 0.0);
    }

    #[test]
    fn update_cdp_unkn_over_xff_makes_primary_nan() {
        // unkn = 4 > pdp_cnt * xff = 6 * 0.5 = 3 → primary = NaN.
        let mut scratch = fresh_scratch();
        scratch[CDP_UNKN_PDP_CNT] = 4.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Average,
            30.0,
            1,
            2,
            2,
            6,
            0.5,
        );
        assert!(s[CDP_PRIMARY].is_nan());
    }

    #[test]
    fn update_cdp_nan_unkn_pdp_cnt_counts_as_zero() {
        // NaN u_cnt encodes 0: unkn_of and initialize_cdp_val both take the
        // NaN arm. pdp_cnt = 6, xff = 0.5 → 0 > 3 false → primary computed.
        let mut scratch = fresh_scratch();
        scratch[CDP_UNKN_PDP_CNT] = f64::NAN;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Average,
            30.0,
            1,
            3,
            2,
            6,
            0.5,
        );
        // primary = (0 + 30*2) / (6 - 0) = 10.
        assert_eq!(s[CDP_PRIMARY], 10.0);
        assert_eq!(s[CDP_UNKN_PDP_CNT], 0.0, "known pdp_temp resets unkn");
    }

    #[test]
    fn update_cdp_nan_pdp_temp_counts_unknowns() {
        let mut scratch = fresh_scratch();
        scratch[CDP_UNKN_PDP_CNT] = 1.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Average,
            f64::NAN,
            1,
            3,
            2,
            6,
            0.5,
        );
        // unkn += start_pdp_offset → 1 + 2 = 3; then reset to (3-2)%6 = 1.
        assert_eq!(s[CDP_UNKN_PDP_CNT], 1.0);
        assert!(s[CDP_SECONDARY].is_nan());
        // unkn (3) > 6*0.5=3? No (strict >) → primary computed: (0 + 0*2)/(6-3) = 0.
        assert_eq!(s[CDP_PRIMARY], 0.0);
        // carry over: pdp_temp NaN → AVERAGE → 0.
        assert_eq!(s[CDP_VAL], 0.0);
    }

    #[test]
    fn update_cdp_max_min_last_primary() {
        let mut scratch = fresh_scratch();
        scratch[CDP_VAL] = 10.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Maximum,
            42.0,
            1,
            1,
            1,
            1,
            0.5,
        );
        assert_eq!(s[CDP_PRIMARY], 42.0);
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Minimum,
            42.0,
            1,
            1,
            1,
            1,
            0.5,
        );
        assert_eq!(s[CDP_PRIMARY], 10.0);
        let s = update_cdp(&scratch, ConsolidationFunction::Last, 42.0, 1, 1, 1, 1, 0.5);
        assert_eq!(s[CDP_PRIMARY], 42.0);
    }

    #[test]
    fn update_cdp_min_takes_pdp_temp_when_lower_than_cdp_val() {
        // MIN: cur (pdp_temp) < cum (cdp_val) -> the new value becomes the minimum.
        let mut scratch = fresh_scratch();
        scratch[CDP_VAL] = 10.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Minimum,
            5.0,
            1,
            1,
            1,
            1,
            0.5,
        );
        assert_eq!(s[CDP_PRIMARY], 5.0);
    }

    #[test]
    fn update_cdp_carry_over_average_multiplies() {
        // pdp_cnt = 6, start = 2, elapsed = 5 → pdp_into_cdp_cnt = (5-2)%6 = 3.
        // carry over = pdp_temp * 3.
        let s = update_cdp(
            &fresh_scratch(),
            ConsolidationFunction::Average,
            10.0,
            1,
            5,
            2,
            6,
            0.5,
        );
        assert_eq!(s[CDP_VAL], 30.0);
    }

    // --- update_cdp, rra_step_cnt == 0 branch ---

    #[test]
    fn update_cdp_no_write_accumulates_average() {
        // cdp_val = 12, pdp_temp = 5, elapsed = 3 → 12 + 5*3 = 27.
        let mut scratch = fresh_scratch();
        scratch[CDP_VAL] = 12.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Average,
            5.0,
            0,
            3,
            6,
            6,
            0.5,
        );
        assert_eq!(s[CDP_VAL], 27.0);
    }

    #[test]
    fn update_cdp_no_write_nan_cdp_val_initializes_with_elapsed() {
        let s = update_cdp(
            &fresh_scratch(),
            ConsolidationFunction::Average,
            5.0,
            0,
            3,
            6,
            6,
            0.5,
        );
        assert_eq!(s[CDP_VAL], 15.0); // NaN cdp_val → pdp_temp * elapsed
    }

    #[test]
    fn update_cdp_no_write_unknown_adds_to_unkn() {
        let mut scratch = fresh_scratch();
        scratch[CDP_UNKN_PDP_CNT] = 2.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Average,
            f64::NAN,
            0,
            4,
            6,
            6,
            0.5,
        );
        assert_eq!(s[CDP_UNKN_PDP_CNT], 6.0);
    }

    #[test]
    fn update_cdp_no_write_max_min_last() {
        let mut scratch = fresh_scratch();
        scratch[CDP_VAL] = 10.0;
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Maximum,
            42.0,
            0,
            1,
            1,
            1,
            0.5,
        );
        assert_eq!(s[CDP_VAL], 42.0);
        let s = update_cdp(
            &scratch,
            ConsolidationFunction::Minimum,
            42.0,
            0,
            1,
            1,
            1,
            0.5,
        );
        assert_eq!(s[CDP_VAL], 10.0);
        let s = update_cdp(&scratch, ConsolidationFunction::Last, 42.0, 0, 1, 1, 1, 0.5);
        assert_eq!(s[CDP_VAL], 42.0);
    }

    // --- set_bulk_values / bulk_row_value ---

    #[test]
    fn set_bulk_values_elapsed_1_sets_primary_only() {
        let mut s = fresh_scratch();
        set_bulk_values(&mut s, 42.0, 1);
        assert_eq!(s[CDP_PRIMARY], 42.0);
        assert_eq!(s[CDP_SECONDARY], 0.0); // untouched
    }

    #[test]
    fn set_bulk_values_elapsed_2_sets_both() {
        let mut s = fresh_scratch();
        set_bulk_values(&mut s, 42.0, 2);
        assert_eq!(s[CDP_PRIMARY], 42.0);
        assert_eq!(s[CDP_SECONDARY], 42.0);
    }

    #[test]
    fn set_bulk_values_elapsed_over_2_sets_both() {
        let mut s = fresh_scratch();
        set_bulk_values(&mut s, f64::NAN, 5);
        assert!(s[CDP_PRIMARY].is_nan());
        assert!(s[CDP_SECONDARY].is_nan());
    }

    #[test]
    fn bulk_row_value_first_row_primary_rest_secondary() {
        let mut s = fresh_scratch();
        s[CDP_PRIMARY] = 1.0;
        s[CDP_SECONDARY] = 2.0;
        assert_eq!(bulk_row_value(&s, 0), 1.0);
        assert_eq!(bulk_row_value(&s, 1), 2.0);
        assert_eq!(bulk_row_value(&s, 7), 2.0);
    }
}
