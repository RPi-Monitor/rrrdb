//! P43 — integration tests for the UNKNOWN semantics, end-to-end through
//! the public API (`create` + `update` + `RrdState::open` + `classify_pdp`),
//! verifying that `U` is never silently treated as zero, that unknowns
//! propagate correctly, and that the decision table matches the oracle
//! `rrdtool` on representative scenarios.

use std::path::Path;
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    classify_pdp, compute_pdp_new, is_unknown, ArchiveSpec, ConsolidationFunction, CreateSpec,
    DataSourceSpec, DsType, RrdState, Timestamp, UnknownReason, UpdateValue,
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

// --- is_unknown: U is never zero ---

#[test]
fn unknown_is_nan_not_zero() {
    assert!(is_unknown(f64::NAN));
    assert!(!is_unknown(0.0), "zero is a known value, not unknown");
}

// --- classify_pdp vs compute_pdp_new consistency on a fresh file ---

#[test]
fn classify_matches_compute_pdp_new_on_fresh_file() {
    let dir = temp_dir("classify_fresh");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    let res = st.resolve_time(Timestamp::At(base + 10)).unwrap();

    for (val, expected) in [
        (UpdateValue::Value(42.0), None),
        (UpdateValue::Unknown, Some(UnknownReason::SubmittedUnknown)),
    ] {
        let c = classify_pdp(&st.ds_defs[0], &st.pdp_preps[0], val, &res);
        assert_eq!(c, expected, "classify for {val:?}");
        let pn = compute_pdp_new(&st.ds_defs[0], &st.pdp_preps[0], val, res.elapsed as f64);
        assert_eq!(
            c.is_some(),
            pn.pdp_new.is_nan(),
            "classify/compute mismatch for {val:?}"
        );
    }
}

#[test]
fn classify_derive_first_update_no_previous() {
    let dir = temp_dir("classify_derive");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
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
}

#[test]
fn classify_heartbeat_exceeded() {
    let dir = temp_dir("classify_hb");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 20, None, None))).unwrap();
    let st = RrdState::open(&path).unwrap();
    // elapsed 40 > heartbeat 20.
    let res = st.resolve_time(Timestamp::At(base + 40)).unwrap();
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(84.0),
        &res,
    );
    assert_eq!(c, Some(UnknownReason::HeartbeatExceeded));
    // elapsed == heartbeat → known (strict >).
    let res = st.resolve_time(Timestamp::At(base + 20)).unwrap();
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(42.0),
        &res,
    );
    assert_eq!(c, None);
}

#[test]
fn classify_out_of_bounds_on_rate() {
    let dir = temp_dir("classify_bounds");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(
        &path,
        base,
        10,
        gauge("v", 600, Some(10.0), Some(100.0)),
    ))
    .unwrap();
    let st = RrdState::open(&path).unwrap();
    let res = st.resolve_time(Timestamp::At(base + 10)).unwrap();
    assert_eq!(
        classify_pdp(
            &st.ds_defs[0],
            &st.pdp_preps[0],
            UpdateValue::Value(5.0),
            &res
        ),
        Some(UnknownReason::OutOfBounds)
    );
    assert_eq!(
        classify_pdp(
            &st.ds_defs[0],
            &st.pdp_preps[0],
            UpdateValue::Value(200.0),
            &res
        ),
        Some(UnknownReason::OutOfBounds)
    );
    assert_eq!(
        classify_pdp(
            &st.ds_defs[0],
            &st.pdp_preps[0],
            UpdateValue::Value(50.0),
            &res
        ),
        None
    );
}

// --- End-to-end U propagation through update() ---

#[test]
fn unknown_propagation_gauge_sequence() {
    let dir = temp_dir("prop_gauge");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 600, None, None))).unwrap();

    rrrdb::update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.pdp_preps[0].last_ds, "42");

    rrrdb::update(&path, Timestamp::At(base + 20), &[UpdateValue::Unknown]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.pdp_preps[0].last_ds, "U");
    assert!(st.pdp_preps[0].scratch[1].is_nan());

    // GAUGE does not depend on last_ds: known again.
    rrrdb::update(&path, Timestamp::At(base + 30), &[UpdateValue::Value(84.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.pdp_preps[0].last_ds, "84");
    assert_eq!(st.pdp_preps[0].scratch[0], 0.0, "unknown_sec resets");
}

#[test]
fn unknown_propagation_derive_chain_breaks_on_u() {
    let dir = temp_dir("prop_derive");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, derive("c", 600))).unwrap();

    // 100: no previous → NaN PDP, but last_ds = "100".
    rrrdb::update(
        &path,
        Timestamp::At(base + 10),
        &[UpdateValue::Value(100.0)],
    )
    .unwrap();
    // 250: rate 15 → known.
    rrrdb::update(
        &path,
        Timestamp::At(base + 20),
        &[UpdateValue::Value(250.0)],
    )
    .unwrap();
    // U: last_ds = "U".
    rrrdb::update(&path, Timestamp::At(base + 30), &[UpdateValue::Unknown]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.pdp_preps[0].last_ds, "U");
    // 400: last_ds == "U" → NoPreviousValue.
    let res = st.resolve_time(Timestamp::At(base + 40)).unwrap();
    let c = classify_pdp(
        &st.ds_defs[0],
        &st.pdp_preps[0],
        UpdateValue::Value(400.0),
        &res,
    );
    assert_eq!(c, Some(UnknownReason::NoPreviousValue));
    rrrdb::update(
        &path,
        Timestamp::At(base + 40),
        &[UpdateValue::Value(400.0)],
    )
    .unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.pdp_preps[0].last_ds, "400");
}

#[test]
fn heartbeat_exceeded_updates_last_ds_but_unknown_pdp() {
    let dir = temp_dir("hb_e2e");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec(&path, base, 10, gauge("v", 20, None, None))).unwrap();
    rrrdb::update(&path, Timestamp::At(base + 40), &[UpdateValue::Value(84.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(
        st.pdp_preps[0].last_ds, "84",
        "last_ds updated despite heartbeat"
    );
    assert!(st.pdp_preps[0].scratch[1].is_nan(), "PDP unknown");
}

// --- Differential tests with the rrdtool oracle ---

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_unknown_sequence_gauge() {
    let dir = temp_dir("diff_u_gauge");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");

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
    rrrdb::create(&spec(&ours, base, 10, gauge("v", 600, None, None))).unwrap();
    for (ts, val) in [
        (base + 10, "42"),
        (base + 20, "U"),
        (base + 30, "84"),
        (base + 40, "U"),
        (base + 50, "21"),
    ] {
        rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{val}")]);
        let uv = if val == "U" {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(val.parse().unwrap())
        };
        rrrdb::update(&ours, Timestamp::At(ts), &[uv]).unwrap();
    }

    let end = base + 60;
    let of = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &end.to_string(),
    ]);
    let mf = rrdtool(&[
        "fetch",
        ours.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &end.to_string(),
    ]);
    let orows = parse_fetch(&of);
    let mrows = parse_fetch(&mf);
    assert_eq!(orows.len(), mrows.len());
    for ((ots, ov), (mts, mv)) in orows.iter().zip(mrows.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
    // Sanity: the U rows must be NaN on both sides, never 0.
    for (ts, v) in orows.iter().zip(mrows.iter()) {
        if ts.0 == base + 20 || ts.0 == base + 40 {
            assert!(
                ts.1.is_nan() && v.1.is_nan(),
                "U rows must be NaN: {ts:?} {v:?}"
            );
        }
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_derive_unknown_chain() {
    let dir = temp_dir("diff_derive_u");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");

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
    rrrdb::create(&spec(&ours, base, 10, derive("c", 600))).unwrap();
    // DERIVE: 100, U, 400 → the U breaks the chain, 400 yields NaN.
    for (ts, val) in [
        (base + 10, "100"),
        (base + 20, "U"),
        (base + 30, "400"),
        (base + 40, "900"), // rate (900-400)/10 = 50
    ] {
        rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{val}")]);
        let uv = if val == "U" {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(val.parse().unwrap())
        };
        rrrdb::update(&ours, Timestamp::At(ts), &[uv]).unwrap();
    }

    let end = base + 50;
    let of = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &end.to_string(),
    ]);
    let mf = rrdtool(&[
        "fetch",
        ours.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &end.to_string(),
    ]);
    let orows = parse_fetch(&of);
    let mrows = parse_fetch(&mf);
    assert_eq!(orows.len(), mrows.len());
    for ((ots, ov), (mts, mv)) in orows.iter().zip(mrows.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
    // base+30 must be NaN on both sides (U broke the DERIVE chain).
    let v30 = orows
        .iter()
        .find(|(ts, _)| *ts == base + 30)
        .map(|(_, v)| *v);
    let m30 = mrows
        .iter()
        .find(|(ts, _)| *ts == base + 30)
        .map(|(_, v)| *v);
    assert!(
        v30.is_some_and(|v| v.is_nan()),
        "oracle base+30 NaN: {orows:?}"
    );
    assert!(
        m30.is_some_and(|v| v.is_nan()),
        "ours base+30 NaN: {mrows:?}"
    );
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_unknown_only_update_is_nan_not_zero() {
    let dir = temp_dir("diff_fetch_nan");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");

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
    rrrdb::create(&spec(&ours, base, 10, gauge("v", 600, None, None))).unwrap();
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:U", base + 10),
    ]);
    rrrdb::update(&ours, Timestamp::At(base + 10), &[UpdateValue::Unknown]).unwrap();

    for path in [&oracle, &ours] {
        let fetch = rrdtool(&[
            "fetch",
            path.to_str().unwrap(),
            "AVERAGE",
            "--start",
            &base.to_string(),
            "--end",
            &(base + 20).to_string(),
        ]);
        let fetch = normalize_fetch(&fetch);
        assert!(
            fetch.contains("NaN") || fetch.contains("nan"),
            "fetch must show NaN for an unknown update ({path:?}): {fetch}"
        );
        assert!(
            !fetch.contains("0.0000000000e+00"),
            "fetch must NOT show 0 for an unknown update ({path:?}): {fetch}"
        );
    }
}
