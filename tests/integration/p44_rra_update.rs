//! P44 — integration tests for RRA (Round Robin Archive) updates:
//! consolidation of PDPs into CDPs (rrdtool 1.11.0 `update_cdp` semantics),
//! xff handling, circular ring pointers, ring wrap-around, time jumps, and
//! mixed known/unknown values. Includes differential tests against the
//! `rrdtool` oracle.

use crate::common::{assert_approx_eq, create_det, parse_fetch, rrdtool, spec_with_rras, temp_dir};
use rrrdb::{ConsolidationFunction, DataSourceSpec, DsType, RrdState, Timestamp, UpdateValue};

// --- start_pdp_offset / rra_step_cnt / update_cdp / set_bulk_values ---
// P64 A10/TA-3: the direct tests of these pure functions were trimmed from
// this file — they duplicated the `src/rra.rs` unit tests. Only the
// end-to-end ring tests below (through the public `update()`) remain here.

// --- End-to-end through update(): ring contents ---

/// Reads the ring value of `rra_idx`, `row`, `ds_idx` from the file bytes.
fn ring_value(st: &RrdState, bytes: &[u8], rra_idx: usize, row: usize, ds_idx: usize) -> f64 {
    let ds_cnt = st.ds_defs.len();
    let mut base = st.layout.data_off;
    for r in &st.rra_defs[..rra_idx] {
        base += r.row_cnt as usize * ds_cnt * 8;
    }
    let off = base + (row * ds_cnt + ds_idx) * 8;
    f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap())
}

// P64 A10/TA-5: `e2e_single_update_pdp_cnt_1_writes_row_1` was trimmed here —
// the single-update scenario has one public-API copy in p45
// (`e2e_single_update_pdp_cnt_1`), which additionally asserts the pdp_prep
// state. The ring-focused scenarios below stay in this file.

#[test]
fn e2e_ring_wraparound() {
    let dir = temp_dir("p44_it", "e2e_wrap");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    create_det(&spec_with_rras(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 3)],
    ))
    .unwrap();
    for (i, v) in [1.0, 2.0, 3.0, 4.0, 5.0].iter().enumerate() {
        rrrdb::update(
            &path,
            Timestamp::At(base + 10 * (i as i64 + 1)),
            &[UpdateValue::Value(*v)],
        )
        .unwrap();
    }
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![2]); // 5 writes into ring of 3
    let bytes = std::fs::read(&path).unwrap();
    // advance-before-write: rows 1,2,0,1,2 got 1,2,3,4,5 → row0=3, row1=4, row2=5
    assert_eq!(ring_value(&st, &bytes, 0, 0, 0), 3.0);
    assert_eq!(ring_value(&st, &bytes, 0, 1, 0), 4.0);
    assert_eq!(ring_value(&st, &bytes, 0, 2, 0), 5.0);
}

#[test]
fn e2e_time_jump_writes_one_cdp_per_step() {
    let dir = temp_dir("p44_it", "e2e_jump");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    create_det(&spec_with_rras(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 20)],
    ))
    .unwrap();
    // Jump base → base+50: 5 steps, all carrying the same pdp_temp.
    rrrdb::update(&path, Timestamp::At(base + 50), &[UpdateValue::Value(7.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![5]);
    let bytes = std::fs::read(&path).unwrap();
    for row in 1..=5usize {
        assert_eq!(ring_value(&st, &bytes, 0, row, 0), 7.0, "row {row}");
    }
}

#[test]
fn e2e_pdp_cnt_3_consolidates_at_window_boundary() {
    let dir = temp_dir("p44_it", "e2e_pdp3");
    let path = dir.path().join("x.rrd");
    // base is a multiple of 30 → proc_pdp_cnt % 3 == 0 → start_off = 3.
    let base = 1_699_999_980i64;
    create_det(&spec_with_rras(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 3, 10)],
    ))
    .unwrap();
    rrrdb::update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(10.0)]).unwrap();
    rrrdb::update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(20.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![0], "no CDP before the window completes");
    rrrdb::update(&path, Timestamp::At(base + 30), &[UpdateValue::Value(30.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![1]);
    let bytes = std::fs::read(&path).unwrap();
    assert_approx_eq(ring_value(&st, &bytes, 0, 1, 0), 20.0, "CDP = (10+20+30)/3");
}

#[test]
fn e2e_multi_ds_multi_rra_rra_major_cdp() {
    let dir = temp_dir("p44_it", "e2e_multi");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    let mut s = spec_with_rras(
        &path,
        base,
        10,
        vec![
            (ConsolidationFunction::Average, 0.5, 1, 10),
            (ConsolidationFunction::Maximum, 0.5, 2, 5),
        ],
    );
    s.data_sources.push(DataSourceSpec {
        name: "w".into(),
        ds_type: DsType::Gauge,
        heartbeat: 600,
        min: None,
        max: None,
    });
    create_det(&s).unwrap();

    // 2 steps elapsed in one update.
    rrrdb::update(
        &path,
        Timestamp::At(base + 20),
        &[UpdateValue::Value(10.0), UpdateValue::Value(99.0)],
    )
    .unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![2, 1]);
    // cdp_preps are RRA-major: idx = rra_idx * ds_cnt + ds_idx.
    assert_eq!(st.cdp_preps.len(), 4);
    let bytes = std::fs::read(&path).unwrap();
    // RRA0 (pdp_cnt=1): rows 1,2 hold 10/99 per DS.
    assert_eq!(ring_value(&st, &bytes, 0, 1, 0), 10.0);
    assert_eq!(ring_value(&st, &bytes, 0, 1, 1), 99.0);
    assert_eq!(ring_value(&st, &bytes, 0, 2, 0), 10.0);
    // RRA1 (MAX, pdp_cnt=2): 1 CDP at row 1 = max(10,10)=10 / max(99,99)=99.
    assert_approx_eq(ring_value(&st, &bytes, 1, 1, 0), 10.0, "RRA1 DS0");
    assert_approx_eq(ring_value(&st, &bytes, 1, 1, 1), 99.0, "RRA1 DS1");
}

// --- Differential tests with the rrdtool oracle ---
// P64 A10/TA-4 (marked, not trimmed): these per-step differentials are
// subsumed by the systematic P50 suite (p50_differential.rs); they are kept
// as P44-step regression tests.

/// Parsed `rrdtool fetch` rows: (timestamp, value) pairs.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
type FetchRows = Vec<(i64, f64)>;

/// Creates the same file with rrdtool and rrrdb, applies the same updates
/// to both, and compares the parsed fetch rows.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_fetch(
    tag: &str,
    base: i64,
    step: u64,
    rra_defs: &[&str],
    updates: &[(i64, &str)],
    cf: &str,
    resolution: u64,
) -> (FetchRows, FetchRows) {
    let dir = temp_dir("p44_it", tag);
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");
    let base_s = base.to_string();
    let step_s = step.to_string();
    let mut args = vec![
        "create",
        oracle.to_str().unwrap(),
        "--step",
        &step_s,
        "--start",
        &base_s,
        "DS:v:GAUGE:600:U:U",
    ];
    for r in rra_defs {
        args.push(r);
    }
    rrdtool(&args);
    let rras: Vec<(ConsolidationFunction, f64, u64, u64)> = rra_defs
        .iter()
        .map(|s| {
            let parts: Vec<&str> = s.split(':').collect();
            let cf = match parts[1] {
                "AVERAGE" => ConsolidationFunction::Average,
                "MAX" => ConsolidationFunction::Maximum,
                "MIN" => ConsolidationFunction::Minimum,
                "LAST" => ConsolidationFunction::Last,
                other => panic!("unknown CF {other}"),
            };
            (
                cf,
                parts[2].parse().unwrap(),
                parts[3].parse().unwrap(),
                parts[4].parse().unwrap(),
            )
        })
        .collect();
    create_det(&spec_with_rras(&ours, base, step, rras)).unwrap();
    for (ts, val) in updates {
        rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{val}")]);
        let uv = if *val == "U" {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(val.parse().unwrap())
        };
        rrrdb::update(&ours, Timestamp::At(*ts), &[uv]).unwrap();
    }
    let end = base + (updates.len() as i64 + 2) * step as i64;
    let end_s = end.to_string();
    let res_s = resolution.to_string();
    let of = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        cf,
        "--start",
        &base_s,
        "--end",
        &end_s,
        "--resolution",
        &res_s,
    ]);
    let mf = rrdtool(&[
        "fetch",
        ours.to_str().unwrap(),
        cf,
        "--start",
        &base_s,
        "--end",
        &end_s,
        "--resolution",
        &res_s,
    ]);
    (parse_fetch(&of), parse_fetch(&mf))
}

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn assert_fetch_eq(oracle: &[(i64, f64)], ours: &[(i64, f64)], ctx: &str) {
    assert_eq!(oracle.len(), ours.len(), "{ctx}: row count mismatch");
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts, "{ctx}: timestamp mismatch");
        assert_approx_eq(*ov, *mv, &format!("{ctx} ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_pdp_cnt_3_average() {
    let base = 1_699_999_980i64; // multiple of 30 → CDP windows align on base+30, +60, ...
    let (o, m) = differential_fetch(
        "diff_pdp3",
        base,
        10,
        &["RRA:AVERAGE:0.5:3:10"],
        &[
            (base + 10, "10"),
            (base + 20, "20"),
            (base + 30, "30"),
            (base + 40, "40"),
            (base + 50, "50"),
            (base + 60, "60"),
        ],
        "AVERAGE",
        30,
    );
    assert_fetch_eq(&o, &m, "pdp_cnt=3 AVERAGE");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_max_cf() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_max",
        base,
        10,
        &["RRA:MAX:0.5:3:10"],
        &[
            (base + 10, "10"),
            (base + 20, "42"),
            (base + 30, "5"),
            (base + 40, "100"),
            (base + 50, "1"),
            (base + 60, "50"),
        ],
        "MAX",
        30,
    );
    assert_fetch_eq(&o, &m, "MAX");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_min_and_last_cf() {
    let base = 1_699_999_980i64;
    for cf in ["MIN", "LAST"] {
        let (o, m) = differential_fetch(
            &format!("diff_{cf}"),
            base,
            10,
            &[&format!("RRA:{cf}:0.5:2:10")],
            &[
                (base + 10, "10"),
                (base + 20, "42"),
                (base + 30, "5"),
                (base + 40, "100"),
            ],
            cf,
            20,
        );
        assert_fetch_eq(&o, &m, cf);
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_unknown_mixed_with_known() {
    // pdp_cnt=4, xff=0.5: 1 unknown + 3 known → 1/4 ≤ 0.5 → known CDP;
    // 3 unknown + 1 known → 3/4 > 0.5 → NaN CDP.
    // base must be a multiple of 40 (pdp_cnt=4 × step=10) for CDP alignment.
    let base = 1_699_999_920i64;
    let (o, m) = differential_fetch(
        "diff_xff",
        base,
        10,
        &["RRA:AVERAGE:0.5:4:10"],
        &[
            (base + 10, "U"),
            (base + 20, "20"),
            (base + 30, "20"),
            (base + 40, "20"), // CDP 1: 1 unkn / 4 → known 20
            (base + 50, "U"),
            (base + 60, "U"),
            (base + 70, "U"),
            (base + 80, "30"), // CDP 2: 3 unkn / 4 > 0.5 → NaN
        ],
        "AVERAGE",
        40,
    );
    assert_fetch_eq(&o, &m, "xff mixed");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_time_jump_gap() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_jump",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:20"],
        &[(base + 10, "42"), (base + 50, "84")],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "time jump");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_ring_wraparound() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_wrap",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:3"],
        &[
            (base + 10, "1"),
            (base + 20, "2"),
            (base + 30, "3"),
            (base + 40, "4"),
            (base + 50, "5"),
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "wraparound");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_multi_rra() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_multi",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10", "RRA:AVERAGE:0.5:3:5"],
        &[
            (base + 10, "10"),
            (base + 20, "20"),
            (base + 30, "30"),
            (base + 40, "40"),
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "multi-RRA (fetch at step resolution)");
    // Also compare at the second RRA's resolution.
    let (o, m) = differential_fetch(
        "diff_multi30",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10", "RRA:AVERAGE:0.5:3:5"],
        &[
            (base + 10, "10"),
            (base + 20, "20"),
            (base + 30, "30"),
            (base + 40, "40"),
        ],
        "AVERAGE",
        30,
    );
    assert_fetch_eq(&o, &m, "multi-RRA (fetch at 30s resolution)");
}
