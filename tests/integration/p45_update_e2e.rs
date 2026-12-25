//! P45 — integration tests for the end-to-end `update` operation:
//! create a file, apply updates through the public `rrrdb::update` API,
//! re-read the file and verify the state, plus differential tests against
//! the `rrdtool` oracle (same create + update sequence on both sides,
//! compared via `rrdtool fetch`).

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use crate::common::{assert_fetch_eq, differential_fetch};
use crate::common::{create_det, parse_fetch, rrdtool, spec_single_ds, spec_with_rras, temp_dir};
use rrrdb::{
    update, ConsolidationFunction, DataSourceSpec, DsType, RrdState, Timestamp, UpdateValue,
};

// ============================================================================
// Full scenarios (create → update → re-read)
// ============================================================================

#[test]
fn e2e_single_update_pdp_cnt_1() {
    let dir = temp_dir("p45_it", "single");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec_with_rras(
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
    let dir = temp_dir("p45_it", "seq");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec_with_rras(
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
fn e2e_update_legacy_0003_double_ds_preserves_version_and_integrity() {
    let dir = temp_dir("p45_it", "legacy_0003");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec_single_ds(
        &path,
        base,
        10,
        DataSourceSpec::input("dcnt", DsType::DCounter, 600, None, None),
    ))
    .unwrap();
    let mut bytes = std::fs::read(&path).unwrap();
    assert_eq!(
        &bytes[4..9],
        b"0005\0",
        "create stamps DCOUNTER files as version 0005"
    );
    // Simulate a legacy/foreign file stamped 0003 despite its DCOUNTER DS.
    bytes[4..9].copy_from_slice(b"0003\0");
    std::fs::write(&path, &bytes).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.ds_defs[0].ds_type, DsType::DCounter);

    let err = update(&path, Timestamp::At(base), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(
        matches!(err, rrrdb::Error::InvalidTimestamp(_)),
        "got {err:?}"
    );
    assert_eq!(std::fs::read(&path).unwrap(), bytes);

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(10.0)]).unwrap();
    update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(10.5)]).unwrap();
    let after = std::fs::read(&path).unwrap();
    assert_eq!(&after[4..9], b"0003\0");
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 20);
    assert_eq!(st.pdp_preps[0].last_ds, "10.5");
}

// P64 A10/TA-5: the e2e scenarios ring-wraparound, time-jump, pdp_cnt=3 and
// multi-DS/multi-RRA were trimmed from this file — each keeps exactly one
// public-API copy in p44_rra_update.rs (the ring-focused file).

// ============================================================================
// Errors without corrupting the file
// ============================================================================

#[test]
fn error_timestamp_not_after_last_up_leaves_file_unchanged() {
    let dir = temp_dir("p45_it", "err_ts");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec_with_rras(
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
    let dir = temp_dir("p45_it", "err_count");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec_with_rras(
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
    let dir = temp_dir("p45_it", "err_missing");
    let path = dir.path().join("nope.rrd");
    let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::Io(_)));
}

#[test]
fn error_corrupt_file_is_corrupt_error() {
    let dir = temp_dir("p45_it", "err_corrupt");
    let path = dir.path().join("bad.rrd");
    std::fs::write(&path, b"garbage").unwrap();
    let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, rrrdb::Error::CorruptFile(_)));
}

#[test]
fn error_no_temp_file_leak_after_rejected_update() {
    let dir = temp_dir("p45_it", "err_notmp");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec_with_rras(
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
// Differential tests against the rrdtool oracle
// P64 A10/TA-4 (marked, not removed): these per-step differentials are
// subsumed by the systematic P50 suite (p50_differential.rs); they are
// kept as P45 step regression tests.
// ============================================================================

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_single_update_pdp_cnt_1() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
        "diff_single",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10"],
        &[(base + 10, "42")],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_sequence_of_updates() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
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
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_unknown_value() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
        "diff_u",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:10"],
        &[(base + 10, "42"), (base + 20, "U"), (base + 30, "84")],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_time_jump() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
        "diff_jump",
        base,
        10,
        &["RRA:AVERAGE:0.5:1:20"],
        &[(base + 10, "42"), (base + 50, "84")],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_pdp_cnt_3() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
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
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_max_cf() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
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
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_ring_wraparound() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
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
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_multi_rra() {
    let base = 1_699_999_980i64;
    let (oracle, ours) = differential_fetch(
        "p45_it",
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
    assert_fetch_eq(&oracle, &ours, "differential");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_heartbeat_exceeded() {
    let dir = temp_dir("p45_it", "diff_hb");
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
    create_det(&spec_with_rras(
        &ours,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    // Note: our spec uses heartbeat 600; we need heartbeat 20 for this test.
    // Recreate with heartbeat 20:
    let mut s = spec_with_rras(
        &ours,
        base,
        10,
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    );
    s.data_sources[0] = DataSourceSpec::input("value", DsType::Gauge, 20, None, None);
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
    assert_fetch_eq(&orows, &mrows, "heartbeat");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_rrdtool_info_last_up() {
    // Verify that rrdtool info sees the correct last_up after our updates.
    let dir = temp_dir("p45_it", "diff_info");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    create_det(&spec_with_rras(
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
