//! P70 — property-based tests over the public API (PLAN.md Jalon 7 —
//! hardening; docs/testing-strategy.md §4.D): structural invariants of the RRD
//! model checked on generated inputs, not just "does not panic".
//!
//! Deterministic std-only PRNG (xorshift64*): the fixed seeds make every run
//! generate exactly the same cases on every target width (including the
//! i686 target of docs/testing-strategy.md) — no external crate, no wall-clock dependence, so
//! a failure is always reproducible from the case number in the panic
//! message.

use std::path::Path;

use crate::common::{
    assert_approx_eq, case_seed, create_det, spec_single_ds, temp_dir, Rng, CFS, INPUT_DS_TYPES,
};
use rrrdb::{
    create, update, ArchiveSpec, ComputeExpression, ConsolidationFunction, CreateSpec,
    DataSourceSpec, DsType, Error, RrdState, Timestamp, UpdateValue,
};

/// Number of generated cases per property.
const CASES: u64 = 200;

/// Base seed; each property mixes in its own tag so every property gets an
/// independent stream.
const BASE_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// Generates a valid `CreateSpec` (small dimensions so the property loops
/// stay fast) targeting `path`; returns it with its `start` timestamp.
fn gen_spec(rng: &mut Rng, path: &Path) -> (CreateSpec, i64) {
    let start = 1_700_000_000 + rng.below(100_000) as i64;
    let ds_cnt = rng.range(1, 3);
    let mut data_sources = Vec::with_capacity(ds_cnt as usize);
    for i in 0..ds_cnt {
        let ds_type = INPUT_DS_TYPES[rng.below(INPUT_DS_TYPES.len() as u64) as usize];
        // Bounds: either U/U, or a finite value on one/both sides with
        // min < max when both are present (CreateSpec::validate rules).
        let (min, max) = if rng.chance(40) {
            (None, None)
        } else {
            let lo = rng.range(0, 2000) as f64 - 1000.0;
            let hi = lo + rng.range(1, 1000) as f64;
            if rng.chance(50) {
                (Some(lo), Some(hi))
            } else if rng.chance(50) {
                (Some(lo), None)
            } else {
                (None, Some(hi))
            }
        };
        data_sources.push(DataSourceSpec::Input {
            name: format!("ds{i}"),
            ds_type,
            heartbeat: rng.range(1, 3600),
            min,
            max,
        });
    }
    let archives = (0..rng.range(1, 3))
        .map(|_| ArchiveSpec {
            cf: CFS[rng.below(4) as usize],
            xff: rng.below(1000) as f64 / 1000.0, // [0, 0.999] ⊂ [0, 1)
            pdp_per_cdp: rng.range(1, 12),
            rows: rng.range(1, 200),
        })
        .collect();
    (
        CreateSpec {
            path: path.to_path_buf(),
            start: Timestamp::At(start),
            step: rng.range(1, 300),
            data_sources,
            archives,
            overwrite: false,
        },
        start,
    )
}

/// One update operation: (timestamp, one value per DS, in file order).
type UpdateOp = (i64, Vec<UpdateValue>);

/// Generates a strictly increasing update sequence starting after `start`;
/// each gap is in `[1, 3 * step]` so heartbeat expiry happens on some cases.
fn gen_updates(rng: &mut Rng, start: i64, step: u64, ds_cnt: usize, n: u64) -> Vec<UpdateOp> {
    let mut t = start + rng.range(1, step) as i64;
    let mut ops = Vec::with_capacity(n as usize);
    for _ in 0..n {
        let values = (0..ds_cnt)
            .map(|_| {
                if rng.chance(30) {
                    UpdateValue::Unknown
                } else {
                    // Finite integer in [-1000, 1000]: accepted by every
                    // restriction on input DS types (DERIVE/COUNTER).
                    UpdateValue::Value(rng.below(2001) as f64 - 1000.0)
                }
            })
            .collect();
        ops.push((t, values));
        t += rng.range(1, 3 * step) as i64;
    }
    ops
}

/// Reads every cell of the data ring buffers from the raw file bytes
/// (RRA-major: `rows[i] * ds_cnt` little-endian doubles per archive).
fn read_data_cells(bytes: &[u8], state: &RrdState) -> Vec<f64> {
    let ds_cnt = state.ds_cnt as usize;
    let mut cells = Vec::new();
    let mut off = state.layout.data_off;
    for rra in &state.rra_defs {
        for _ in 0..rra.row_cnt {
            for _ in 0..ds_cnt {
                cells.push(f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap()));
                off += 8;
            }
        }
    }
    cells
}

/// Property 1 (docs/testing-strategy.md §4.D): a file encoded by `create` then
/// decoded by `RrdState::open` preserves the whole representable structure.
#[test]
fn prop_create_then_read_preserves_structure() {
    let dir = temp_dir("p70_prop1", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 1, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (spec, start) = gen_spec(&mut rng, &path);
        // Release path: random cur_row per RRA (ADR-023).
        create(&spec).unwrap();

        let state = RrdState::open(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let ctx = format!("case {case}");

        assert_eq!(state.ds_cnt, spec.data_sources.len() as u64, "{ctx}");
        assert_eq!(state.rra_cnt, spec.archives.len() as u64, "{ctx}");
        assert_eq!(state.pdp_step, spec.step, "{ctx}");
        assert_eq!(state.last_up, start, "{ctx}");
        assert_eq!(state.pdp_preps.len(), spec.data_sources.len(), "{ctx}");
        assert_eq!(
            state.cdp_preps.len(),
            spec.data_sources.len() * spec.archives.len(),
            "{ctx}"
        );
        for (got, want) in state.ds_defs.iter().zip(&spec.data_sources) {
            assert_eq!(got.name, want.name(), "{ctx}");
            assert_eq!(got.ds_type, want.ds_type(), "{ctx}");
            assert_eq!(got.heartbeat, want.heartbeat().unwrap_or(1), "{ctx}");
            assert_eq!(got.min, want.min(), "{ctx}");
            assert_eq!(got.max, want.max(), "{ctx}");
        }
        for (got, want) in state.rra_defs.iter().zip(&spec.archives) {
            assert_eq!(got.cf, want.cf, "{ctx}");
            assert_eq!(got.row_cnt, want.rows, "{ctx}");
            assert_eq!(got.pdp_cnt, want.pdp_per_cdp, "{ctx}");
            assert_eq!(got.xff, want.xff, "{ctx}");
        }
        for (i, &cur) in state.rra_ptrs.iter().enumerate() {
            assert!(
                cur < state.rra_defs[i].row_cnt,
                "{ctx}: rra {i} cur_row {cur} out of bounds"
            );
        }
        assert_eq!(bytes.len(), state.layout.total_len, "{ctx}");
    }
}

/// Property 2 (PLAN.md P70): after any sequence of valid updates, every RRA
/// ring pointer stays within `[0, rows)`.
#[test]
fn prop_rra_ptrs_stay_in_bounds_after_random_updates() {
    let dir = temp_dir("p70_prop2", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 2, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (spec, start) = gen_spec(&mut rng, &path);
        let ds_cnt = spec.data_sources.len();
        // Half the cases go through the release `create` (random cur_row,
        // ADR-023), half through the deterministic one.
        if case % 2 == 0 {
            create(&spec).unwrap();
        } else {
            create_det(&spec).unwrap();
        }
        let n = rng.range(1, 30);
        let ops = gen_updates(&mut rng, start, spec.step, ds_cnt, n);
        for (t, values) in &ops {
            update(&path, Timestamp::At(*t), values).unwrap();
            let st = RrdState::open(&path).unwrap();
            for (i, &cur) in st.rra_ptrs.iter().enumerate() {
                assert!(
                    cur < st.rra_defs[i].row_cnt,
                    "case {case} after t={t}: rra {i} cur_row {cur} >= {}",
                    st.rra_defs[i].row_cnt
                );
            }
        }
    }
}

/// Property 3 (docs/testing-strategy.md §4.D): a valid update never changes the
/// number of rows of any RRA nor the total file size.
#[test]
fn prop_updates_preserve_row_counts_and_file_size() {
    let dir = temp_dir("p70_prop3", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 3, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (spec, start) = gen_spec(&mut rng, &path);
        create_det(&spec).unwrap();
        let size0 = std::fs::metadata(&path).unwrap().len();
        let rows0: Vec<u64> = spec.archives.iter().map(|a| a.rows).collect();
        let ds_cnt = spec.data_sources.len();
        let n = rng.range(1, 30);
        let ops = gen_updates(&mut rng, start, spec.step, ds_cnt, n);
        for (t, values) in &ops {
            update(&path, Timestamp::At(*t), values).unwrap();
        }
        let st = RrdState::open(&path).unwrap();
        assert_eq!(
            std::fs::metadata(&path).unwrap().len(),
            size0,
            "case {case}"
        );
        assert_eq!(st.layout.total_len as u64, size0, "case {case}");
        for (i, rra) in st.rra_defs.iter().enumerate() {
            assert_eq!(
                rra.row_cnt, rows0[i],
                "case {case}: rra {i} row count changed"
            );
        }
    }
}

/// Property 4 (docs/testing-strategy.md §4.D): `last_up` never regresses after a
/// valid update, and an update at or before `last_up` is rejected without
/// modifying the file.
#[test]
fn prop_last_up_is_monotonic_and_stale_updates_are_rejected() {
    let dir = temp_dir("p70_prop4", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 4, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (spec, start) = gen_spec(&mut rng, &path);
        create_det(&spec).unwrap();
        let ds_cnt = spec.data_sources.len();
        let n = rng.range(1, 20);
        let ops = gen_updates(&mut rng, start, spec.step, ds_cnt, n);
        let mut prev = start;
        for (t, values) in &ops {
            assert!(*t > prev, "generator produced a non-increasing timestamp");
            update(&path, Timestamp::At(*t), values).unwrap();
            let st = RrdState::open(&path).unwrap();
            assert_eq!(st.last_up, *t, "case {case}: last_up regressed");
            prev = *t;
        }
        // Stale timestamps (== or < last_up) must be rejected and leave the
        // file untouched.
        let unknowns = vec![UpdateValue::Unknown; ds_cnt];
        for ts in [prev, prev - 1] {
            let err = update(&path, Timestamp::At(ts), &unknowns).unwrap_err();
            assert!(
                matches!(err, Error::InvalidTimestamp(_)),
                "case {case}: ts={ts} expected InvalidTimestamp, got {err:?}"
            );
            let st = RrdState::open(&path).unwrap();
            assert_eq!(
                st.last_up, prev,
                "case {case}: rejected update moved last_up"
            );
        }
    }
}

/// Property 5 (docs/testing-strategy.md §4.D): an `U` (unknown) never silently
/// becomes zero — a file updated only with `Unknown` keeps every ring cell
/// at NaN.
#[test]
fn prop_unknown_never_becomes_zero_in_ring_data() {
    let dir = temp_dir("p70_prop5", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 5, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (mut spec, start) = gen_spec(&mut rng, &path);
        // Single GAUGE DS: the ring cells map 1:1 to the submitted values.
        spec.data_sources = vec![DataSourceSpec::Input {
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat: rng.range(1, 3600),
            min: None,
            max: None,
        }];
        create_det(&spec).unwrap();
        let n = rng.range(5, 25);
        let ops = gen_updates(&mut rng, start, spec.step, 1, n);
        for (t, _) in &ops {
            update(&path, Timestamp::At(*t), &[UpdateValue::Unknown]).unwrap();
        }
        let st = RrdState::open(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let cells = read_data_cells(&bytes, &st);
        assert!(!cells.is_empty(), "case {case}");
        for (i, v) in cells.iter().enumerate() {
            assert!(
                v.is_nan(),
                "case {case}: ring cell {i} = {v} — unknown must stay NaN, never 0"
            );
        }
    }
}

/// Property 6 (docs/testing-strategy.md §4.D): the layout is consistent with the
/// actual file — section offsets strictly ordered, file size == `total_len`,
/// and `data_off + Σ rows·ds_cnt·8 == total_len`.
#[test]
fn prop_layout_offsets_are_ordered_and_sizes_consistent() {
    let dir = temp_dir("p70_prop6", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 6, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (spec, _start) = gen_spec(&mut rng, &path);
        create_det(&spec).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let st = RrdState::open(&path).unwrap();
        let l = &st.layout;
        assert_eq!(bytes.len(), l.total_len, "case {case}");
        assert_eq!(
            std::fs::metadata(&path).unwrap().len() as usize,
            l.total_len,
            "case {case}"
        );
        assert!(
            0 < l.ds_def_off
                && l.ds_def_off < l.rra_def_off
                && l.rra_def_off < l.live_head_off
                && l.live_head_off < l.pdp_prep_off
                && l.pdp_prep_off < l.cdp_prep_off
                && l.cdp_prep_off < l.rra_ptr_off
                && l.rra_ptr_off < l.data_off
                && l.data_off < l.total_len,
            "case {case}: offsets not strictly ordered: {l:?}"
        );
        let data_bytes: usize = st
            .rra_defs
            .iter()
            .map(|r| r.row_cnt as usize * st.ds_cnt as usize * 8)
            .sum();
        assert_eq!(l.data_off + data_bytes, l.total_len, "case {case}");
    }
}

// ============================================================================
// Type-specific properties for the newly supported DS types
// ============================================================================

/// Number of generated cases for the DS-type-specific properties.
const DS_CASES: u64 = 60;

/// Returns an epoch timestamp aligned on a multiple of `step` (so every update
/// one step later crosses exactly one base step boundary).
fn aligned_start(step: u64) -> i64 {
    let base = 1_700_000_000i64;
    base - (base % step as i64)
}

/// Reads one data cell (DS `ds_idx`) of ring row `row` from a parsed state.
fn data_cell(bytes: &[u8], state: &RrdState, row: u64, ds_idx: usize) -> f64 {
    let off = state.layout.data_off
        + ((row * state.ds_cnt) as usize + ds_idx) * std::mem::size_of::<f64>();
    f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap())
}

/// Asserts the stored CDP values of one-DS, one-step updates: expected[i] is
/// the value of ring row `i + 1` (row 0 is the deterministic create pointer).
fn assert_expected_rows(path: &Path, expected: &[f64], ctx: &str) {
    let st = RrdState::open(path).unwrap();
    let bytes = std::fs::read(path).unwrap();
    for (i, &want) in expected.iter().enumerate() {
        let got = data_cell(&bytes, &st, i as u64 + 1, 0);
        assert_approx_eq(got, want, &format!("{ctx} row={}", i + 1));
    }
}

/// Maximum canonical decimal length kept in the 30-byte `last_ds` field
/// (29 characters plus its NUL terminator, matching RRDtool's `LAST_DS_LEN`).
const LAST_DS_MAX_LEN: usize = 29;

/// Sequential COUNTER overflow adjustment (`rrdtool 1.11.0 update_pdp_prep`).
fn model_counter_diff(new: f64, last: f64) -> f64 {
    let mut diff = new - last;
    if diff < 0.0 {
        diff += 4_294_967_295.0;
    }
    if diff < 0.0 {
        diff += 18_446_744_069_414_584_320.0;
    }
    diff
}

/// Oracle `rrd_diff` parser for a stored `last_ds` decimal string: the first
/// contiguous ASCII digit run, with a `-` before it setting the sign.
fn model_parse_last_ds(s: &str) -> f64 {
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

/// Applies min/max bounds to a computed rate (NaN remains unknown).
fn model_bounds(rate: f64, min: Option<f64>, max: Option<f64>) -> f64 {
    if rate.is_nan() || min.is_some_and(|m| rate < m) || max.is_some_and(|m| rate > m) {
        f64::NAN
    } else {
        rate
    }
}

/// DCOUNTER direction rule (`rrdtool 1.11.0`): reversing the counting
/// direction resets to unknown; crossing zero and reaching zero are normal.
fn model_dcounter_diff(new: f64, old: f64) -> f64 {
    if (new > 0.0 && old > new) || (new < 0.0 && new > old) {
        f64::NAN
    } else {
        new - old
    }
}

/// Simple finite fractional readings exactly representable by the oracle's
/// naive decimal parser (quarters in `[-64, 64]`).
fn quarter_value(rng: &mut Rng) -> f64 {
    (rng.below(513) as f64 - 256.0) / 4.0
}

/// Property 7: on aligned single-step updates an `ABSOLUTE` DS stores
/// `v / Δt` (never `(v - v_prev) / Δt`); `U` yields NaN.
#[test]
fn prop_absolute_rate_equals_value_over_elapsed_time() {
    let dir = temp_dir("p70_absolute", "cases");
    let mut known = 0u64;
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 7, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let ds = DataSourceSpec::input("abs", DsType::Absolute, 1_000_000, None, None);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = rng.range(3, 12);
        let mut expected = Vec::with_capacity(n as usize);
        for k in 1..=n {
            let value = if rng.chance(20) {
                UpdateValue::Unknown
            } else {
                let v = rng.below(1_000_000) as f64 / 100.0 - 5000.0;
                UpdateValue::Value(v)
            };
            let ts = start + (k * step) as i64;
            update(&path, Timestamp::At(ts), &[value]).unwrap();
            let want = match value {
                UpdateValue::Unknown => f64::NAN,
                UpdateValue::Value(v) => v / step as f64,
            };
            if !want.is_nan() {
                known += 1;
            }
            expected.push(want);
        }
        assert_expected_rows(&path, &expected, &format!("case {case}"));
    }
    assert!(known > 0, "campaign produced no known ABSOLUTE rates");
}

/// Property 8: a `COUNTER` fed unsigned 32-bit readings never stores a
/// negative rate, including after the additive overflow wrap; every stored
/// CDP matches the sequential 32-bit addend formula (and NaN on first/U).
#[test]
fn prop_counter_u32_rates_are_nonnegative_and_match_wrap() {
    let dir = temp_dir("p70_counter", "cases");
    let mut known = 0u64;
    let mut decreases = 0u64;
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 8, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let ds = DataSourceSpec::input("cnt", DsType::Counter, 1_000_000, Some(0.0), None);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = rng.range(3, 12);
        let mut baseline: Option<f64> = None;
        let mut expected = Vec::with_capacity(n as usize);
        for k in 1..=n {
            let value = if rng.chance(15) {
                UpdateValue::Unknown
            } else if rng.chance(35) {
                let v = rng.below(u64::from(u32::MAX) + 1) as f64;
                if let Some(prev) = baseline {
                    if v < prev {
                        decreases += 1;
                    }
                }
                UpdateValue::Value(v)
            } else {
                match baseline {
                    Some(prev) => {
                        let delta = rng.range(0, 1_000_000);
                        let v = (prev as u64).saturating_add(delta).min(u64::from(u32::MAX));
                        UpdateValue::Value(v as f64)
                    }
                    None => UpdateValue::Value(rng.below(u64::from(u32::MAX) + 1) as f64),
                }
            };
            let ts = start + (k * step) as i64;
            update(&path, Timestamp::At(ts), &[value]).unwrap();
            let want = match value {
                UpdateValue::Unknown => {
                    baseline = None;
                    f64::NAN
                }
                UpdateValue::Value(v) => match baseline {
                    None => {
                        baseline = Some(v);
                        f64::NAN
                    }
                    Some(prev) => {
                        let rate = model_counter_diff(v, prev) / step as f64;
                        baseline = Some(v);
                        rate
                    }
                },
            };
            if !want.is_nan() {
                known += 1;
                assert!(want >= 0.0, "case {case} k={k}: model rate {want} < 0");
            }
            expected.push(want);
        }
        assert_expected_rows(&path, &expected, &format!("case {case}"));
        let st = RrdState::open(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        for (i, cell) in read_data_cells(&bytes, &st).into_iter().enumerate() {
            assert!(
                cell.is_nan() || cell >= 0.0,
                "case {case}: ring cell {i} negative ({cell})"
            );
        }
    }
    assert!(known > 0, "campaign produced no known COUNTER rates");
    assert!(decreases > 0, "campaign produced no COUNTER decreases");
}

/// Property 9: hostile integer readings (negative, extreme native values,
/// non-finite, fractional, over-long canonical forms) either reject with
/// `InvalidSpec` and leave the file byte-identical, or update with a finite
/// rate; the wrap arithmetic never panics.
#[test]
fn prop_counter_hostile_readings_never_panic_and_keep_integrity() {
    let dir = temp_dir("p70_counter_hostile", "cases");
    let mut accepted = 0u64;
    let mut rejected = 0u64;
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 9, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let ds = DataSourceSpec::input("cnt", DsType::Counter, 1_000_000, None, None);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = rng.range(3, 12);
        let mut baseline: Option<f64> = None;
        let mut last_ok = start;
        let mut next_ts = start + step as i64;
        let mut expected = Vec::new();
        for attempt in 1..=n {
            let raw = if rng.chance(10) {
                UpdateValue::Unknown
            } else {
                UpdateValue::Value(match rng.below(12) {
                    0 => 0.0,
                    1 => -0.0,
                    2 => rng.next_u64() as f64,
                    3 => (rng.next_u64() as i64) as f64,
                    4 => 4_294_967_295.0 + rng.below(1_000) as f64,
                    5 => 18_446_744_073_709_551_616.0,
                    6 => 1e28,
                    7 => -1e28,
                    8 => 0.5,
                    9 => f64::NAN,
                    10 => f64::INFINITY,
                    _ => f64::NEG_INFINITY,
                })
            };
            let ts = next_ts;
            let before = std::fs::read(&path).unwrap();
            let should_accept = match raw {
                UpdateValue::Unknown => true,
                UpdateValue::Value(v) => {
                    v.is_finite() && v.fract() == 0.0 && format!("{v}").len() <= LAST_DS_MAX_LEN
                }
            };
            if should_accept {
                update(&path, Timestamp::At(ts), &[raw]).unwrap();
                accepted += 1;
                let want = match raw {
                    UpdateValue::Unknown => {
                        baseline = None;
                        f64::NAN
                    }
                    UpdateValue::Value(v) => match baseline {
                        None => {
                            baseline = Some(v);
                            f64::NAN
                        }
                        Some(prev) => {
                            let last = model_parse_last_ds(&format!("{prev}"));
                            let rate = model_counter_diff(v, last) / step as f64;
                            baseline = Some(v);
                            rate
                        }
                    },
                };
                let st = RrdState::open(&path).unwrap();
                assert_eq!(st.last_up, ts, "case {case} attempt {attempt}");
                let cell = crate::common::ring_value(&path, 0, 0);
                if want.is_nan() {
                    assert!(
                        cell.is_nan(),
                        "case {case} attempt {attempt}: expected unknown, got {cell}"
                    );
                } else {
                    assert!(
                        cell.is_finite(),
                        "case {case} attempt {attempt}: expected finite rate, got {cell}"
                    );
                    assert_approx_eq(
                        cell,
                        want,
                        &format!("case {case} attempt {attempt} hostile-wrap"),
                    );
                }
                expected.push(want);
                last_ok = ts;
                next_ts += step as i64;
            } else {
                let err = update(&path, Timestamp::At(ts), &[raw]).unwrap_err();
                assert!(
                    matches!(err, Error::InvalidSpec(_)),
                    "case {case} attempt {attempt}: expected InvalidSpec, got {err:?}"
                );
                assert_eq!(
                    std::fs::read(&path).unwrap(),
                    before,
                    "case {case} attempt {attempt}: rejected update modified the file"
                );
                assert_eq!(
                    RrdState::open(&path).unwrap().last_up,
                    last_ok,
                    "case {case} attempt {attempt}: last_up changed on rejection"
                );
                rejected += 1;
            }
        }
        assert_expected_rows(&path, &expected, &format!("case {case}"));
    }
    assert!(
        accepted > 0,
        "campaign produced no accepted COUNTER updates"
    );
    assert!(
        rejected > 0,
        "campaign produced no rejected COUNTER updates"
    );
}

/// Property 10: `DCOUNTER` stores the signed difference unless the counting
/// direction reverses (reset to unknown); zero crossings and reaching zero
/// remain normal differences.
#[test]
fn prop_dcounter_direction_rule_and_zero_crossings() {
    let dir = temp_dir("p70_dcounter", "cases");
    let mut known = 0u64;
    let mut reversals = 0u64;
    let mut crossings = 0u64;
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 10, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let ds = DataSourceSpec::input("dcnt", DsType::DCounter, 1_000_000, None, None);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = rng.range(3, 12);
        let mut baseline: Option<f64> = None;
        let mut expected = Vec::with_capacity(n as usize);
        for k in 1..=n {
            let value = if rng.chance(15) {
                UpdateValue::Unknown
            } else {
                let v = quarter_value(&mut rng);
                if let Some(old) = baseline {
                    let reversed = (v > 0.0 && old > v) || (v < 0.0 && v > old);
                    let crossed =
                        old != 0.0 && v != 0.0 && old.is_sign_positive() != v.is_sign_positive();
                    if reversed {
                        reversals += 1;
                    }
                    if crossed || v == 0.0 {
                        crossings += 1;
                    }
                }
                UpdateValue::Value(v)
            };
            let ts = start + (k * step) as i64;
            update(&path, Timestamp::At(ts), &[value]).unwrap();
            let want = match value {
                UpdateValue::Unknown => {
                    baseline = None;
                    f64::NAN
                }
                UpdateValue::Value(v) => match baseline {
                    None => {
                        baseline = Some(v);
                        f64::NAN
                    }
                    Some(old) => {
                        let rate = model_dcounter_diff(v, old) / step as f64;
                        baseline = Some(v);
                        rate
                    }
                },
            };
            if !want.is_nan() {
                known += 1;
            }
            expected.push(want);
        }
        assert_expected_rows(&path, &expected, &format!("case {case}"));
    }
    assert!(known > 0, "campaign produced no known DCOUNTER rates");
    assert!(
        reversals > 0,
        "campaign produced no DCOUNTER direction reversals"
    );
    assert!(
        crossings > 0,
        "campaign produced no DCOUNTER zero crossings"
    );
}

/// Property 11: `DDERIVE` stores the fractional signed double difference
/// `(new - old) / Δt`, including negative rates; `U` resets the baseline.
#[test]
fn prop_dderive_fractional_signed_differences() {
    let dir = temp_dir("p70_dderive", "cases");
    let mut known = 0u64;
    let mut negative = 0u64;
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 11, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let ds = DataSourceSpec::input("dd", DsType::DDerive, 1_000_000, None, None);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = rng.range(3, 12);
        let mut baseline: Option<f64> = None;
        let mut expected = Vec::with_capacity(n as usize);
        for k in 1..=n {
            let value = if rng.chance(15) {
                UpdateValue::Unknown
            } else {
                UpdateValue::Value(quarter_value(&mut rng))
            };
            let ts = start + (k * step) as i64;
            update(&path, Timestamp::At(ts), &[value]).unwrap();
            let want = match value {
                UpdateValue::Unknown => {
                    baseline = None;
                    f64::NAN
                }
                UpdateValue::Value(v) => match baseline {
                    None => {
                        baseline = Some(v);
                        f64::NAN
                    }
                    Some(old) => {
                        let rate = (v - old) / step as f64;
                        baseline = Some(v);
                        rate
                    }
                },
            };
            if !want.is_nan() {
                known += 1;
                if want < 0.0 {
                    negative += 1;
                }
            }
            expected.push(want);
        }
        assert_expected_rows(&path, &expected, &format!("case {case}"));
    }
    assert!(known > 0, "campaign produced no known DDERIVE rates");
    assert!(negative > 0, "campaign produced no negative DDERIVE rates");
}

/// Evaluates a typed COMPUTE program over two input PDPs (the model is
/// independent of the crate's internal evaluator).
fn model_compute(program: &[ComputeExpression], a: f64, b: f64) -> f64 {
    let mut stack: Vec<f64> = Vec::new();
    for node in program {
        match node {
            ComputeExpression::DataSource(name) => {
                stack.push(if name == "a" { a } else { b });
            }
            ComputeExpression::Constant(v) => stack.push(f64::from(*v)),
            ComputeExpression::Add => {
                let right = stack.pop().unwrap();
                let left = stack.pop().unwrap();
                stack.push(left + right);
            }
            ComputeExpression::Subtract => {
                let right = stack.pop().unwrap();
                let left = stack.pop().unwrap();
                stack.push(left - right);
            }
            ComputeExpression::Multiply => {
                let right = stack.pop().unwrap();
                let left = stack.pop().unwrap();
                stack.push(left * right);
            }
            ComputeExpression::Divide => {
                let right = stack.pop().unwrap();
                let left = stack.pop().unwrap();
                stack.push(left / right);
            }
            ComputeExpression::IsUnknown => {
                let v = stack.pop().unwrap();
                stack.push(f64::from(v.is_nan()));
            }
            ComputeExpression::GreaterThan => {
                let right = stack.pop().unwrap();
                let left = stack.pop().unwrap();
                stack.push(if left.is_nan() || right.is_nan() {
                    f64::NAN
                } else {
                    f64::from(left > right)
                });
            }
            ComputeExpression::If => {
                let otherwise = stack.pop().unwrap();
                let then = stack.pop().unwrap();
                let condition = stack.pop().unwrap();
                stack.push(if condition.is_nan() || condition == 0.0 {
                    otherwise
                } else {
                    then
                });
            }
        }
    }
    stack.pop().unwrap()
}

/// Generates a random valid typed COMPUTE program over `a` and `b`, 1..=19
/// instructions, ending with exactly one stack value.
fn gen_compute_program(rng: &mut Rng) -> Vec<ComputeExpression> {
    let target = rng.range(1, 19) as usize;
    let mut program = Vec::with_capacity(target);
    let push = |rng: &mut Rng| match rng.below(3) {
        0 => ComputeExpression::DataSource("a".into()),
        1 => ComputeExpression::DataSource("b".into()),
        _ => ComputeExpression::Constant(rng.below(41) as i16 - 20),
    };
    program.push(push(rng));
    let mut depth = 1usize;
    while program.len() < target {
        let remaining = target - program.len();
        let can_push = remaining > depth;
        let can_unary = remaining >= depth;
        let can_binary = depth >= 2 && remaining >= depth - 1;
        let can_if = depth >= 3 && remaining >= depth - 2;
        let choices = usize::from(can_push)
            + usize::from(can_unary)
            + usize::from(can_binary)
            + usize::from(can_if);
        let mut pick = rng.below(choices as u64) as usize;
        if can_push {
            if pick == 0 {
                program.push(push(rng));
                depth += 1;
                continue;
            }
            pick -= 1;
        }
        if can_unary {
            if pick == 0 {
                program.push(ComputeExpression::IsUnknown);
                continue;
            }
            pick -= 1;
        }
        if can_binary {
            if pick == 0 {
                program.push(match rng.below(5) {
                    0 => ComputeExpression::Add,
                    1 => ComputeExpression::Subtract,
                    2 => ComputeExpression::Multiply,
                    3 => ComputeExpression::Divide,
                    _ => ComputeExpression::GreaterThan,
                });
                depth -= 1;
                continue;
            }
            pick -= 1;
        }
        debug_assert!(can_if && pick == 0);
        program.push(ComputeExpression::If);
        depth -= 2;
    }
    assert_eq!(depth, 1, "generator must end with one stack value");
    program
}

/// Property 12: a COMPUTE DS stores the evaluation of its random valid
/// COMPUTE program over the earlier input DS PDPs of the same update, including
/// unknown propagation and all supported operators.
#[test]
fn prop_compute_program_matches_model_evaluation() {
    use std::collections::HashSet;

    let dir = temp_dir("p70_compute", "cases");
    let fractional_inputs = [-10.0, -1.5, -0.0, 0.0, 0.25, 1.0, 2.5, 7.0, 100.0];
    let integer_inputs = [-10.0, -1.0, -0.0, 0.0, 1.0, 2.0, 7.0, 100.0];
    let input_pairs = [
        (DsType::Gauge, DsType::Gauge, false),
        (DsType::Absolute, DsType::DDerive, true),
        (DsType::Counter, DsType::DCounter, false),
        (DsType::Derive, DsType::Absolute, false),
    ];
    let mut ops_seen: HashSet<&'static str> = HashSet::new();
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 12, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let program = gen_compute_program(&mut rng);
        let (type_a, type_b, allow_fractional) = input_pairs[(case as usize) % input_pairs.len()];
        let inputs: &[f64] = if allow_fractional {
            &fractional_inputs
        } else {
            &integer_inputs
        };
        for node in &program {
            ops_seen.insert(match node {
                ComputeExpression::DataSource(_) => "source",
                ComputeExpression::Constant(_) => "constant",
                ComputeExpression::Add => "add",
                ComputeExpression::Subtract => "sub",
                ComputeExpression::Multiply => "mul",
                ComputeExpression::Divide => "div",
                ComputeExpression::IsUnknown => "un",
                ComputeExpression::GreaterThan => "gt",
                ComputeExpression::If => "if",
            });
        }
        let spec = CreateSpec {
            path: path.clone(),
            start: Timestamp::At(start),
            step,
            data_sources: vec![
                DataSourceSpec::input("a", type_a, 1_000_000, None, None),
                DataSourceSpec::input("b", type_b, 1_000_000, None, None),
                DataSourceSpec::compute("calc", program.clone()),
            ],
            archives: vec![ArchiveSpec {
                cf: ConsolidationFunction::Average,
                xff: 0.5,
                pdp_per_cdp: 1,
                rows: 100,
            }],
            overwrite: false,
        };
        create_det(&spec).unwrap();
        let n = rng.range(3, 12);
        for k in 1..=n {
            let mut values = Vec::with_capacity(2);
            for _ in 0..2 {
                values.push(if rng.chance(20) {
                    UpdateValue::Unknown
                } else {
                    UpdateValue::Value(inputs[rng.below(inputs.len() as u64) as usize])
                });
            }
            let ts = start + (k * step) as i64;
            update(&path, Timestamp::At(ts), &values).unwrap();
        }
        let st = RrdState::open(&path).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        for row in 1..=n {
            let a = data_cell(&bytes, &st, row, 0);
            let b = data_cell(&bytes, &st, row, 1);
            let got = data_cell(&bytes, &st, row, 2);
            let want = model_compute(&program, a, b);
            assert_approx_eq(got, want, &format!("case {case} row={row}"));
        }
    }
    assert_eq!(
        ops_seen.len(),
        9,
        "campaign did not cover every COMPUTE program instruction: {ops_seen:?}"
    );
}

/// Property 13: all input DS types (including the new types) yield an
/// unknown PDP when the elapsed time exceeds the heartbeat, regardless of
/// the submitted reading.
#[test]
fn prop_new_input_types_heartbeat_exceeded_yields_unknown() {
    let dir = temp_dir("p70_heartbeat", "cases");
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 13, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(2, 60);
        let start = aligned_start(step);
        let heartbeat = rng.range(1, step - 1);
        let ds_type = INPUT_DS_TYPES[(case as usize) % INPUT_DS_TYPES.len()];
        let ds = DataSourceSpec::input("v", ds_type, heartbeat, None, None);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = 5;
        for k in 1..=n {
            let ts = start + (k * step) as i64;
            let value = UpdateValue::Value((k * 7) as f64);
            update(&path, Timestamp::At(ts), &[value]).unwrap();
        }
        assert_expected_rows(&path, &vec![f64::NAN; n as usize], &format!("case {case}"));
    }
}

/// Property 14: min/max bounds apply to the computed rate for every new
/// input DS type: an in-bounds rate is stored, an out-of-bounds rate is
/// replaced by unknown (NaN).
#[test]
fn prop_new_ds_bounds_apply_to_rate() {
    let dir = temp_dir("p70_bounds", "cases");
    let types = [
        DsType::Absolute,
        DsType::Counter,
        DsType::DCounter,
        DsType::DDerive,
    ];
    let mut known = 0u64;
    let mut out_of_bounds = 0u64;
    for case in 0..DS_CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 14, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let step = rng.range(1, 60);
        let start = aligned_start(step);
        let ds_type = types[(case as usize) % types.len()];
        let (min, max) = match rng.below(5) {
            0 => (None, None),
            1 => {
                let lo = rng.below(200) as f64 - 100.0;
                (Some(lo), None)
            }
            2 => {
                let hi = rng.below(200) as f64 - 100.0;
                (None, Some(hi))
            }
            _ => {
                let lo = rng.below(100) as f64 - 100.0;
                let hi = lo + rng.range(1, 100) as f64;
                (Some(lo), Some(hi))
            }
        };
        let ds = DataSourceSpec::input("v", ds_type, 1_000_000, min, max);
        create_det(&spec_single_ds(&path, start, step, ds)).unwrap();
        let n = rng.range(3, 12);
        let mut baseline: Option<f64> = None;
        let mut expected = Vec::with_capacity(n as usize);
        for k in 1..=n {
            let value = if rng.chance(10) {
                UpdateValue::Unknown
            } else {
                let v = if ds_type == DsType::Counter {
                    rng.below(2_001) as f64 - 1_000.0
                } else {
                    quarter_value(&mut rng)
                };
                UpdateValue::Value(v)
            };
            let ts = start + (k * step) as i64;
            update(&path, Timestamp::At(ts), &[value]).unwrap();
            let raw = match value {
                UpdateValue::Unknown => {
                    baseline = None;
                    f64::NAN
                }
                UpdateValue::Value(v) => match ds_type {
                    DsType::Absolute => v / step as f64,
                    DsType::Counter => match baseline {
                        None => {
                            baseline = Some(v);
                            f64::NAN
                        }
                        Some(prev) => {
                            baseline = Some(v);
                            model_counter_diff(v, prev) / step as f64
                        }
                    },
                    DsType::DCounter => match baseline {
                        None => {
                            baseline = Some(v);
                            f64::NAN
                        }
                        Some(old) => {
                            baseline = Some(v);
                            model_dcounter_diff(v, old) / step as f64
                        }
                    },
                    DsType::DDerive => match baseline {
                        None => {
                            baseline = Some(v);
                            f64::NAN
                        }
                        Some(old) => {
                            baseline = Some(v);
                            (v - old) / step as f64
                        }
                    },
                    _ => unreachable!(),
                },
            };
            let want = model_bounds(raw, min, max);
            if !raw.is_nan() && want.is_nan() {
                out_of_bounds += 1;
            }
            if !want.is_nan() {
                known += 1;
            }
            expected.push(want);
        }
        assert_expected_rows(&path, &expected, &format!("case {case}"));
    }
    assert!(known > 0, "campaign produced no in-bounds rates");
    assert!(
        out_of_bounds > 0,
        "campaign produced no out-of-bounds clamped rates"
    );
}
