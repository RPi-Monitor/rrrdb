//! P44 — integration tests for RRA (Round Robin Archive) updates:
//! consolidation of PDPs into CDPs, xff handling, circular ring pointers,
//! ring wrap-around, time jumps (missing periods), and mixed known/unknown
//! values. Includes differential tests against the `rrdtool` oracle.

use std::path::Path;
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    accumulate_pdp, consolidate, push_pdps, ConsolidationFunction, CreateSpec, DataSourceSpec,
    DsType, RraDefInfo, Timestamp, CDP_PDP_CNT, CDP_UNKN_CNT, CDP_VAL, SCRATCH_LEN,
};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p44_it_{tag}"))
}

fn spec(
    path: &Path,
    start: i64,
    step: u64,
    rras: Vec<(ConsolidationFunction, f64, u64, u64)>,
) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources: vec![DataSourceSpec {
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: rras
            .into_iter()
            .map(|(cf, xff, pdp_per_cdp, rows)| rrrdb::ArchiveSpec {
                cf,
                xff,
                pdp_per_cdp,
                rows,
            })
            .collect(),
        overwrite: false,
    }
}

fn rra_info(cf: ConsolidationFunction, pdp_cnt: u64, row_cnt: u64, xff: f64) -> RraDefInfo {
    RraDefInfo {
        cf,
        row_cnt,
        pdp_cnt,
        xff,
    }
}

fn fresh_scratch() -> [f64; SCRATCH_LEN] {
    rrrdb::reset_scratch()
}

/// Runs `rrdtool` and returns stdout, panics on failure.
fn rrdtool(args: &[&str]) -> String {
    let out = Command::new("rrdtool")
        .args(args)
        .output()
        .expect("failed to run rrdtool");
    assert!(
        out.status.success(),
        "rrdtool {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Normalizes `rrdtool fetch` output for locale-independent comparison
/// (comma decimal separator → dot).
fn normalize_fetch(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b','
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            out.push('.');
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Parses `rrdtool fetch` output into (timestamp, value) pairs.
/// Values can be "NaN" or a float in scientific notation.
fn parse_fetch(s: &str) -> Vec<(i64, f64)> {
    let s = normalize_fetch(s);
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty()
            || line.contains("value")
            || line.contains(':') && !line.contains("e+") && !line.contains("e-")
        {
            // Header line like "v" or empty
            if !line.contains(':') {
                continue;
            }
        }
        if let Some((ts, val)) = line.split_once(':') {
            let ts: i64 = ts.trim().parse().unwrap_or(-1);
            let val_str = val.trim();
            let v = if val_str.contains("NaN") || val_str.contains("nan") {
                f64::NAN
            } else {
                val_str.parse::<f64>().unwrap_or(f64::NAN)
            };
            if ts >= 0 {
                out.push((ts, v));
            }
        }
    }
    out
}

// --- One step (pdp_cnt = 1) ---

#[test]
fn one_step_pdp_cnt_1_writes_cdp_immediately() {
    let r = rra_info(ConsolidationFunction::Average, 1, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 1);
    assert_eq!(res.written, vec![42.0]);
    assert_eq!(res.cur_row, 1);
}

#[test]
fn one_step_max_cf_writes_max() {
    let r = rra_info(ConsolidationFunction::Maximum, 1, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 1);
    assert_eq!(res.written, vec![42.0]);
}

// --- Several steps (pdp_cnt = 1, multiple steps at once) ---

#[test]
fn several_steps_pdp_cnt_1_writes_multiple_cdps() {
    let r = rra_info(ConsolidationFunction::Average, 1, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 5);
    assert_eq!(res.written, vec![42.0; 5]);
    assert_eq!(res.cur_row, 5);
}

// --- Exactly at archive boundary (pdp_cnt = N, exactly N steps) ---

#[test]
fn exactly_pdp_cnt_steps_consolidates_one_cdp() {
    let r = rra_info(ConsolidationFunction::Average, 3, 10, 0.5);
    // Push 3 PDPs of 10, 20, 30 → CDP = (10+20+30)/3 = 20
    let s0 = fresh_scratch();
    let res = push_pdps(&r, &s0, 0, 10.0, 1);
    let res = push_pdps(&r, &res.scratch, res.cur_row, 20.0, 1);
    let res = push_pdps(&r, &res.scratch, res.cur_row, 30.0, 1);
    assert_eq!(res.written, vec![20.0]);
    assert_eq!(res.cur_row, 1);
    assert_eq!(
        res.scratch[CDP_PDP_CNT], 0.0,
        "scratch reset after consolidation"
    );
}

#[test]
fn one_step_below_pdp_cnt_does_not_consolidate() {
    let r = rra_info(ConsolidationFunction::Average, 3, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, 10.0, 2);
    assert!(res.written.is_empty());
    assert_eq!(res.cur_row, 0);
    assert_eq!(res.scratch[CDP_PDP_CNT], 2.0);
}

// --- Ring wrap-around (cur_row reaches row_cnt) ---

#[test]
fn ring_wraps_around_at_row_cnt() {
    let r = rra_info(ConsolidationFunction::Average, 1, 3, 0.5);
    // Start at cur_row = 2 (last row), push 2 steps → writes at 2, then 0 (wrap).
    let res = push_pdps(&r, &fresh_scratch(), 2, 42.0, 2);
    assert_eq!(res.written, vec![42.0, 42.0]);
    assert_eq!(res.cur_row, 1, "2 → 0 (wrap) → 1");
}

#[test]
fn ring_full_rotation_returns_to_start() {
    let r = rra_info(ConsolidationFunction::Average, 1, 5, 0.5);
    // Push exactly row_cnt steps → cur_row back to 0.
    let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 5);
    assert_eq!(res.written.len(), 5);
    assert_eq!(res.cur_row, 0, "full rotation returns to 0");
}

// --- Time jump (missing periods → unknown intermediate PDPs) ---

#[test]
fn time_jump_pushes_unknown_pdps_for_intermediate_steps() {
    // pdp_cnt = 2, xff = 0.5: a jump of 5 steps with NaN PDPs →
    // 2 CDPs written (both NaN since 2/2 unknowns > 0.5), 1 PDP left over.
    let r = rra_info(ConsolidationFunction::Average, 2, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, f64::NAN, 5);
    assert_eq!(res.written.len(), 2);
    assert!(res.written[0].is_nan());
    assert!(res.written[1].is_nan());
    assert_eq!(res.cur_row, 2);
    assert_eq!(res.scratch[CDP_PDP_CNT], 1.0);
}

#[test]
fn time_jump_with_known_pdp_consolidates_known_cdps() {
    // pdp_cnt = 1: a jump of 3 steps with known PDP 42 → 3 CDPs of 42.
    let r = rra_info(ConsolidationFunction::Average, 1, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 3);
    assert_eq!(res.written, vec![42.0, 42.0, 42.0]);
    assert_eq!(res.cur_row, 3);
}

// --- Mixed U and known values ---

#[test]
fn mixed_known_unknown_within_xff_consolidates() {
    // pdp_cnt = 4, xff = 0.5: 1 unknown + 3 known (20 each) →
    // unkn/total = 1/4 = 0.25 ≤ 0.5 → AVERAGE = 60/3 = 20
    let r = rra_info(ConsolidationFunction::Average, 4, 10, 0.5);
    let s0 = fresh_scratch();
    let res = push_pdps(&r, &s0, 0, f64::NAN, 1);
    let res = push_pdps(&r, &res.scratch, res.cur_row, 20.0, 3);
    assert_eq!(res.written, vec![20.0]);
}

#[test]
fn mixed_known_unknown_exceeding_xff_writes_nan() {
    // pdp_cnt = 4, xff = 0.5: 3 unknown + 1 known → unkn/total = 3/4 = 0.75 > 0.5 → NaN
    let r = rra_info(ConsolidationFunction::Average, 4, 10, 0.5);
    let s0 = fresh_scratch();
    let res = push_pdps(&r, &s0, 0, f64::NAN, 3);
    let res = push_pdps(&r, &res.scratch, res.cur_row, 20.0, 1);
    assert_eq!(res.written.len(), 1);
    assert!(res.written[0].is_nan());
}

#[test]
fn xff_at_exact_boundary_is_known() {
    // pdp_cnt = 2, xff = 0.5: 1 unknown + 1 known → 1/2 = 0.5, NOT > 0.5 → known.
    let r = rra_info(ConsolidationFunction::Average, 2, 10, 0.5);
    let s0 = fresh_scratch();
    let res = push_pdps(&r, &s0, 0, f64::NAN, 1);
    let res = push_pdps(&r, &res.scratch, res.cur_row, 30.0, 1);
    assert_eq!(res.written, vec![30.0], "xff boundary: 0.5 is not > 0.5");
}

// --- All four consolidation functions ---

#[test]
fn consolidate_average_max_min_last() {
    let r_avg = rra_info(ConsolidationFunction::Average, 3, 10, 0.5);
    let r_max = rra_info(ConsolidationFunction::Maximum, 3, 10, 0.5);
    let r_min = rra_info(ConsolidationFunction::Minimum, 3, 10, 0.5);
    let r_last = rra_info(ConsolidationFunction::Last, 3, 10, 0.5);

    for (r, expected) in [
        (&r_avg, 20.0),  // (10+20+30)/3
        (&r_max, 30.0),  // max(10,20,30)
        (&r_min, 10.0),  // min(10,20,30)
        (&r_last, 30.0), // last = 30
    ] {
        let s0 = fresh_scratch();
        let res = push_pdps(r, &s0, 0, 10.0, 1);
        let res = push_pdps(r, &res.scratch, res.cur_row, 20.0, 1);
        let res = push_pdps(r, &res.scratch, res.cur_row, 30.0, 1);
        assert_eq!(res.written, vec![expected], "cf={:?}", r.cf);
    }
}

// --- accumulate_pdp / consolidate direct tests ---

#[test]
fn accumulate_then_consolidate_round_trip() {
    let mut s = fresh_scratch();
    s = accumulate_pdp(ConsolidationFunction::Average, &s, 10.0);
    s = accumulate_pdp(ConsolidationFunction::Average, &s, 20.0);
    assert_eq!(s[CDP_VAL], 30.0);
    assert_eq!(s[CDP_UNKN_CNT], 0.0);
    assert_eq!(s[CDP_PDP_CNT], 2.0);
    let cdp = consolidate(ConsolidationFunction::Average, &s, 2, 0.5);
    assert_eq!(cdp, 15.0);
}

// --- Differential tests with rrdtool oracle ---
// base = -3000: a multiple of 30 (pdp_cnt=3 × step=10) in the past, so
// rrdtool create --start accepts it and fetch timestamps align naturally.

#[test]
fn differential_single_update_pdp_cnt_1() {
    let dir = temp_dir("diff_single");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:42", base + 10),
    ]);

    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 20).to_string(),
    ]);
    let rows = parse_fetch(&fetch);
    let v = rows
        .iter()
        .find(|(ts, _)| *ts == base + 10)
        .map(|(_, v)| *v);
    assert_eq!(v, Some(42.0), "oracle fetch: {rows:?}");

    // Our side: same update
    let r = rra_info(ConsolidationFunction::Average, 1, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, 42.0, 1);
    assert_eq!(res.written, vec![42.0], "our CDP matches oracle");
}

#[test]
fn differential_multiple_updates_pdp_cnt_1() {
    let dir = temp_dir("diff_multi");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    for (i, v) in [10.0, 20.0, 30.0].iter().enumerate() {
        rrdtool(&[
            "update",
            oracle.to_str().unwrap(),
            &format!("{}:{}", base + 10 * (i as i64 + 1), v),
        ]);
    }

    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 40).to_string(),
    ]);
    let rows = parse_fetch(&fetch);

    // Our side: push 3 PDPs one at a time
    let r = rra_info(ConsolidationFunction::Average, 1, 10, 0.5);
    let mut scratch = fresh_scratch();
    let mut cur_row = 0u64;
    let mut our_cdps = Vec::new();
    for v in [10.0, 20.0, 30.0] {
        let res = push_pdps(&r, &scratch, cur_row, v, 1);
        scratch = res.scratch;
        cur_row = res.cur_row;
        our_cdps.extend(res.written);
    }
    assert_eq!(our_cdps, vec![10.0, 20.0, 30.0]);

    let v10 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 10)
        .map(|(_, v)| *v);
    let v20 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 20)
        .map(|(_, v)| *v);
    let v30 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 30)
        .map(|(_, v)| *v);
    assert_eq!(
        (v10, v20, v30),
        (Some(10.0), Some(20.0), Some(30.0)),
        "oracle fetch: {rows:?}"
    );
}

#[test]
fn differential_pdp_cnt_3_average() {
    let dir = temp_dir("diff_pdp3");
    let base = 1_699_999_980i64; // multiple of 30 → CDP timestamps align on base+30, base+60, ...
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:3:10",
    ]);
    for (i, v) in [10.0, 20.0, 30.0, 40.0, 50.0, 60.0].iter().enumerate() {
        rrdtool(&[
            "update",
            oracle.to_str().unwrap(),
            &format!("{}:{}", base + 10 * (i as i64 + 1), v),
        ]);
    }

    // Fetch at resolution 30 (the RRA step).
    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 70).to_string(),
        "--resolution",
        "30",
    ]);
    let rows = parse_fetch(&fetch);

    // Our side: pdp_cnt=3, push 6 PDPs → 2 CDPs: (10+20+30)/3=20, (40+50+60)/3=50
    let r = rra_info(ConsolidationFunction::Average, 3, 10, 0.5);
    let mut scratch = fresh_scratch();
    let mut cur_row = 0u64;
    let mut our_cdps = Vec::new();
    for v in [10.0, 20.0, 30.0, 40.0, 50.0, 60.0] {
        let res = push_pdps(&r, &scratch, cur_row, v, 1);
        scratch = res.scratch;
        cur_row = res.cur_row;
        our_cdps.extend(res.written);
    }
    assert_eq!(our_cdps, vec![20.0, 50.0]);

    // Oracle: CDP at base+30 must be 20, at base+60 must be 50.
    let v30 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 30)
        .map(|(_, v)| *v);
    let v60 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 60)
        .map(|(_, v)| *v);
    assert_eq!(v30, Some(20.0), "oracle CDP at base+30: {rows:?}");
    assert_eq!(v60, Some(50.0), "oracle CDP at base+60: {rows:?}");
}

#[test]
fn differential_unknown_update_writes_nan() {
    let dir = temp_dir("diff_unan");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:U", base + 10),
    ]);

    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 20).to_string(),
    ]);
    let rows = parse_fetch(&fetch);
    let v = rows
        .iter()
        .find(|(ts, _)| *ts == base + 10)
        .map(|(_, v)| *v);
    assert!(
        v.is_some_and(|v| v.is_nan()),
        "oracle must show NaN for U, got {rows:?}"
    );

    // Our side: push one NaN PDP with pdp_cnt=1, xff=0.5 → unkn/total = 1/1 = 1.0 > 0.5 → NaN
    let r = rra_info(ConsolidationFunction::Average, 1, 10, 0.5);
    let res = push_pdps(&r, &fresh_scratch(), 0, f64::NAN, 1);
    assert_eq!(res.written.len(), 1);
    assert!(res.written[0].is_nan(), "our CDP must be NaN for U");
}

#[test]
fn differential_ring_wraparound() {
    let dir = temp_dir("diff_wrap");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");

    // rows = 3, pdp_cnt = 1: after 5 updates the ring wraps around.
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:3",
    ]);
    for (i, v) in [1.0, 2.0, 3.0, 4.0, 5.0].iter().enumerate() {
        rrdtool(&[
            "update",
            oracle.to_str().unwrap(),
            &format!("{}:{}", base + 10 * (i as i64 + 1), v),
        ]);
    }

    // Our side: push 5 PDPs into a ring of 3 rows starting at cur_row=0.
    let r = rra_info(ConsolidationFunction::Average, 1, 3, 0.5);
    let mut scratch = fresh_scratch();
    let mut cur_row = 0u64;
    let mut all_written = Vec::new();
    for v in [1.0, 2.0, 3.0, 4.0, 5.0] {
        let res = push_pdps(&r, &scratch, cur_row, v, 1);
        scratch = res.scratch;
        cur_row = res.cur_row;
        all_written.extend(res.written);
    }
    assert_eq!(all_written, vec![1.0, 2.0, 3.0, 4.0, 5.0]);
    assert_eq!(cur_row, 2, "5 writes into ring of 3: 0→1→2→0→1→2");

    // Oracle: after wrap, the ring holds 3, 4, 5 (1 and 2 were overwritten).
    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 60).to_string(),
    ]);
    let rows = parse_fetch(&fetch);
    let oracle_vals: Vec<f64> = rows
        .iter()
        .filter(|(_, v)| !v.is_nan())
        .map(|(_, v)| *v)
        .collect();
    assert_eq!(
        oracle_vals,
        vec![3.0, 4.0, 5.0],
        "oracle ring after wrap holds only last 3: {rows:?}"
    );
}

#[test]
fn differential_time_jump_creates_unknown_gap() {
    let dir = temp_dir("diff_jump");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:20",
    ]);
    // Update at base+10 with 42, then jump to base+50 with 84 (gap of 40s = 4 steps)
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:42", base + 10),
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:84", base + 50),
    ]);

    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 60).to_string(),
    ]);
    let rows = parse_fetch(&fetch);

    // Our side: first update pushes 1 PDP (42), second pushes 4 PDPs (84).
    let r = rra_info(ConsolidationFunction::Average, 1, 20, 0.5);
    let mut scratch = fresh_scratch();
    let mut cur_row = 0u64;
    let mut all_written = Vec::new();
    let res = push_pdps(&r, &scratch, cur_row, 42.0, 1);
    scratch = res.scratch;
    cur_row = res.cur_row;
    all_written.extend(res.written);
    let res = push_pdps(&r, &scratch, cur_row, 84.0, 4);
    all_written.extend(res.written);

    assert_eq!(all_written, vec![42.0, 84.0, 84.0, 84.0, 84.0]);

    // Oracle: base+10 must be 42, base+50 must be 84.
    let v10 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 10)
        .map(|(_, v)| *v);
    let v50 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 50)
        .map(|(_, v)| *v);
    assert_eq!(v10, Some(42.0), "oracle base+10: {rows:?}");
    assert_eq!(v50, Some(84.0), "oracle base+50: {rows:?}");
}

#[test]
fn differential_max_cf() {
    let dir = temp_dir("diff_max");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:MAX:0.5:3:10",
    ]);
    for (i, v) in [10.0, 42.0, 5.0].iter().enumerate() {
        rrdtool(&[
            "update",
            oracle.to_str().unwrap(),
            &format!("{}:{}", base + 10 * (i as i64 + 1), v),
        ]);
    }

    // Our side: pdp_cnt=3, MAX → max(10, 42, 5) = 42
    let r = rra_info(ConsolidationFunction::Maximum, 3, 10, 0.5);
    let mut scratch = fresh_scratch();
    let mut cur_row = 0u64;
    let mut cdps = Vec::new();
    for v in [10.0, 42.0, 5.0] {
        let res = push_pdps(&r, &scratch, cur_row, v, 1);
        scratch = res.scratch;
        cur_row = res.cur_row;
        cdps.extend(res.written);
    }
    assert_eq!(cdps, vec![42.0]);

    // Oracle: fetch MAX at resolution 30 → CDP at base+30 must be 42.
    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "MAX",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 40).to_string(),
        "--resolution",
        "30",
    ]);
    let rows = parse_fetch(&fetch);
    let v30 = rows
        .iter()
        .find(|(ts, _)| *ts == base + 30)
        .map(|(_, v)| *v);
    assert_eq!(v30, Some(42.0), "oracle MAX CDP at base+30: {rows:?}");
}

// --- End-to-end through RrdState (create + read + push) ---

#[test]
fn end_to_end_create_then_push_pdps() {
    let dir = temp_dir("e2e");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();

    let st = rrrdb::RrdState::open(&path).unwrap();
    assert_eq!(st.rra_defs.len(), 1);
    assert_eq!(st.rra_defs[0].pdp_cnt, 1);
    assert_eq!(st.rra_defs[0].row_cnt, 10);
    assert_eq!(st.rra_ptrs, vec![0]);

    // Push 3 PDPs through the RRA
    let r = &st.rra_defs[0];
    let mut scratch = st.cdp_preps[0].scratch;
    let mut cur_row = st.rra_ptrs[0];
    let mut cdps = Vec::new();
    for v in [10.0, 20.0, 30.0] {
        let res = push_pdps(r, &scratch, cur_row, v, 1);
        scratch = res.scratch;
        cur_row = res.cur_row;
        cdps.extend(res.written);
    }
    assert_eq!(cdps, vec![10.0, 20.0, 30.0]);
    assert_eq!(cur_row, 3);
}

#[test]
fn end_to_end_multi_rra_push() {
    let dir = temp_dir("e2e_multi");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    // Two RRAs: pdp_cnt=1 rows=10, pdp_cnt=3 rows=5
    rrrdb::create(&spec(
        &path,
        base,
        10,
        vec![
            (ConsolidationFunction::Average, 0.5, 1, 10),
            (ConsolidationFunction::Maximum, 0.5, 3, 5),
        ],
    ))
    .unwrap();

    let st = rrrdb::RrdState::open(&path).unwrap();
    assert_eq!(st.rra_defs.len(), 2);

    // Push 3 PDPs (10, 20, 30) into both RRAs
    let mut scratch0 = st.cdp_preps[0].scratch; // DS0, RRA0
    let mut scratch1 = st.cdp_preps[1].scratch; // DS0, RRA1
    let mut row0 = st.rra_ptrs[0];
    let mut row1 = st.rra_ptrs[1];
    let mut cdps0 = Vec::new();
    let mut cdps1 = Vec::new();
    for v in [10.0, 20.0, 30.0] {
        let r0 = push_pdps(&st.rra_defs[0], &scratch0, row0, v, 1);
        scratch0 = r0.scratch;
        row0 = r0.cur_row;
        cdps0.extend(r0.written);
        let r1 = push_pdps(&st.rra_defs[1], &scratch1, row1, v, 1);
        scratch1 = r1.scratch;
        row1 = r1.cur_row;
        cdps1.extend(r1.written);
    }
    // RRA0 (pdp_cnt=1): 3 CDPs
    assert_eq!(cdps0, vec![10.0, 20.0, 30.0]);
    assert_eq!(row0, 3);
    // RRA1 (pdp_cnt=3, MAX): 1 CDP = max(10,20,30) = 30
    assert_eq!(cdps1, vec![30.0]);
    assert_eq!(row1, 1);
}
