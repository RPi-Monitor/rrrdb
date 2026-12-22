//! P41 — integration tests for temporal sequence validation:
//! `resolve_update_time` / `RrdState::resolve_time` must accept a timestamp
//! strictly after the file's `last_up`, reject equal or earlier timestamps
//! with `Error::InvalidTimestamp`, reject timestamps outside the native
//! `time_t` range, and compute the correct step-alignment boundaries.

use std::path::Path;

use crate::common::{assert_approx_eq, ring_value, seed_last_up, temp_dir};
use rrrdb::{
    create_with_cur_row, update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec,
    DsType, Error, RrdState, Timestamp, UpdateValue,
};

fn spec_with_start(path: &Path, start: i64, step: u64) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources: vec![DataSourceSpec::Input {
            name: "value".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 10,
        }],
        overwrite: false,
    }
}

// --- Pure function: resolve_update_time ---
// P64 A10/TA-3: the pure `resolve_update_time` tests were trimmed from this
// file — they duplicated the `src/time_seq.rs` unit tests nearly 1:1. Only
// the wiring tests below (real file via `RrdState::open`) remain here.

// --- RrdState::resolve_time: end-to-end with a real file ---

#[test]
fn rrd_state_resolve_time_against_real_file() {
    let dir = temp_dir("p41_it", "state");
    let path = dir.path().join("x.rrd");
    rrrdb::create(&spec_with_start(&path, 1_700_000_000, 60)).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, 1_700_000_000);
    assert_eq!(st.pdp_step, 60);

    // After last_up, exactly on a step boundary (60 s later).
    let r = st.resolve_time(Timestamp::At(1_700_000_060)).unwrap();
    assert_eq!(r.at, 1_700_000_060);
    assert_eq!(r.elapsed, 60);
    assert_eq!(r.steps_elapsed, 1);
    assert_eq!(r.step_offset, 0);

    // Equal to last_up: rejected.
    let err = st.resolve_time(Timestamp::At(1_700_000_000)).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

    // Before last_up: rejected.
    let err = st.resolve_time(Timestamp::At(1_699_999_999)).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

    // Now: accepted (current time is far past 2023).
    let r = st.resolve_time(Timestamp::Now).unwrap();
    assert!(r.at > 1_700_000_000);
}

#[test]
fn rrd_state_resolve_time_step_offset_within_step() {
    let dir = temp_dir("p41_it", "offset");
    let path = dir.path().join("x.rrd");
    rrrdb::create(&spec_with_start(&path, 1_000_000_000, 300)).unwrap();
    let st = RrdState::open(&path).unwrap();

    // 137 s after start, step = 300 → 0 steps, offset 137.
    let r = st.resolve_time(Timestamp::At(1_000_000_137)).unwrap();
    assert_eq!(r.steps_elapsed, 0);
    assert_eq!(r.step_offset, 137);

    // 300 s after start → exactly 1 step, offset 0.
    let r = st.resolve_time(Timestamp::At(1_000_000_300)).unwrap();
    assert_eq!(r.steps_elapsed, 1);
    assert_eq!(r.step_offset, 0);

    // 301 s → 1 step, offset 1.
    let r = st.resolve_time(Timestamp::At(1_000_000_301)).unwrap();
    assert_eq!(r.steps_elapsed, 1);
    assert_eq!(r.step_offset, 1);
}

#[test]
fn update_pre_epoch_foreign_file_matches_oracle_arithmetic() {
    // Foreign file with last_up = -15 on step 10, updated at -5 and +5.
    // Values verified against RRDtool 1.11.0 (P116): unsigned native
    // arithmetic gives pre_int = 9/post_int = 1 at -5 (PDP value 42, CDP
    // 37.8) and pre_int = 20/post_int = 0 with elapsed_pdp_st = 1 at +5
    // (PDP value 0, CDP 84).
    for (i, (at, expected_pdp_val, expected_ring)) in [(-5_i64, 42.0, 37.8), (5_i64, 0.0, 84.0)]
        .into_iter()
        .enumerate()
    {
        let dir = temp_dir("p41_it", &format!("pre_epoch_{i}"));
        let path = dir.path().join("pre.rrd");
        create_with_cur_row(&spec_with_start(&path, 1_000, 10), &[0]).unwrap();
        seed_last_up(&path, -15);

        update(&path, Timestamp::At(at), &[UpdateValue::Value(42.0)]).unwrap();

        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, at);
        assert_eq!(st.pdp_preps[0].last_ds, "42");
        assert_approx_eq(
            st.pdp_preps[0].scratch[1],
            expected_pdp_val,
            &format!("PDP value at {at}"),
        );
        assert_approx_eq(
            ring_value(&path, 0, 0),
            expected_ring,
            &format!("ring value at {at}"),
        );
    }
}

#[test]
fn rrd_state_resolve_time_rejects_future_last_up_for_now() {
    let dir = temp_dir("p41_it", "future");
    let path = dir.path().join("x.rrd");
    // last_up in the future (year 2038 minus 100 s): Now will be <= last_up.
    // i32::MAX - 100 fits in a time_t on both 32-bit and 64-bit targets.
    let future = i64::from(i32::MAX) - 100;
    rrrdb::create(&spec_with_start(&path, future, 10)).unwrap();
    let st = RrdState::open(&path).unwrap();

    let err = st.resolve_time(Timestamp::Now).unwrap_err();
    assert!(
        matches!(err, Error::InvalidTimestamp(ref m) if m.contains("not after")),
        "got {err:?}"
    );
}
