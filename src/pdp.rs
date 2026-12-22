//! Primary Data Point (PDP) computation (P42), matching the rrdtool 1.11.0
//! oracle (`update_pdp_prep`, `process_pdp_st`, `simple_update` in
//! `rrd_update.c`).
//!
//! The oracle model, verified against the installed oracle (RRDtool 1.11.0):
//! - `pdp_new = rate * interval` where `interval = at - last_up` (seconds).
//!   `GAUGE`: `rate = value`; `ABSOLUTE`: `rate = value / interval`; `DERIVE`:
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

use crate::api::{ComputeExpression, UpdateValue};
use crate::error::Error;
use crate::format::{LAST_DS_LEN, NAN_UNKNOWN, PDP_UNKN_SEC_CNT, PDP_VAL};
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

/// Evaluates one validated COMPUTE RPN program against the same-step PDPs.
pub(crate) fn compute_pdp(
    expression: &[ComputeExpression],
    ds_defs: &[DsDefInfo],
    pdp_values: &[f64],
) -> Result<f64, Error> {
    let mut stack = Vec::with_capacity(expression.len());
    for instruction in expression {
        match instruction {
            ComputeExpression::DataSource(name) => {
                let index = ds_defs
                    .iter()
                    .position(|ds| ds.name == *name)
                    .ok_or_else(|| {
                        Error::InternalInvariant(format!(
                            "missing validated COMPUTE source '{name}'"
                        ))
                    })?;
                let value = pdp_values.get(index).copied().ok_or_else(|| {
                    Error::InternalInvariant(format!("COMPUTE source '{name}' has no PDP yet"))
                })?;
                stack.push(value);
            }
            ComputeExpression::Constant(value) => stack.push(f64::from(*value)),
            ComputeExpression::IsUnknown => {
                let value = stack.last_mut().ok_or_else(compute_stack_underflow)?;
                *value = f64::from(value.is_nan());
            }
            ComputeExpression::Add => {
                let (left, right) = pop_compute_pair(&mut stack)?;
                stack.push(left + right);
            }
            ComputeExpression::Subtract => {
                let (left, right) = pop_compute_pair(&mut stack)?;
                stack.push(left - right);
            }
            ComputeExpression::Multiply => {
                let (left, right) = pop_compute_pair(&mut stack)?;
                stack.push(left * right);
            }
            ComputeExpression::Divide => {
                let (left, right) = pop_compute_pair(&mut stack)?;
                stack.push(left / right);
            }
            ComputeExpression::GreaterThan => {
                let (left, right) = pop_compute_pair(&mut stack)?;
                stack.push(if left.is_nan() || right.is_nan() {
                    f64::NAN
                } else {
                    f64::from(left > right)
                });
            }
            ComputeExpression::If => {
                let otherwise = pop_compute_value(&mut stack)?;
                let then = pop_compute_value(&mut stack)?;
                let condition = pop_compute_value(&mut stack)?;
                stack.push(if condition.is_nan() || condition == 0.0 {
                    otherwise
                } else {
                    then
                });
            }
        }
    }
    stack
        .pop()
        .ok_or_else(|| Error::InternalInvariant("validated COMPUTE program has no result".into()))
}

fn compute_stack_underflow() -> Error {
    Error::InternalInvariant("validated COMPUTE stack underflow".into())
}

fn pop_compute_value(stack: &mut Vec<f64>) -> Result<f64, Error> {
    stack.pop().ok_or_else(compute_stack_underflow)
}

fn pop_compute_pair(stack: &mut Vec<f64>) -> Result<(f64, f64), Error> {
    let right = pop_compute_value(stack)?;
    let left = pop_compute_value(stack)?;
    Ok((left, right))
}

/// Formats a raw submitted value as the shortest round-trip decimal string
/// (no truncation).
pub(crate) fn last_ds_text(v: f64) -> String {
    format!("{v}")
}

/// Formats a raw submitted value as the `last_ds` string (max 29 chars + NUL
/// in the file; we keep the shortest round-trip representation and truncate
/// defensively, like the oracle's `strncpy(..., LAST_DS_LEN - 1)`).
pub(crate) fn format_last_ds(v: f64) -> String {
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

/// 2^32 - 1 as f64, the 32-bit counter wrap adjustment (maximum 32-bit
/// unsigned value). Probed against the RRDtool 1.11.0 oracle; the oracle
/// adds this to a negative difference.
pub(crate) const COUNTER_WRAP_32: f64 = 4294967295.0;

/// 2^64 - 2^32 as f64, the second COUNTER wrap adjustment in RRDtool 1.11.0
/// (`rrd_update.c`): when the difference is still negative after the 32-bit
/// adjustment, the oracle adds `18446744069414584320.0`.
pub(crate) const COUNTER_WRAP_64: f64 = 18446744069414584320.0;

/// COUNTER difference with 32/64-bit wrap-around detection (RRDtool 1.11.0
/// `update_pdp_prep`, COUNTER case).
///
/// The oracle computes `diff = new - last`, then if `diff < 0` adds
/// `2^32 - 1`, and if it is still negative adds `2^64 - 2^32` (total
/// adjustment `2^64 - 1`). There is no NaN reset: a decrease larger than both
/// adjustments leaves a negative difference, which only becomes unknown when
/// a `min` bound rejects the negative rate. The arithmetic is f64 throughout,
/// in the oracle's exact operation order.
pub(crate) fn counter_diff(new: f64, last: f64) -> f64 {
    let mut diff = new - last;
    if diff < 0.0 {
        diff += COUNTER_WRAP_32;
    }
    if diff < 0.0 {
        diff += COUNTER_WRAP_64;
    }
    diff
}

/// DCOUNTER difference (RRDtool 1.11.0 `update_pdp_prep`, DST_DCOUNTER
/// case). A signed counter may count up or down, but changing direction is a
/// reset: when the new value is positive and below the old one, or negative
/// and above the old one, the result is NaN (unknown). Crossing zero and
/// reaching zero are not resets.
pub(crate) fn dcounter_diff(new: f64, old: f64) -> f64 {
    if (new > 0.0 && old > new) || (new < 0.0 && new > old) {
        f64::NAN
    } else {
        new - old
    }
}

/// Result of the oracle's naive `rrd_strtod` parser (RRDtool 1.11.0
/// `rrd_strtod.c`): a converted value and the byte offset where parsing
/// stopped. `None` means no conversion was performed (`num_digits == 0` or
/// the exponent range guard returned early without setting `endptr`).
fn oracle_strtod(s: &str) -> Option<(f64, usize)> {
    const DBL_MIN_EXP: i64 = -1021;
    const DBL_MAX_EXP: i64 = 1024;

    let b = s.as_bytes();
    let mut p = 0;
    while p < b.len() && matches!(b[p], b' ' | b'\t' | b'\n' | 0x0b | 0x0c | b'\r') {
        p += 1;
    }

    let mut negative = false;
    match b.get(p) {
        Some(b'-') => {
            negative = true;
            p += 1;
        }
        Some(b'+') => p += 1,
        _ => {}
    }

    let mut number = 0.0f64;
    let mut exponent: i64 = 0;
    let mut num_digits: usize = 0;
    let mut num_decimals: usize = 0;

    while p < b.len() && b[p].is_ascii_digit() {
        number = number * 10.0 + f64::from(b[p] - b'0');
        p += 1;
        num_digits += 1;
    }

    if p < b.len() && b[p] == b'.' {
        p += 1;
        while p < b.len() && b[p].is_ascii_digit() {
            number = number * 10.0 + f64::from(b[p] - b'0');
            p += 1;
            num_digits += 1;
            num_decimals += 1;
        }
        exponent = exponent.saturating_sub(num_decimals as i64);
    }

    if num_digits == 0 {
        return None;
    }

    if negative {
        number = -number;
    }

    if p < b.len() && (b[p] == b'e' || b[p] == b'E') {
        p += 1;
        let mut exp_negative = false;
        match b.get(p) {
            Some(b'-') => {
                exp_negative = true;
                p += 1;
            }
            Some(b'+') => p += 1,
            _ => {}
        }
        let mut n: i64 = 0;
        while p < b.len() && b[p].is_ascii_digit() {
            n = n.saturating_mul(10).saturating_add(i64::from(b[p] - b'0'));
            p += 1;
        }
        if exp_negative {
            exponent = exponent.saturating_sub(n);
        } else {
            exponent = exponent.saturating_add(n);
        }
    }

    if !(DBL_MIN_EXP..=DBL_MAX_EXP).contains(&exponent) {
        return None;
    }

    let mut p10 = 10.0f64;
    let mut n = exponent.unsigned_abs();
    while n != 0 {
        if n & 1 != 0 {
            if exponent < 0 {
                number /= p10;
            } else {
                number *= p10;
            }
        }
        n >>= 1;
        p10 *= p10;
    }

    Some((number, p))
}

/// Oracle `parse_special` (RRDtool 1.11.0 `rrd_strtod.c`): case-insensitive
/// prefix matches for non-finite tokens, tried only when `rrd_strtod` did
/// not convert any digits. Returns the same NaN/infinity signs as the oracle.
fn parse_special(s: &str) -> Option<f64> {
    let b = s.as_bytes();
    let starts =
        |prefix: &[u8]| b.len() >= prefix.len() && b[..prefix.len()].eq_ignore_ascii_case(prefix);
    if starts(b"-nan") {
        Some(NAN_UNKNOWN)
    } else if starts(b"nan") {
        Some(f64::NAN)
    } else if starts(b"inf") {
        Some(f64::INFINITY)
    } else if starts(b"-inf") {
        Some(f64::NEG_INFINITY)
    } else {
        None
    }
}

/// Reproduces `rrd_strtodbl(...) == 2`: the whole string must be consumed by
/// the naive `rrd_strtod` parser, or match a special token when no digits
/// were converted. Returns `None` on the oracle's conversion error paths.
fn parse_oracle_double(s: &str) -> Option<f64> {
    match oracle_strtod(s) {
        Some((value, end)) if end == s.len() => Some(value),
        Some(_) => None,
        None => parse_special(s),
    }
}

/// Parses the submitted and previous DCOUNTER readings like the oracle
/// `update_pdp_prep` does. Either conversion failure aborts the update in
/// RRDtool: a bad submitted token is a caller-specification error, while an
/// unparseable stored `last_ds` means the file cannot be updated.
pub(crate) fn parse_dcounter_values(new_text: &str, old_text: &str) -> Result<(f64, f64), Error> {
    let newval = parse_oracle_double(new_text).ok_or_else(|| {
        Error::InvalidSpec(format!(
            "DCOUNTER value '{new_text}' cannot be converted to a double"
        ))
    })?;
    let oldval = parse_oracle_double(old_text).ok_or_else(|| {
        Error::CorruptFile(format!(
            "DCOUNTER last_ds '{old_text}' cannot be converted to a double"
        ))
    })?;
    Ok((newval, oldval))
}

/// Computes a DDERIVE difference with the oracle double parser. Conversion
/// errors match RRDtool: an invalid reading is a spec error and an unreadable
/// baseline is a corrupt-file error.
pub(crate) fn dderive_diff(new_text: &str, old_text: &str) -> Result<f64, Error> {
    let newval = parse_oracle_double(new_text).ok_or_else(|| {
        Error::InvalidSpec(format!(
            "DDERIVE value '{new_text}' cannot be converted to a double"
        ))
    })?;
    let oldval = parse_oracle_double(old_text).ok_or_else(|| {
        Error::CorruptFile(format!(
            "DDERIVE last_ds '{old_text}' cannot be converted to a double"
        ))
    })?;
    Ok(newval - oldval)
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
) -> Result<PdpNew, Error> {
    let (_, pdp_new) = crate::unknown::decide_pdp(ds, pdp, value, interval)?;
    let last_ds = match value {
        UpdateValue::Unknown => "U".to_string(),
        UpdateValue::Value(v) => format_last_ds(v),
    };
    Ok(PdpNew { pdp_new, last_ds })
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
            expression: None,
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat,
            min,
            max,
        }
    }

    fn derive_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat,
            min,
            max,
        }
    }

    fn counter_ds(heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DsDefInfo {
        DsDefInfo {
            expression: None,
            name: "cnt".into(),
            ds_type: DsType::Counter,
            heartbeat,
            min,
            max,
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
            scratch: fresh_scratch(),
        }
    }

    #[test]
    fn compute_pdp_propagates_unknowns_and_reports_invalid_internal_state() {
        let sources = [
            gauge_ds(600, None, None),
            DsDefInfo {
                name: "w".into(),
                ..gauge_ds(600, None, None)
            },
        ];
        for values in [[f64::NAN, 2.0], [2.0, f64::NAN]] {
            let result = super::compute_pdp(
                &[
                    ComputeExpression::DataSource("v".into()),
                    ComputeExpression::DataSource("w".into()),
                    ComputeExpression::GreaterThan,
                ],
                &sources,
                &values,
            )
            .unwrap();
            assert!(result.is_nan());
        }

        assert!(matches!(
            super::compute_pdp(
                &[ComputeExpression::DataSource("missing".into())],
                &sources,
                &[],
            ),
            Err(Error::InternalInvariant(message)) if message.contains("missing validated COMPUTE source")
        ));
        assert!(matches!(
            super::compute_pdp(
                &[ComputeExpression::DataSource("v".into())],
                &sources,
                &[],
            ),
            Err(Error::InternalInvariant(message)) if message.contains("has no PDP yet")
        ));
        for expression in [
            vec![],
            vec![ComputeExpression::IsUnknown],
            vec![ComputeExpression::Add],
            vec![ComputeExpression::Constant(1), ComputeExpression::Add],
            vec![ComputeExpression::If],
            vec![ComputeExpression::Constant(1), ComputeExpression::If],
            vec![
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
                ComputeExpression::If,
            ],
        ] {
            assert!(matches!(
                super::compute_pdp(&expression, &sources, &[1.0, 2.0]),
                Err(Error::InternalInvariant(_))
            ));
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

    /// Test wrapper around the fallible production function: existing tests
    /// exercise valid inputs; error-path tests call `super::compute_pdp_new`.
    fn compute_pdp_new(
        ds: &DsDefInfo,
        pdp: &PdpPrepState,
        value: UpdateValue,
        interval: f64,
    ) -> PdpNew {
        super::compute_pdp_new(ds, pdp, value, interval).unwrap()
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
        // v_prev = (2^32-1) - 96, v = 100 → 32-bit wrap detected
        // diff = 100 + (2^32-1) - ((2^32-1) - 96) = 196
        let result = counter_diff(100.0, COUNTER_WRAP_32 - 96.0);
        assert_eq!(result, 196.0);
    }

    #[test]
    fn counter_diff_64bit_wrap_detected() {
        // v_prev = 2^64, v = 2^32: both adjustments apply in order, and the
        // f64 rounding at 2^64 yields exactly 2^32 (oracle-verified).
        let result = counter_diff(4294967296.0, 18446744073709551616.0);
        assert_eq!(result, 4294967296.0);
        // Zero after a large baseline (beyond the 32-bit range) takes both
        // adjustments; expected value probed on the oracle.
        let result = counter_diff(0.0, 8589934592.0);
        assert_eq!(result, 18446744065119617024.0);
    }

    #[test]
    fn counter_diff_decrease_beyond_64bit_stays_negative() {
        // The oracle has no reset-to-NaN branch: a decrease larger than
        // 2^64 - 1 keeps the negative remainder after both additions.
        // last = 2^64 + 2^32, v = 0 (oracle-verified: -2^32).
        let last = 18446744073709551616.0 + 4294967296.0;
        assert_eq!(counter_diff(0.0, last), -4294967296.0);
        // last = 1e20 (21-digit integer), v = 0 (oracle-verified).
        assert_eq!(counter_diff(0.0, 1e20), -81553255926290448384.0);
    }

    #[test]
    fn counter_diff_32bit_wrap_takes_precedence_over_64bit() {
        // When both 32-bit and 64-bit wraps would work, 32-bit is tried first.
        // last = COUNTER_WRAP_32 - 95 (just below the 32-bit threshold):
        // 100 + COUNTER_WRAP_32 >= last → 32-bit wrap, diff = 195
        let last = COUNTER_WRAP_32 - 95.0;
        let result = counter_diff(100.0, last);
        assert_eq!(result, 195.0);
    }

    #[test]
    fn counter_diff_negative_values() {
        // COUNTER has no sign check like DERIVE; negative readings flow
        // through the same subtraction and adjustments.
        assert_eq!(counter_diff(-10.0, -42.0), 32.0);
        // v < last: a negative difference receives the 32-bit adjustment
        let result = counter_diff(-42.0, -10.0);
        assert_eq!(result, -42.0 - (-10.0) + COUNTER_WRAP_32);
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
    fn absolute_pdp_new_is_raw_value_and_bounds_check_rate() {
        let ds = absolute_ds(20, Some(2.0), Some(5.0));
        // First value with last_ds = "U" yields pdp_new = v directly.
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(40.0), 10.0);
        assert_eq!(r.pdp_new, 40.0);
        assert_eq!(r.last_ds, "40");

        // Decreasing value with garbage last_ds still computes v / Δt.
        let r = compute_pdp_new(
            &ds,
            &pdp_with("garbage", 0.0, 0.0),
            UpdateValue::Value(20.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 20.0);
        assert_eq!(r.last_ds, "20");

        // Bounds apply to the rate v / Δt (not the raw value).
        assert!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(10.0), 10.0)
                .pdp_new
                .is_nan()
        );
        assert!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(80.0), 10.0)
                .pdp_new
                .is_nan()
        );
        assert_eq!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(100.0), 20.0).pdp_new,
            100.0
        );

        assert!(
            compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(60.0), 21.0)
                .pdp_new
                .is_nan()
        );
        let r = compute_pdp_new(&ds, &pdp_with("40", 0.0, 0.0), UpdateValue::Unknown, 10.0);
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "U");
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
        // Baseline just below the 32-bit wrap threshold: COUNTER_WRAP_32 - 95.
        // diff = 100 + COUNTER_WRAP_32 - (COUNTER_WRAP_32 - 95) = 195
        let baseline = format!("{}", COUNTER_WRAP_32 - 95.0);
        let r = compute_pdp_new(
            &ds,
            &pdp_with(&baseline, 0.0, 0.0),
            UpdateValue::Value(100.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 195.0);
    }

    #[test]
    fn counter_moderate_decrease_is_wrap_not_reset() {
        let ds = counter_ds(600, None, None);
        // A moderate decrease (1000 → 100) is a 32-bit wrap, not a reset:
        // 100 + (2^32-1) >= 1000 → wrap detected.
        // diff = 100 + 4294967295 - 1000 = 4294966395
        let r = compute_pdp_new(
            &ds,
            &pdp_with("1000", 0.0, 0.0),
            UpdateValue::Value(100.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 4294966395.0);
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

    // --- DCOUNTER ---

    #[test]
    fn dcounter_diff_direction_reversal_is_nan_and_zero_crossing_is_allowed() {
        // Positive counter counting up.
        assert_eq!(dcounter_diff(10.5, 10.0), 0.5);
        // Positive counter decreasing is a reset.
        assert!(dcounter_diff(10.0, 10.5).is_nan());
        // Negative counter becoming more negative counts "up".
        assert_eq!(dcounter_diff(-10.5, -10.0), -0.5);
        // Negative counter moving toward zero is a reset.
        assert!(dcounter_diff(-10.0, -10.5).is_nan());
        // Crossing zero and reaching zero are not resets.
        assert_eq!(dcounter_diff(-5.0, 5.0), -10.0);
        assert_eq!(dcounter_diff(5.0, -5.0), 10.0);
        assert_eq!(dcounter_diff(0.0, 10.0), -10.0);
        assert_eq!(dcounter_diff(10.0, 0.0), 10.0);
        assert_eq!(dcounter_diff(0.0, -10.0), 10.0);
        assert_eq!(dcounter_diff(-10.0, 0.0), -10.0);
        assert_eq!(dcounter_diff(0.0, 0.0), 0.0);
        // Stagnation is known (zero difference), for both signs.
        assert_eq!(dcounter_diff(10.0, 10.0), 0.0);
        assert_eq!(dcounter_diff(-10.0, -10.0), 0.0);
    }

    #[test]
    fn oracle_strtod_parses_signs_decimals_and_whitespace() {
        let cases: &[(&str, f64)] = &[
            ("42", 42.0),
            ("007", 7.0),
            ("+5", 5.0),
            ("-5", -5.0),
            (" \t\n\x0b\x0c\r42", 42.0),
            ("1.5", 1.5),
            (".5", 0.5),
            ("5.", 5.0),
            ("0", 0.0),
            ("12.34e-2", 0.1234),
            ("1e3", 1000.0),
            ("1E3", 1000.0),
            ("1e+3", 1000.0),
            ("1e-3", 0.001),
            ("1e", 1.0),
            ("1e+", 1.0),
            ("1e-", 1.0),
            ("2e5", 200_000.0),
            ("1e-5", 1e-5),
            ("1e4", 10_000.0),
        ];
        for &(s, want) in cases {
            assert_eq!(parse_oracle_double(s), Some(want), "input {s:?}");
        }
        assert!(parse_oracle_double("-0").unwrap().is_sign_negative());
    }

    #[test]
    fn oracle_strtod_matches_naive_precision_loss() {
        // The oracle accumulates digits in f64 and scales by repeated
        // multiplication/division; the result differs from Rust's correctly
        // rounded parser for these tokens.
        let cases: &[(&str, u64)] = &[
            ("100000000000000016", 0x4376_3457_85d8_a000),
            ("100000000000000020", 0x4376_3457_85d8_a001),
            ("12345678901234567890", 0x43e5_6a95_319d_63e2),
            ("0.1234567890123456789", 0x3fbf_9add_3746_f661),
            ("123456789.12345679", 0x419d_6f34_547e_6b76),
            ("1152921504606846000", 0x43af_ffff_ffff_fff9),
            ("0.00000000000000000001", 0x3bc7_9ca1_0c92_4224),
        ];
        for &(s, bits) in cases {
            let got = parse_oracle_double(s).unwrap();
            assert_eq!(got.to_bits(), bits, "input {s:?}");
        }
    }

    #[test]
    fn oracle_strtod_exponent_range_guard_matches_oracle() {
        // Within the guard: overflow to infinity / underflow to zero.
        assert_eq!(parse_oracle_double("1e1024"), Some(f64::INFINITY));
        assert_eq!(parse_oracle_double("-1e999"), Some(f64::NEG_INFINITY));
        assert_eq!(parse_oracle_double("1e-1021"), Some(0.0));
        // Outside the guard: rrd_strtod returns early without setting endptr,
        // so rrd_strtodbl reports a conversion failure (parse_special fails).
        assert_eq!(oracle_strtod("1e1025"), None);
        assert_eq!(oracle_strtod("1e-1022"), None);
        assert_eq!(parse_oracle_double("1e1025"), None);
        assert_eq!(parse_oracle_double("1e-1022"), None);
    }

    #[test]
    fn oracle_strtod_returns_none_without_digits_or_with_trailing_bytes() {
        for s in ["", "abc", "-", ".", "+.", "nan"] {
            assert_eq!(oracle_strtod(s), None, "input {s:?}");
        }
        assert_eq!(oracle_strtod("42x"), Some((42.0, 2)));
        assert_eq!(oracle_strtod(" 42"), Some((42.0, 3)));
        assert_eq!(oracle_strtod("1e3x"), Some((1000.0, 3)));
        assert_eq!(oracle_strtod("1e+x"), Some((1.0, 3)));
        assert_eq!(parse_oracle_double("42"), Some(42.0));
        assert_eq!(parse_oracle_double("42x"), None);
        assert_eq!(parse_oracle_double("42 "), None);
        assert_eq!(parse_oracle_double(" 42 "), None);
        assert_eq!(parse_oracle_double("5abc"), None);
        assert_eq!(parse_oracle_double("1e3x"), None);
        assert_eq!(parse_oracle_double("1e+x"), None);
    }

    #[test]
    fn parse_special_matches_oracle_prefixes_and_signs() {
        let nan = parse_special("NaN").unwrap();
        assert!(nan.is_nan() && !nan.is_sign_negative());
        for s in ["nan", "NAN", "nanfoo"] {
            let v = parse_special(s).unwrap();
            assert!(v.is_nan() && !v.is_sign_negative(), "input {s:?}");
        }
        for s in ["-nan", "-NaN", "-nanfoo"] {
            assert_eq!(
                parse_special(s).unwrap().to_bits(),
                NAN_UNKNOWN.to_bits(),
                "input {s:?}"
            );
        }
        for s in ["inf", "INF", "Infinity", "infinity", "inf5"] {
            assert_eq!(parse_special(s), Some(f64::INFINITY), "input {s:?}");
        }
        for s in ["-inf", "-INF", "-Infinity"] {
            assert_eq!(parse_special(s), Some(f64::NEG_INFINITY), "input {s:?}");
        }
        for s in ["+inf", "U", "", "garbage", "na", "-n"] {
            assert_eq!(parse_special(s), None, "input {s:?}");
        }
        assert!(parse_oracle_double("nan").unwrap().is_nan());
        assert_eq!(parse_oracle_double("+inf"), None);
        assert_eq!(parse_oracle_double("garbage"), None);
    }

    #[test]
    fn parse_dcounter_values_reports_new_and_old_conversion_errors() {
        assert_eq!(parse_dcounter_values("42", "10").unwrap(), (42.0, 10.0));
        let err = parse_dcounter_values("5abc", "10").unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("DCOUNTER value '5abc'")),
            "got {err:?}"
        );
        let err = parse_dcounter_values("10", "garbage").unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("DCOUNTER last_ds 'garbage'")),
            "got {err:?}"
        );
        // New value is parsed first, like the oracle.
        let err = parse_dcounter_values("5abc", "garbage").unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    #[test]
    fn dderive_diff_preserves_fractional_negative_difference() {
        assert_eq!(dderive_diff("8.5", "10.25").unwrap(), -1.75);
    }

    #[test]
    fn dderive_diff_unparseable_reading_or_baseline_is_rejected() {
        assert!(matches!(
            dderive_diff("bad", "10.25"),
            Err(Error::InvalidSpec(_))
        ));
        assert!(matches!(
            dderive_diff("8.5", "bad"),
            Err(Error::CorruptFile(_))
        ));
    }

    #[test]
    fn dcounter_first_update_is_unknown_and_starts_with_u_is_baseline() {
        let ds = dcounter_ds(600, None, None);
        let r = compute_pdp_new(&ds, &fresh_pdp(), UpdateValue::Value(100.5), 10.0);
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "100.5");
        // The oracle checks last_ds[0] != 'U', not full string equality.
        let r = compute_pdp_new(
            &ds,
            &pdp_with("Uforeign", 0.0, 0.0),
            UpdateValue::Value(100.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "100");
    }

    #[test]
    fn dcounter_fractional_and_negative_readings() {
        let ds = dcounter_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("10.5", 0.0, 0.0),
            UpdateValue::Value(10.75),
            10.0,
        );
        assert_eq!(r.pdp_new, 0.25);
        assert_eq!(r.last_ds, "10.75");
        let r = compute_pdp_new(
            &ds,
            &pdp_with("10.5", 0.0, 0.0),
            UpdateValue::Value(10.25),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        let r = compute_pdp_new(
            &ds,
            &pdp_with("-10", 0.0, 0.0),
            UpdateValue::Value(-10.5),
            10.0,
        );
        assert_eq!(r.pdp_new, -0.5);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("-10.5", 0.0, 0.0),
            UpdateValue::Value(-10.25),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn dcounter_zero_crossings_are_known() {
        let ds = dcounter_ds(600, None, None);
        let cases = [
            ("10", 0.0, -10.0),
            ("0", 10.0, 10.0),
            ("-10", 0.0, 10.0),
            ("0", -10.0, -10.0),
            ("5", -5.0, -10.0),
            ("-5", 5.0, 10.0),
            ("0", 0.0, 0.0),
        ];
        for (old, new, want) in cases {
            let r = compute_pdp_new(&ds, &pdp_with(old, 0.0, 0.0), UpdateValue::Value(new), 10.0);
            assert_eq!(r.pdp_new, want, "old={old} new={new}");
        }
    }

    #[test]
    fn dcounter_reparses_canonical_token_with_oracle_precision() {
        let ds = dcounter_ds(600, None, None);
        // Oracle naive parse of "123456789.12345679" is one ulp above the
        // Rust-parsed f64; the next canonical token "123456789.1234568"
        // parses one ulp below it, so the oracle sees a positive decrease
        // (reset → NaN) even though the typed f64 values increase.
        let r = compute_pdp_new(
            &ds,
            &pdp_with("123456789.12345679", 0.0, 0.0),
            UpdateValue::Value(123456789.1234568),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        // The reverse direction is an increase, with the oracle's exact diff.
        let want = f64::from_bits(0x419d_6f34_547e_6b76) - f64::from_bits(0x419d_6f34_547e_6b75);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("123456789.1234568", 0.0, 0.0),
            UpdateValue::Value(123456789.12345679),
            10.0,
        );
        assert_eq!(r.pdp_new, want);
        // Large integer tokens above 2^53 lose precision in the oracle parser.
        let want = f64::from_bits(0x43af_ffff_ffff_fffe) - f64::from_bits(0x43af_ffff_ffff_fff9);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("1152921504606846000", 0.0, 0.0),
            UpdateValue::Value(1152921504606846800.0),
            10.0,
        );
        assert_eq!(r.pdp_new, want);
    }

    #[test]
    fn dcounter_above_2_53_integer_steps_are_exact_in_f64() {
        let ds = dcounter_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("9007199254740992", 0.0, 0.0),
            UpdateValue::Value(9007199254740994.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 2.0);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("9007199254740994", 0.0, 0.0),
            UpdateValue::Value(9007199254740992.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn dcounter_bounds_checked_on_rate_and_heartbeat_exceeded() {
        let ds = dcounter_ds(600, Some(0.0), Some(20.0));
        let r = compute_pdp_new(
            &ds,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert_eq!(r.pdp_new, 150.0);
        let ds_max = dcounter_ds(600, None, Some(10.0));
        let r = compute_pdp_new(
            &ds_max,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        let ds_min = dcounter_ds(600, Some(0.0), None);
        let r = compute_pdp_new(
            &ds_min,
            &pdp_with("0", 0.0, 0.0),
            UpdateValue::Value(-100.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        let ds_hb = dcounter_ds(20, None, None);
        let r = compute_pdp_new(
            &ds_hb,
            &pdp_with("100", 0.0, 0.0),
            UpdateValue::Value(250.0),
            40.0,
        );
        assert!(r.pdp_new.is_nan());
        assert_eq!(r.last_ds, "250");
    }

    #[test]
    fn dcounter_unparseable_last_ds_errors_unless_heartbeat_skips_parse() {
        let ds = dcounter_ds(600, None, None);
        let err = super::compute_pdp_new(
            &ds,
            &pdp_with("garbage", 0.0, 0.0),
            UpdateValue::Value(10.0),
            10.0,
        )
        .unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("last_ds 'garbage'")),
            "got {err:?}"
        );
        let err = super::compute_pdp_new(
            &ds,
            &pdp_with("1e1025", 0.0, 0.0),
            UpdateValue::Value(10.0),
            10.0,
        )
        .unwrap_err();
        assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
        // Heartbeat exceeded forces last_ds to "U" before parsing.
        let ds_hb = dcounter_ds(20, None, None);
        let r = super::compute_pdp_new(
            &ds_hb,
            &pdp_with("garbage", 0.0, 0.0),
            UpdateValue::Value(10.0),
            40.0,
        )
        .unwrap();
        assert!(r.pdp_new.is_nan());
    }

    #[test]
    fn dcounter_nonfinite_canonical_tokens_match_oracle_specials() {
        let ds = dcounter_ds(600, None, None);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("10", 0.0, 0.0),
            UpdateValue::Value(f64::INFINITY),
            10.0,
        );
        assert_eq!(r.pdp_new, f64::INFINITY);
        assert_eq!(r.last_ds, "inf");
        let r = compute_pdp_new(
            &ds,
            &pdp_with("10", 0.0, 0.0),
            UpdateValue::Value(f64::NEG_INFINITY),
            10.0,
        );
        assert_eq!(r.pdp_new, f64::NEG_INFINITY);
        let r = compute_pdp_new(
            &ds,
            &pdp_with("10", 0.0, 0.0),
            UpdateValue::Value(f64::NAN),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        let r = compute_pdp_new(
            &ds,
            &pdp_with("NaN", 0.0, 0.0),
            UpdateValue::Value(10.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        let r = compute_pdp_new(
            &ds,
            &pdp_with("inf", 0.0, 0.0),
            UpdateValue::Value(10.0),
            10.0,
        );
        assert!(r.pdp_new.is_nan());
        let r = compute_pdp_new(
            &ds,
            &pdp_with("-inf", 0.0, 0.0),
            UpdateValue::Value(10.0),
            10.0,
        );
        assert_eq!(r.pdp_new, f64::INFINITY);
    }
}
