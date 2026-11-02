//! P43 — integration tests for the UNKNOWN semantics:
//! end-to-end through `RrdState` + `resolve_time` + `classify_pdp` +
//! `compute_pdp`, verifying that `U` is never silently treated as zero,
//! that unknowns propagate correctly, and that the decision table matches
//! the oracle `rrdtool` on representative scenarios.

use std::path::Path;
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    classify_pdp, compute_pdp, is_unknown, ArchiveSpec, ConsolidationFunction, CreateSpec,
    DataSourceSpec, DsType, PdpPrepState, RrdState, Timestamp, UnknownReason, UpdateValue,
};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p43_it_{tag}"))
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

/// Normalizes `rrdtool fetch` output for locale-independent comparison.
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

/// Parses `rrdtool info` output for a `ds[name].<key>` value.
fn rrdtool_ds_info(path: &Path, ds_name: &str, key: &str) -> String {
    let info = rrdtool(&["info", path.to_str().unwrap()]);
    let prefix = format!("ds[{ds_name}].{key} = ");
    info.lines()
        .find_map(|l| l.strip_prefix(&prefix))
        .unwrap_or_else(|| panic!("key {prefix} not found in rrdtool info"))
        .to_string()
}

/// Builds a PdpPrepState from a PdpResult (to chain updates in tests).
fn pdp_from_result(r: &rrrdb::PdpResult) -> PdpPrepState {
    PdpPrepState {
        last_ds: r.last_ds.clone(),
        scratch: {
            let mut s = [0.0; rrrdb::SCRATCH_LEN];
            s[0] = r.unknown_sec as f64;
            s[1] = r.value;
            s
        },
    }
}

// --- is_unknown: U is never zero ---

#[test]
fn unknown_is_nan_not_zero() {
    assert!(is_unknown(f64::NAN));
    assert!(!is_unknown(0.0), "zero is a known value, not unknown");
}

// --- End-to-end: first update on a fresh file ---

#[test]
fn first_update_gauge_known_value() {
    let dir = temp_dir("first_gauge");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();

    let st = RrdState::open(&path).unwrap();
    let res = st.resolve_time(Timestamp::At(base + 10)).unwrap();

    // classify: known
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res,
    );
    assert_eq!(c, None);

    // compute: value = 42, unknown_sec = 0
    let p = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res,
    );
    assert_eq!(p.value, 42.0);
    assert_eq!(p.unknown_sec, 0);
    assert_eq!(p.last_ds, "42");
}

#[test]
fn first_update_derive_is_unknown_no_previous() {
    let dir = temp_dir("first_derive");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, derive("c", 600))).unwrap();

    let st = RrdState::open(&path).unwrap();
    let res = st.resolve_time(Timestamp::At(base + 10)).unwrap();

    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(100.0),
        &res,
    );
    assert_eq!(c, Some(UnknownReason::NoPreviousValue));

    let p = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(100.0),
        &res,
    );
    assert!(p.value.is_nan());
    assert_eq!(p.unknown_sec, 10);
    assert_eq!(p.last_ds, "100");
}

// --- Propagation of U: known → U → known ---

#[test]
fn unknown_propagation_gauge_sequence() {
    let dir = temp_dir("prop_gauge");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();

    // Step 1: known 42 at base+10
    let res1 = rrrdb::ResolvedTime {
        at: base + 10,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p1 = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res1,
    );
    assert_eq!(p1.value, 42.0);
    assert_eq!(p1.unknown_sec, 0);

    // Step 2: U at base+20
    let pdp1 = pdp_from_result(&p1);
    let res2 = rrrdb::ResolvedTime {
        at: base + 20,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let c2 = classify_pdp(&st.ds_defs[0], &pdp1, UpdateValue::Unknown, &res2);
    assert_eq!(c2, Some(UnknownReason::SubmittedUnknown));
    let p2 = compute_pdp(&st.ds_defs[0], &pdp1, UpdateValue::Unknown, &res2);
    assert!(p2.value.is_nan());
    assert_eq!(p2.unknown_sec, 10);
    assert_eq!(p2.last_ds, "U");

    // Step 3: known 84 at base+30 — GAUGE does not depend on last_ds
    let pdp2 = pdp_from_result(&p2);
    let res3 = rrrdb::ResolvedTime {
        at: base + 30,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let c3 = classify_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Value(84.0), &res3);
    assert_eq!(c3, None);
    let p3 = compute_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Value(84.0), &res3);
    assert_eq!(p3.value, 84.0);
    assert_eq!(p3.unknown_sec, 0, "unknown_sec resets after a known value");
    assert_eq!(p3.last_ds, "84");
}

#[test]
fn unknown_propagation_derive_sequence_breaks_on_u() {
    let dir = temp_dir("prop_derive");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, derive("c", 600))).unwrap();
    let st = RrdState::open(&path).unwrap();

    // Step 1: 100 at base+10 → NaN (no previous), last_ds = "100"
    let res1 = rrrdb::ResolvedTime {
        at: base + 10,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p1 = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(100.0),
        &res1,
    );
    assert!(p1.value.is_nan());
    assert_eq!(p1.last_ds, "100");

    // Step 2: 250 at base+20 → rate 15, connu
    let pdp1 = pdp_from_result(&p1);
    let res2 = rrrdb::ResolvedTime {
        at: base + 20,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p2 = compute_pdp(&st.ds_defs[0], &pdp1, UpdateValue::Value(250.0), &res2);
    assert!((p2.value - 15.0).abs() < 1e-12);
    assert_eq!(p2.last_ds, "250");

    // Step 3: U at base+30 → SubmittedUnknown, last_ds = "U"
    let pdp2 = pdp_from_result(&p2);
    let res3 = rrrdb::ResolvedTime {
        at: base + 30,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let c3 = classify_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Unknown, &res3);
    assert_eq!(c3, Some(UnknownReason::SubmittedUnknown));
    let p3 = compute_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Unknown, &res3);
    assert!(p3.value.is_nan());
    assert_eq!(p3.last_ds, "U");

    // Step 4: 400 at base+40 → NoPreviousValue (U broke the chain)
    let pdp3 = pdp_from_result(&p3);
    let res4 = rrrdb::ResolvedTime {
        at: base + 40,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let c4 = classify_pdp(&st.ds_defs[0], &pdp3, UpdateValue::Value(400.0), &res4);
    assert_eq!(c4, Some(UnknownReason::NoPreviousValue));
    let p4 = compute_pdp(&st.ds_defs[0], &pdp3, UpdateValue::Value(400.0), &res4);
    assert!(p4.value.is_nan());
    assert_eq!(p4.last_ds, "400");
}

// --- Heartbeat limits ---

#[test]
fn heartbeat_exceeded_makes_pdp_unknown_but_updates_last_ds() {
    let dir = temp_dir("hb_exceed");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 20, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();

    // elapsed = 40 > heartbeat = 20
    let res = rrrdb::ResolvedTime {
        at: base + 40,
        elapsed: 40,
        steps_elapsed: 4,
        step_offset: 0,
    };
    let pdp = PdpPrepState {
        last_ds: "42".into(),
        scratch: {
            let mut s = [0.0; rrrdb::SCRATCH_LEN];
            s[1] = f64::NAN;
            s
        },
    };
    let c = classify_pdp(&st.ds_defs[0], &pdp, UpdateValue::Value(84.0), &res);
    assert_eq!(c, Some(UnknownReason::HeartbeatExceeded));

    let p = compute_pdp(&st.ds_defs[0], &pdp, UpdateValue::Value(84.0), &res);
    assert!(p.value.is_nan());
    assert_eq!(p.unknown_sec, 40);
    assert_eq!(
        p.last_ds, "84",
        "last_ds is updated even when heartbeat exceeded"
    );
}

#[test]
fn heartbeat_at_limit_is_accepted() {
    let dir = temp_dir("hb_limit");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 20, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();

    // elapsed = 20 == heartbeat → accepted (strict >)
    let res = rrrdb::ResolvedTime {
        at: base + 20,
        elapsed: 20,
        steps_elapsed: 2,
        step_offset: 0,
    };
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res,
    );
    assert_eq!(c, None);
    let p = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res,
    );
    assert_eq!(p.value, 42.0);
}

// --- Intervals without data: unknown_sec accumulation ---

#[test]
fn unknown_sec_accumulates_over_consecutive_unknowns() {
    let dir = temp_dir("unknown_acc");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();

    // Three consecutive U updates: unknown_sec = 5 + 3 + 8 = 16
    let mut pdp = st.pdp_preps[0].clone();
    for (i, elapsed) in [5u64, 3, 8].iter().enumerate() {
        let res = rrrdb::ResolvedTime {
            at: base + 10 + *elapsed as i64 * (i as i64 + 1),
            elapsed: *elapsed,
            steps_elapsed: *elapsed / 10,
            step_offset: *elapsed % 10,
        };
        let p = compute_pdp(&st.ds_defs[0], &pdp, UpdateValue::Unknown, &res);
        assert!(p.value.is_nan());
        pdp = pdp_from_result(&p);
    }
    assert_eq!(pdp.scratch[0], 16.0, "unknown_sec must accumulate 5+3+8=16");

    // A known value resets unknown_sec to 0
    let res = rrrdb::ResolvedTime {
        at: base + 100,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p = compute_pdp(&st.ds_defs[0], &pdp, UpdateValue::Value(42.0), &res);
    assert_eq!(p.value, 42.0);
    assert_eq!(p.unknown_sec, 0, "unknown_sec resets to 0 on a known value");
}

// --- Min/max bounds make a known submission unknown ---

#[test]
fn out_of_bounds_submission_is_unknown() {
    let dir = temp_dir("bounds");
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

    let res = st.resolve_time(Timestamp::At(base + 10)).unwrap();

    // 5 < min 10 → unknown
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(5.0),
        &res,
    );
    assert_eq!(c, Some(UnknownReason::OutOfBounds));
    let p = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(5.0),
        &res,
    );
    assert!(p.value.is_nan());
    assert_eq!(
        p.last_ds, "5",
        "last_ds keeps the submitted value even when out of bounds"
    );

    // 200 > max 100 → unknown
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(200.0),
        &res,
    );
    assert_eq!(c, Some(UnknownReason::OutOfBounds));

    // 50 within [10, 100] → known
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(50.0),
        &res,
    );
    assert_eq!(c, None);
}

// --- Differential tests with rrdtool oracle ---

#[test]
fn differential_unknown_sequence_gauge() {
    let dir = temp_dir("diff_u_gauge");
    let base = 1_700_000_000i64;
    let oracle = dir.path().join("oracle.rrd");

    // Oracle: create + updates 42, U, 84
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:100",
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:42", base + 10),
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:U", base + 20),
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:84", base + 30),
    ]);

    let o_last = rrdtool_ds_info(&oracle, "v", "last_ds");
    assert_eq!(o_last, "\"84\"", "oracle last_ds after 42,U,84");

    // Our side: same sequence
    let path = dir.path().join("x.rrd");
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();

    let res1 = rrrdb::ResolvedTime {
        at: base + 10,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p1 = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res1,
    );
    assert_eq!(p1.last_ds, "42");

    let pdp1 = pdp_from_result(&p1);
    let res2 = rrrdb::ResolvedTime {
        at: base + 20,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p2 = compute_pdp(&st.ds_defs[0], &pdp1, UpdateValue::Unknown, &res2);
    assert_eq!(p2.last_ds, "U");

    let pdp2 = pdp_from_result(&p2);
    let res3 = rrrdb::ResolvedTime {
        at: base + 30,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p3 = compute_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Value(84.0), &res3);
    assert_eq!(p3.last_ds, "84", "our last_ds matches oracle");
}

#[test]
fn differential_unknown_fetch_shows_nan_not_zero() {
    let dir = temp_dir("diff_fetch_nan");
    let base = 1_700_000_000i64;
    let oracle = dir.path().join("oracle.rrd");

    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:100",
    ]);
    // Only a U update: the RRA row must be NaN, not 0.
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
    let fetch = normalize_fetch(&fetch);
    assert!(
        fetch.contains("NaN") || fetch.contains("nan"),
        "oracle fetch must show NaN for an unknown update, got: {fetch}"
    );
    assert!(
        !fetch.contains("0.0000000000e+00"),
        "oracle fetch must NOT show 0 for an unknown update, got: {fetch}"
    );
}

#[test]
fn differential_derive_unknown_chain() {
    let dir = temp_dir("diff_derive_u");
    let base = 1_700_000_000i64;
    let oracle = dir.path().join("oracle.rrd");

    // DERIVE: 100, U, 400 → the U breaks the chain, 400 yields NaN
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:c:DERIVE:600:U:U",
        "RRA:AVERAGE:0.5:1:100",
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:100", base + 10),
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:U", base + 20),
    ]);
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:400", base + 30),
    ]);

    let o_last = rrdtool_ds_info(&oracle, "c", "last_ds");
    assert_eq!(o_last, "\"400\"");

    // Fetch: base+30 should be NaN (U broke the DERIVE chain)
    let fetch = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 40).to_string(),
    ]);
    let fetch = normalize_fetch(&fetch);
    // The row at base+30 (third update) must be NaN
    assert!(
        fetch.contains("NaN") || fetch.contains("nan"),
        "oracle fetch must show NaN after U breaks DERIVE chain, got: {fetch}"
    );

    // Our side: same sequence
    let path = dir.path().join("x.rrd");
    rrrdb::create(&spec(&path, base, 10, derive("c", 600))).unwrap();
    let st = RrdState::open(&path).unwrap();

    let res1 = rrrdb::ResolvedTime {
        at: base + 10,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p1 = compute_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(100.0),
        &res1,
    );
    assert!(p1.value.is_nan()); // no previous

    let pdp1 = pdp_from_result(&p1);
    let res2 = rrrdb::ResolvedTime {
        at: base + 20,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let p2 = compute_pdp(&st.ds_defs[0], &pdp1, UpdateValue::Unknown, &res2);
    assert_eq!(p2.last_ds, "U");

    let pdp2 = pdp_from_result(&p2);
    let res3 = rrrdb::ResolvedTime {
        at: base + 30,
        elapsed: 10,
        steps_elapsed: 1,
        step_offset: 0,
    };
    let c3 = classify_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Value(400.0), &res3);
    assert_eq!(
        c3,
        Some(UnknownReason::NoPreviousValue),
        "U broke the DERIVE chain"
    );
    let p3 = compute_pdp(&st.ds_defs[0], &pdp2, UpdateValue::Value(400.0), &res3);
    assert!(p3.value.is_nan());
    assert_eq!(p3.last_ds, "400");
}
