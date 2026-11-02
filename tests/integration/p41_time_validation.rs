//! P41 — integration tests for temporal sequence validation:
//! `resolve_update_time` / `RrdState::resolve_time` must accept a timestamp
//! strictly after the file's `last_up`, reject equal or earlier timestamps
//! with `Error::InvalidTimestamp`, reject timestamps outside the native
//! `time_t` range, and compute the correct step-alignment boundaries.

use std::path::{Path, PathBuf};

use rrrdb::{
    resolve_update_time, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    Error, RrdState, Timestamp,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rrrdb_p41_it_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    dir
}

fn spec_with_start(path: &Path, start: i64, step: u64) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources: vec![DataSourceSpec {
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

#[test]
fn resolve_accepts_time_after_last_up() {
    let r = resolve_update_time(1_000, 10, Timestamp::At(1_001)).unwrap();
    assert_eq!(r.at, 1_001);
    assert_eq!(r.elapsed, 1);
    assert_eq!(r.steps_elapsed, 0);
    assert_eq!(r.step_offset, 1);
}

#[test]
fn resolve_rejects_time_equal_to_last_up() {
    let err = resolve_update_time(1_000, 10, Timestamp::At(1_000)).unwrap_err();
    assert!(
        matches!(err, Error::InvalidTimestamp(ref m) if m.contains("not after")),
        "got {err:?}"
    );
}

#[test]
fn resolve_rejects_time_before_last_up() {
    for t in [0i64, 999, -1] {
        let err = resolve_update_time(1_000, 10, Timestamp::At(t)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("not after")),
            "t={t}: got {err:?}"
        );
    }
}

#[test]
fn resolve_computes_step_boundaries() {
    // Exactly on a step boundary: elapsed = 30, step = 10 → 3 steps, offset 0.
    let r = resolve_update_time(1_000, 10, Timestamp::At(1_030)).unwrap();
    assert_eq!(r.steps_elapsed, 3);
    assert_eq!(r.step_offset, 0);

    // One second before a boundary: elapsed = 29 → 2 steps, offset 9.
    let r = resolve_update_time(1_000, 10, Timestamp::At(1_029)).unwrap();
    assert_eq!(r.steps_elapsed, 2);
    assert_eq!(r.step_offset, 9);

    // One second after a boundary: elapsed = 31 → 3 steps, offset 1.
    let r = resolve_update_time(1_000, 10, Timestamp::At(1_031)).unwrap();
    assert_eq!(r.steps_elapsed, 3);
    assert_eq!(r.step_offset, 1);
}

#[test]
fn resolve_handles_large_time_jump() {
    // 1 year ≈ 31_536_000 s, step = 60 → 525_600 steps.
    let r = resolve_update_time(0, 60, Timestamp::At(31_536_000)).unwrap();
    assert_eq!(r.elapsed, 31_536_000);
    assert_eq!(r.steps_elapsed, 525_600);
    assert_eq!(r.step_offset, 0);
}

#[test]
fn resolve_rejects_elapsed_overflow() {
    // at = i64::MAX, last_up = -1 → at - last_up overflows i64.
    // Only meaningful on 64-bit targets where i64::MAX fits in a time_t.
    #[cfg(target_pointer_width = "64")]
    {
        let err = resolve_update_time(-1, 10, Timestamp::At(i64::MAX)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("overflows")),
            "got {err:?}"
        );
    }
    // On 32-bit, i64::MAX is rejected as out of time_t range before the
    // elapsed computation; verify that path too.
    #[cfg(target_pointer_width = "32")]
    {
        let err = resolve_update_time(-1, 10, Timestamp::At(i64::MAX)).unwrap_err();
        assert!(
            matches!(err, Error::InvalidTimestamp(ref m) if m.contains("time_t")),
            "got {err:?}"
        );
    }
}

#[test]
fn resolve_rejects_zero_step() {
    let err = resolve_update_time(0, 0, Timestamp::At(1)).unwrap_err();
    assert!(
        matches!(err, Error::InvalidTimestamp(ref m) if m.contains("step")),
        "got {err:?}"
    );
}

#[test]
fn resolve_now_uses_system_clock() {
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let r = resolve_update_time(0, 10, Timestamp::Now).unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert!(
        before <= r.at && r.at <= after,
        "at={} not in [{before},{after}]",
        r.at
    );
}

// --- RrdState::resolve_time: end-to-end with a real file ---

#[test]
fn rrd_state_resolve_time_against_real_file() {
    let dir = temp_dir("state");
    let path = dir.join("x.rrd");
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

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rrd_state_resolve_time_step_offset_within_step() {
    let dir = temp_dir("offset");
    let path = dir.join("x.rrd");
    rrrdb::create(&spec_with_start(&path, 0, 300)).unwrap();
    let st = RrdState::open(&path).unwrap();

    // 137 s after start, step = 300 → 0 steps, offset 137.
    let r = st.resolve_time(Timestamp::At(137)).unwrap();
    assert_eq!(r.steps_elapsed, 0);
    assert_eq!(r.step_offset, 137);

    // 300 s after start → exactly 1 step, offset 0.
    let r = st.resolve_time(Timestamp::At(300)).unwrap();
    assert_eq!(r.steps_elapsed, 1);
    assert_eq!(r.step_offset, 0);

    // 301 s → 1 step, offset 1.
    let r = st.resolve_time(Timestamp::At(301)).unwrap();
    assert_eq!(r.steps_elapsed, 1);
    assert_eq!(r.step_offset, 1);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn rrd_state_resolve_time_rejects_future_last_up_for_now() {
    let dir = temp_dir("future");
    let path = dir.join("x.rrd");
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

    std::fs::remove_dir_all(&dir).unwrap();
}
