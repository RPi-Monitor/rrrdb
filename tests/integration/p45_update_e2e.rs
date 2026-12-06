//! P45 — integration tests for the end-to-end `update` operation:
//! create a file, apply updates through the public `rrrdb::update` API,
//! re-read the file and verify the state, plus differential tests against
//! the `rrdtool` oracle (same create + update sequence on both sides,
//! compared via `rrdtool fetch`).

use std::path::Path;
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    update, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, RrdState, Timestamp,
    UpdateValue,
};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p45_it_{tag}"))
}

/// Deterministic `create`: all `cur_row` start at 0 (ADR-023).
fn create_det(spec: &CreateSpec) -> Result<(), rrrdb::Error> {
    let zeros = vec![0u64; spec.archives.len()];
    rrrdb::create_with_cur_row(spec, &zeros)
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

/// Compares two f64 values with NaN equality and small epsilon for floats.
fn assert_approx_eq(a: f64, b: f64, ctx: &str) {
    if a.is_nan() && b.is_nan() {
        return;
    }
    assert!((a - b).abs() < 1e-9 || a == b, "{ctx}: {a} != {b}");
}

// ============================================================================
// Scénarios complets (create → update → relecture)
// ============================================================================

#[test]
fn e2e_single_update_pdp_cnt_1() {
    let dir = temp_dir("single");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
    assert_eq!(st.pdp_preps[0].last_ds, "42");
    // post_int = (base+10) % 10 = 0 → PDP_val = rate * 0 = 0.
    assert_eq!(st.pdp_preps[0].scratch[1], 0.0);
    assert_eq!(st.rra_ptrs, vec![1]);

    // The ring row 1 must hold 42.0 (cur_row advances before write)
    let bytes = std::fs::read(&path).unwrap();
    let off = st.layout.data_off + 8;
    let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    assert_eq!(v, 42.0);
}

#[test]
fn e2e_sequence_of_updates() {
    let dir = temp_dir("seq");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(10.0)]).unwrap();
    update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(20.0)]).unwrap();
    update(&path, Timestamp::At(base + 30), &[UpdateValue::Unknown]).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 30);
    assert_eq!(st.pdp_preps[0].last_ds, "U");
    assert!(st.pdp_preps[0].scratch[1].is_nan());
    assert_eq!(st.rra_ptrs, vec![3]);

    // Ring rows: 1→10, 2→20, 3→NaN (cur_row advances before each write)
    let bytes = std::fs::read(&path).unwrap();
    for (row, expected) in [(1usize, 10.0), (2, 20.0)] {
        let off = st.layout.data_off + row * 8;
        let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        assert_eq!(v, expected, "row {row}");
    }
    let off = st.layout.data_off + 3 * 8;
    let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    assert!(v.is_nan(), "row 3 must be NaN");
}

#[test]
fn e2e_time_jump_writes_multiple_cdps() {
    let dir = temp_dir("jump");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 20)],
    ))
    .unwrap();

    // Jump from base to base+50: 5 steps elapsed
    update(&path, Timestamp::At(base + 50), &[UpdateValue::Value(7.0)]).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 50);
    assert_eq!(st.rra_ptrs, vec![5]);
    let bytes = std::fs::read(&path).unwrap();
    for row in 1..=5usize {
        let off = st.layout.data_off + row * 8;
        let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        assert_eq!(v, 7.0, "row {row}");
    }
}

#[test]
fn e2e_ring_wraparound() {
    let dir = temp_dir("wrap");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 3)],
    ))
    .unwrap();

    for (i, v) in [1.0, 2.0, 3.0, 4.0, 5.0].iter().enumerate() {
        update(
            &path,
            Timestamp::At(base + 10 * (i as i64 + 1)),
            &[UpdateValue::Value(*v)],
        )
        .unwrap();
    }

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![2]); // 5 writes into ring of 3: cur_row 0→1→2→0→1→2
                                      // Ring holds last 3 values: rows 1→4, 2→5, 0→3 (advance-before-write)
    let bytes = std::fs::read(&path).unwrap();
    let expected = [(0usize, 3.0), (1, 4.0), (2, 5.0)];
    for (row, exp) in expected {
        let off = st.layout.data_off + row * 8;
        let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        assert_eq!(v, exp, "row {row}");
    }
}

#[test]
fn e2e_pdp_cnt_3_accumulates_across_updates() {
    let dir = temp_dir("pdp3");
    let path = dir.path().join("x.rrd");
    // base is a multiple of 30 → proc_pdp_cnt % 3 == 0 → CDP windows align.
    let base = 1_699_999_980i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 3, 10)],
    ))
    .unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(10.0)]).unwrap();
    update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(20.0)]).unwrap();
    // After 2 updates: no CDP yet (pdp_cnt=3), cur_row still 0
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![0]);

    update(&path, Timestamp::At(base + 30), &[UpdateValue::Value(30.0)]).unwrap();
    // After 3 updates: 1 CDP = (10+20+30)/3 = 20 at row 1, cur_row = 1
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.rra_ptrs, vec![1]);
    let bytes = std::fs::read(&path).unwrap();
    let off = st.layout.data_off + 8; // row 1
    let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    assert_approx_eq(v, 20.0, "CDP after 3 updates");
}

#[test]
fn e2e_multi_ds_multi_rra() {
    let dir = temp_dir("multi");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    let mut s = spec(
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

    // 2 steps elapsed
    update(
        &path,
        Timestamp::At(base + 20),
        &[UpdateValue::Value(10.0), UpdateValue::Value(99.0)],
    )
    .unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 20);
    assert_eq!(st.rra_ptrs, vec![2, 1]);
    // cdp_preps are RRA-major: idx = rra_idx * ds_cnt + ds_idx.
    // RRA1 (MAX, pdp_cnt=2): after 2 steps, 1 CDP per DS at row 1.
    let bytes = std::fs::read(&path).unwrap();
    // RRA0 data base = data_off, RRA1 data base = data_off + 10 * 2 * 8
    let rra1_base = st.layout.data_off + 10 * 2 * 8;
    // RRA1 row 1 (cur_row advanced before write): DS0 at rra1_base + 1*2*8, DS1 at +8
    let rra1_row1 = rra1_base + 2 * 8;
    let v_ds0 = f64::from_le_bytes(bytes[rra1_row1..rra1_row1 + 8].try_into().unwrap());
    let v_ds1 = f64::from_le_bytes(bytes[rra1_row1 + 8..rra1_row1 + 16].try_into().unwrap());
    assert_approx_eq(v_ds0, 10.0, "RRA1 MAX DS0");
    assert_approx_eq(v_ds1, 99.0, "RRA1 MAX DS1");
}

// ============================================================================
// Erreurs sans corruption du fichier
// ============================================================================

#[test]
fn error_timestamp_not_after_last_up_leaves_file_unchanged() {
    let dir = temp_dir("err_ts");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let before = std::fs::read(&path).unwrap();

    // Try to update at the same timestamp and before
    let err = update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::InvalidTimestamp(_)));
    let err = update(&path, Timestamp::At(base + 5), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::InvalidTimestamp(_)));

    let after = std::fs::read(&path).unwrap();
    assert_eq!(
        before, after,
        "file must be byte-identical after rejected update"
    );
}

#[test]
fn error_wrong_value_count_leaves_file_unchanged() {
    let dir = temp_dir("err_count");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    let before = std::fs::read(&path).unwrap();

    let err = update(&path, Timestamp::At(base + 10), &[]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::InvalidSpec(_)));
    let err = update(
        &path,
        Timestamp::At(base + 10),
        &[UpdateValue::Value(1.0), UpdateValue::Value(2.0)],
    )
    .unwrap_err();
    assert!(matches!(err, rrrdb::Error::InvalidSpec(_)));

    let after = std::fs::read(&path).unwrap();
    assert_eq!(before, after);
}

#[test]
fn error_missing_file_is_io_error() {
    let dir = temp_dir("err_missing");
    let path = dir.path().join("nope.rrd");
    let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::Io(_)));
}

#[test]
fn error_corrupt_file_is_corrupt_error() {
    let dir = temp_dir("err_corrupt");
    let path = dir.path().join("bad.rrd");
    std::fs::write(&path, b"garbage").unwrap();
    let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::CorruptFile(_)));
}

#[test]
fn error_no_temp_file_leak_after_rejected_update() {
    let dir = temp_dir("err_notmp");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    // Rejected update (bad timestamp)
    let _ = update(&path, Timestamp::At(base), &[UpdateValue::Value(1.0)]).unwrap_err();
    // Successful update
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap();
    let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1, "only x.rrd must remain, no temp files");
}

// ============================================================================
// Tests différentiels avec l'oracle rrdtool
// ============================================================================

/// Creates the same file with rrdtool and with rrrdb, applies the same
/// update sequence to both, then compares `rrdtool fetch` output.
type FetchRows = Vec<(i64, f64)>;

fn differential_fetch(
    tag: &str,
    base: i64,
    step: u64,
    rra_defs: &[&str],
    updates: &[(i64, &str)],
    cf: &str,
    resolution: u64,
) -> (FetchRows, FetchRows) {
    let dir = temp_dir(tag);
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");

    // Oracle create
    let step_s = step.to_string();
    let base_s = base.to_string();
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

    // Our create
    let rras: Vec<(ConsolidationFunction, f64, u64, u64)> = rra_defs
        .iter()
        .map(|s| {
            // Parse "RRA:CF:xff:pdp_cnt:rows"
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
    create_det(&spec(&ours, base, step, rras)).unwrap();

    // Apply the same updates to both
    for (ts, val) in updates {
        rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{val}")]);
        let uv = if *val == "U" {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(val.parse().unwrap())
        };
        update(&ours, Timestamp::At(*ts), &[uv]).unwrap();
    }

    // Fetch from oracle
    let end = base + (updates.len() as i64 + 2) * step as i64;
    let end_s = end.to_string();
    let res_s = resolution.to_string();
    let oracle_fetch = rrdtool(&[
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
    let oracle_rows = parse_fetch(&oracle_fetch);

    // Fetch from ours (via rrdtool, since our file must be readable by rrdtool)
    let our_fetch = rrdtool(&[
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
    let our_rows = parse_fetch(&our_fetch);

    (oracle_rows, our_rows)
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_single_update_pdp_cnt_1() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "diff_single",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10"],
        &[(base + 10, "42")],
        "AVERAGE",
        10,
    );
    assert_eq!(oracle.len(), ours.len(), "row count mismatch");
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts, "timestamp mismatch");
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_sequence_of_updates() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "diff_seq",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10"],
        &[
            (base + 10, "10"),
            (base + 20, "20"),
            (base + 30, "30"),
            (base + 40, "40"),
        ],
        "AVERAGE",
        10,
    );
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_unknown_value() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "diff_u",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10"],
        &[(base + 10, "42"), (base + 20, "U"), (base + 30, "84")],
        "AVERAGE",
        10,
    );
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_time_jump() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "diff_jump",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:20"],
        &[(base + 10, "42"), (base + 50, "84")],
        "AVERAGE",
        10,
    );
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_pdp_cnt_3() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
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
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_max_cf() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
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
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_ring_wraparound() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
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
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_multi_rra() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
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
    assert_eq!(oracle.len(), ours.len());
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_heartbeat_exceeded() {
    let dir = temp_dir("diff_hb");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");

    // heartbeat = 20, step = 10: update at base+10 (ok), then base+50 (elapsed=40 > 20 → unknown)
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base.to_string(),
        "DS:v:GAUGE:20:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    create_det(&spec(
        &ours,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    // Note: our spec uses heartbeat 600; we need heartbeat 20 for this test.
    // Recreate with heartbeat 20:
    let mut s = spec(
        &ours,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    );
    s.data_sources[0].heartbeat = 20;
    s.overwrite = true;
    create_det(&s).unwrap();

    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:42", base + 10),
    ]);
    update(&ours, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:84", base + 50),
    ]);
    update(&ours, Timestamp::At(base + 50), &[UpdateValue::Value(84.0)]).unwrap();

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
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_rrdtool_info_last_up() {
    // Verify that rrdtool info sees the correct last_up after our updates.
    let dir = temp_dir("diff_info");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    create_det(&spec(
        &path,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    update(&path, Timestamp::At(base + 25), &[UpdateValue::Value(84.0)]).unwrap();

    let info = rrdtool(&["info", path.to_str().unwrap()]);
    assert!(
        info.contains(&format!("last_update = {}", base + 25)),
        "rrdtool info must show last_update = {}: {info}",
        base + 25
    );
}
