//! P42 — integration tests for PDP computation, end-to-end through the
//! public API (`create` + `update` + `RrdState::open`), plus differential
//! comparison with the `rrdtool` oracle on GAUGE/DERIVE, heartbeat,
//! min/max, unknown values, and partial (non-aligned) intervals.
//!
//! The oracle semantics (rrdtool 1.11.0) verified here:
//! - `pdp_new = rate * interval`; for GAUGE `rate = value`, for DERIVE
//!   `rate = (value - last_ds) / interval`;
//! - min/max bounds are checked on the **rate**;
//! - `interval > heartbeat` → unknown PDP, but `last_ds` is still updated;
//! - PDP steps are aligned to absolute epoch multiples of `step`, so a
//!   non-aligned `last_up` splits the update (pre_int/post_int).

use std::path::Path;
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    compute_pdp_new, process_pdp_st, simple_update, ArchiveSpec, ConsolidationFunction, CreateSpec,
    DataSourceSpec, DsType, RrdState, Timestamp, UpdateValue,
};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p42_it_{tag}"))
}

fn spec(path: &Path, start: i64, step: u64, ds: DataSourceSpec) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources: vec![ds],
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 100,
        }],
        overwrite: false,
    }
}

fn gauge(name: &str, heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DataSourceSpec {
    DataSourceSpec {
        name: name.into(),
        ds_type: DsType::Gauge,
        heartbeat,
        min,
        max,
    }
}

fn derive(name: &str, heartbeat: u64) -> DataSourceSpec {
    DataSourceSpec {
        name: name.into(),
        ds_type: DsType::Derive,
        heartbeat,
        min: None,
        max: None,
    }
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

/// Normalizes `rrdtool fetch` output for locale-independent comparison:
/// replaces decimal commas (FR locale) with dots (C locale).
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
fn parse_fetch(s: &str) -> Vec<(i64, f64)> {
    let s = normalize_fetch(s);
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty() || !line.contains(':') {
            continue;
        }
        if let Some((ts, val)) = line.split_once(':') {
            let ts: i64 = ts.trim().parse().unwrap_or(-1);
            if ts < 0 {
                continue;
            }
            let val_str = val.trim();
            let v = if val_str.contains("NaN") || val_str.contains("nan") {
                f64::NAN
            } else {
                val_str.parse::<f64>().unwrap_or(f64::NAN)
            };
            out.push((ts, v));
        }
    }
    out
}

fn assert_approx_eq(a: f64, b: f64, ctx: &str) {
    if a.is_nan() && b.is_nan() {
        return;
    }
    assert!((a - b).abs() < 1e-9 || a == b, "{ctx}: {a} != {b}");
}

// --- compute_pdp_new: direct unit-level checks through the public API ---

#[test]
fn pdp_new_gauge_is_rate_times_interval() {
    let dir = temp_dir("new_gauge");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    // interval = 25 → pdp_new = 42 * 25 = 1050, last_ds = "42".
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        25.0,
    );
    assert_eq!(pn.pdp_new, 1050.0);
    assert_eq!(pn.last_ds, "42");
}

#[test]
fn pdp_new_derive_is_raw_diff() {
    let dir = temp_dir("new_derive");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, derive("c", 600))).unwrap();
    let st = RrdState::open(&path).unwrap();
    // First update: last_ds == "U" → NaN.
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(100.0),
        10.0,
    );
    assert!(pn.pdp_new.is_nan());
    assert_eq!(pn.last_ds, "100");
    // With last_ds = "100": pdp_new = 250 - 100 = 150 (raw diff).
    let pdp = rrrdb::PdpPrepState {
        last_ds: "100".into(),
        scratch: st.pdp_preps[0].scratch,
    };
    let pn = compute_pdp_new(&st.ds_defs[0], &pdp, UpdateValue::Value(250.0), 10.0);
    assert_eq!(pn.pdp_new, 150.0);
}

#[test]
fn pdp_new_heartbeat_exceeded_is_nan_but_last_ds_updated() {
    let dir = temp_dir("new_hb");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 20, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(84.0),
        40.0,
    );
    assert!(pn.pdp_new.is_nan(), "interval 40 > heartbeat 20 → NaN");
    assert_eq!(pn.last_ds, "84", "last_ds still updated");
}

#[test]
fn pdp_new_bounds_checked_on_rate() {
    let dir = temp_dir("new_bounds");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(
        &path,
        base,
        10,
        gauge("v", 600, Some(10.0), Some(100.0)),
    ))
    .unwrap();
    let st = RrdState::open(&path).unwrap();
    // GAUGE: rate = value → 5 < min 10 → NaN.
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(5.0),
        10.0,
    );
    assert!(pn.pdp_new.is_nan());
    // DERIVE with min=0: rate = (250-100)/10 = 15 ≥ 0 → known.
    let dir2 = temp_dir("new_bounds_derive");
    let path2 = dir2.path().join("y.rrd");
    rrrdb::create(&spec(
        &path2,
        base,
        10,
        DataSourceSpec {
            name: "c".into(),
            ds_type: DsType::Derive,
            heartbeat: 600,
            min: Some(0.0),
            max: None,
        },
    ))
    .unwrap();
    let st2 = RrdState::open(&path2).unwrap();
    let pdp = rrrdb::PdpPrepState {
        last_ds: "100".into(),
        scratch: st2.pdp_preps[0].scratch,
    };
    let pn = compute_pdp_new(&st2.ds_defs[0], &pdp, UpdateValue::Value(250.0), 10.0);
    assert_eq!(pn.pdp_new, 150.0, "rate 15 within [0, ∞) → known");
    // rate = (50-100)/10 = -5 < min 0 → NaN.
    let pn = compute_pdp_new(&st2.ds_defs[0], &pdp, UpdateValue::Value(50.0), 10.0);
    assert!(pn.pdp_new.is_nan(), "rate -5 < min 0 → NaN");
}

// --- process_pdp_st / simple_update through resolve_update_time ---

#[test]
fn process_pdp_st_aligned_update() {
    let dir = temp_dir("proc_aligned");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64; // multiple of 10 → aligned
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    let res = st.resolve_time(Timestamp::At(base + 10)).unwrap();
    assert_eq!(res.elapsed_pdp_st, 1);
    assert_eq!(res.pre_int, 10.0);
    assert_eq!(res.post_int, 0.0);
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        10.0,
    );
    let (pdp_temp, new_pdp) = process_pdp_st(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        pn.last_ds.clone(),
        10.0,
        res.pre_int,
        res.post_int,
        res.elapsed_pdp_st,
        10,
        pn.pdp_new,
    );
    assert_eq!(pdp_temp, 42.0);
    // post_int = 0 → PDP_val = 0 for the next step.
    assert_eq!(new_pdp.scratch[1], 0.0);
    assert_eq!(new_pdp.scratch[0], 0.0);
}

#[test]
fn process_pdp_st_non_aligned_update_splits_pre_post() {
    let dir = temp_dir("proc_nonaligned");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_985i64; // NOT a multiple of 10
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    // Update at base+23 = 1700000008: occu_pdp_st = 1700000000,
    // proc_pdp_st = 1699999980 → elapsed_pdp_st = 2, pre_int = 15, post_int = 8.
    let res = st.resolve_time(Timestamp::At(base + 23)).unwrap();
    assert_eq!(res.elapsed, 23);
    assert_eq!(res.elapsed_pdp_st, 2);
    assert_eq!(res.pre_int, 15.0);
    assert_eq!(res.post_int, 8.0);
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        23.0,
    );
    assert_eq!(pn.pdp_new, 966.0);
    let (pdp_temp, new_pdp) = process_pdp_st(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        pn.last_ds.clone(),
        23.0,
        res.pre_int,
        res.post_int,
        res.elapsed_pdp_st,
        10,
        pn.pdp_new,
    );
    // PDP_val = 966/23*15 = 630; create set unknown_sec = last_up % 10 = 5,
    // so pdp_temp = 630 / (2*10 - 5) = 42.
    assert_eq!(pdp_temp, 42.0);
    // New step keeps rate*post_int = 42*8 = 336.
    assert_eq!(new_pdp.scratch[1], 336.0);
}

#[test]
fn simple_update_accumulates_within_step() {
    let dir = temp_dir("simple");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    let res = st.resolve_time(Timestamp::At(base + 5)).unwrap();
    assert_eq!(res.elapsed_pdp_st, 0);
    let pn = compute_pdp_new(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        5.0,
    );
    let new_pdp = simple_update(&st.pdp_preps[0], pn.last_ds.clone(), 5.0, pn.pdp_new);
    // PDP_val = 42*5 = 210 accumulated for the current step.
    assert_eq!(new_pdp.scratch[1], 210.0);
    // Unknown within the step: unkn_sec += floor(5) = 5.
    let pn_u = compute_pdp_new(&st.ds_defs[0], &st.pdp_preps[0], UpdateValue::Unknown, 5.0);
    let new_pdp_u = simple_update(&st.pdp_preps[0], pn_u.last_ds.clone(), 5.0, pn_u.pdp_new);
    assert_eq!(new_pdp_u.scratch[0], 5.0);
    assert!(new_pdp_u.scratch[1].is_nan());
}

// --- End-to-end through update(): pdp_prep state on disk ---

#[test]
fn e2e_pdp_prep_after_aligned_update() {
    let dir = temp_dir("e2e_aligned");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    rrrdb::update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
    assert_eq!(st.pdp_preps[0].last_ds, "42");
    // post_int = 0 → PDP_val = 0; unkn_sec = 0.
    assert_eq!(st.pdp_preps[0].scratch[1], 0.0);
    assert_eq!(st.pdp_preps[0].scratch[0], 0.0);
}

#[test]
fn e2e_pdp_prep_after_non_aligned_update() {
    let dir = temp_dir("e2e_nonaligned");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_985i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    // at base+23: elapsed 23, 2 steps crossed, pre_int 15, post_int 8.
    // The JKammler split processes the leftmost open PDP (5 s) separately,
    // then the remaining 18 s: PDP_val = (966-210)/18*8 = 336.
    rrrdb::update(&path, Timestamp::At(base + 23), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 23);
    assert_eq!(st.pdp_preps[0].last_ds, "42");
    // PDP_val = rate * post_int = 42 * 8 = 336.
    assert_eq!(st.pdp_preps[0].scratch[1], 336.0);
}

// --- Differential tests with the rrdtool oracle (fetch comparison) ---

/// Parsed `rrdtool fetch` rows: (timestamp, value) pairs.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
type FetchRows = Vec<(i64, f64)>;

/// Creates the same file with rrdtool and rrrdb, applies the same updates
/// to both, and returns the parsed fetch rows of each.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[allow(clippy::too_many_arguments)]
fn differential_fetch(
    tag: &str,
    base: i64,
    step: u64,
    ds_spec: &str,
    ds: DataSourceSpec,
    rra_spec: &str,
    updates: &[(i64, &str)],
    cf: &str,
    resolution: u64,
) -> (FetchRows, FetchRows) {
    let dir = temp_dir(tag);
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");
    let base_s = base.to_string();
    let step_s = step.to_string();
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        &step_s,
        "--start",
        &base_s,
        ds_spec,
        rra_spec,
    ]);
    rrrdb::create(&spec(&ours, base, step, ds)).unwrap();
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
fn differential_gauge_sequence() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_gauge_seq",
        base,
        10,
        "DS:v:GAUGE:600:U:U",
        gauge("v", 600, None, None),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "10"),
            (base + 20, "20"),
            (base + 30, "30"),
            (base + 45, "42"), // non-aligned
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "gauge sequence");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_derive_sequence() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_derive_seq",
        base,
        10,
        "DS:c:DERIVE:600:U:U",
        derive("c", 600),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "100"), // NaN: no previous
            (base + 20, "250"), // rate 15
            (base + 30, "400"), // rate 15
            (base + 47, "550"), // non-aligned, rate = 150/17
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "derive sequence");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_gauge_min_max() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_minmax",
        base,
        10,
        "DS:v:GAUGE:600:10:100",
        gauge("v", 600, Some(10.0), Some(100.0)),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "42"),  // ok
            (base + 20, "200"), // > max → NaN
            (base + 30, "5"),   // < min → NaN
            (base + 40, "50"),  // ok
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "min/max");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_heartbeat_exceeded() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_hb",
        base,
        10,
        "DS:v:GAUGE:20:U:U",
        gauge("v", 20, None, None),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "42"), // ok
            (base + 50, "84"), // elapsed 40 > heartbeat 20 → NaN
            (base + 60, "21"), // ok again
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "heartbeat");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_partial_intervals() {
    // Updates at non-step-aligned timestamps: 5, 13, 27 seconds after base.
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_partial",
        base,
        10,
        "DS:v:GAUGE:600:U:U",
        gauge("v", 600, None, None),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 5, "10"),
            (base + 13, "20"),
            (base + 27, "30"),
            (base + 40, "40"),
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "partial intervals");
}
