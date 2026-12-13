//! P70 — property-based tests over the public API (PLAN.md Jalon 7 —
//! hardening; STRATEGIE_TESTS.md §4.D): structural invariants of the RRD
//! model checked on generated inputs, not just "does not panic".
//!
//! Deterministic std-only PRNG (xorshift64*): the fixed seeds make every run
//! generate exactly the same cases on every target width (including the
//! i686 proxy of ADR-013) — no external crate, no wall-clock dependence, so
//! a failure is always reproducible from the case number in the panic
//! message.

use std::path::Path;

use crate::common::{create_det, temp_dir};
use rrrdb::{
    create, update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Error,
    RrdState, Timestamp, UpdateValue,
};

/// Number of generated cases per property.
const CASES: u64 = 200;

/// Base seed; each property mixes in its own tag so every property gets an
/// independent stream.
const BASE_SEED: u64 = 0x9E37_79B9_7F4A_7C15;

/// xorshift64* PRNG: deterministic, std-only, identical on all targets.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed | 1) // a zero state would stay zero forever
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `[0, n)`.
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// Uniform in `[lo, hi]`, inclusive.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    /// True with probability `pct / 100`.
    fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

/// Per-case seed: stable across runs and target widths.
fn case_seed(prop_tag: u64, case: u64) -> u64 {
    BASE_SEED
        ^ prop_tag.wrapping_mul(0xA076_1D64_78BD_642F)
        ^ case.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

const CFS: [ConsolidationFunction; 4] = [
    ConsolidationFunction::Average,
    ConsolidationFunction::Maximum,
    ConsolidationFunction::Minimum,
    ConsolidationFunction::Last,
];

/// Generates a valid `CreateSpec` (small dimensions so the property loops
/// stay fast) targeting `path`; returns it with its `start` timestamp.
fn gen_spec(rng: &mut Rng, path: &Path) -> (CreateSpec, i64) {
    let start = 1_700_000_000 + rng.below(100_000) as i64;
    let ds_cnt = rng.range(1, 3);
    let mut data_sources = Vec::with_capacity(ds_cnt as usize);
    for i in 0..ds_cnt {
        let ds_type = if rng.chance(50) {
            DsType::Gauge
        } else {
            DsType::Derive
        };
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
        data_sources.push(DataSourceSpec {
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
                    // Finite integer in [-1000, 1000]: DERIVE only accepts
                    // integers (P102), GAUGE accepts them too.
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

/// Property 1 (STRATEGIE_TESTS.md §4.D): a file encoded by `create` then
/// decoded by `RrdState::open` preserves the whole representable structure.
#[test]
fn prop_create_then_read_preserves_structure() {
    let dir = temp_dir("p70_prop1", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(1, case));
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
            assert_eq!(got.name, want.name, "{ctx}");
            assert_eq!(got.ds_type, want.ds_type, "{ctx}");
            assert_eq!(got.heartbeat, want.heartbeat, "{ctx}");
            assert_eq!(got.min, want.min, "{ctx}");
            assert_eq!(got.max, want.max, "{ctx}");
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
        let mut rng = Rng::new(case_seed(2, case));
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

/// Property 3 (STRATEGIE_TESTS.md §4.D): a valid update never changes the
/// number of rows of any RRA nor the total file size.
#[test]
fn prop_updates_preserve_row_counts_and_file_size() {
    let dir = temp_dir("p70_prop3", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(3, case));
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

/// Property 4 (STRATEGIE_TESTS.md §4.D): `last_up` never regresses after a
/// valid update, and an update at or before `last_up` is rejected without
/// modifying the file.
#[test]
fn prop_last_up_is_monotonic_and_stale_updates_are_rejected() {
    let dir = temp_dir("p70_prop4", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(4, case));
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

/// Property 5 (STRATEGIE_TESTS.md §4.D): an `U` (unknown) never silently
/// becomes zero — a file updated only with `Unknown` keeps every ring cell
/// at NaN.
#[test]
fn prop_unknown_never_becomes_zero_in_ring_data() {
    let dir = temp_dir("p70_prop5", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(5, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        let (mut spec, start) = gen_spec(&mut rng, &path);
        // Single GAUGE DS: the ring cells map 1:1 to the submitted values.
        spec.data_sources = vec![DataSourceSpec {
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

/// Property 6 (STRATEGIE_TESTS.md §4.D): the layout is consistent with the
/// actual file — section offsets strictly ordered, file size == `total_len`,
/// and `data_off + Σ rows·ds_cnt·8 == total_len`.
#[test]
fn prop_layout_offsets_are_ordered_and_sizes_consistent() {
    let dir = temp_dir("p70_prop6", "cases");
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(6, case));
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
