//! P40 — integration tests for reading and validating an existing RRD file:
//! `RrdState::open` / `RrdState::from_bytes` must accept files produced by
//! `create` and reject, with `Error::CorruptFile`, any file that is not a
//! complete, consistent version-`0003` RRD image (bad magic/version, header
//! truncated at any boundary, invalid indices, wrong length).

use std::path::{Path, PathBuf};

use rrrdb::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Error, RrdState,
    Timestamp,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rrrdb_p40_it_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir(&dir).unwrap();
    dir
}

fn minimal_spec(path: &Path) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(0),
        step: 10,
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

fn multi_spec(path: &Path) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(1_700_000_000),
        step: 60,
        data_sources: vec![
            DataSourceSpec {
                name: "cpu".into(),
                ds_type: DsType::Derive,
                heartbeat: 300,
                min: Some(0.0),
                max: Some(100.0),
            },
            DataSourceSpec {
                name: "mem".into(),
                ds_type: DsType::Gauge,
                heartbeat: 600,
                min: None,
                max: None,
            },
        ],
        archives: vec![
            ArchiveSpec {
                cf: ConsolidationFunction::Average,
                xff: 0.5,
                pdp_per_cdp: 1,
                rows: 10,
            },
            ArchiveSpec {
                cf: ConsolidationFunction::Maximum,
                xff: 0.9,
                pdp_per_cdp: 6,
                rows: 20,
            },
        ],
        overwrite: false,
    }
}

#[test]
fn open_validates_a_file_created_by_create() {
    let dir = temp_dir("valid");
    let path = dir.join("min.rrd");
    rrrdb::create(&minimal_spec(&path)).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.ds_cnt, 1);
    assert_eq!(st.rra_cnt, 1);
    assert_eq!(st.pdp_step, 10);
    assert_eq!(st.last_up, 0);
    assert_eq!(st.last_up_usec, 0);
    assert_eq!(st.ds_defs.len(), 1);
    assert_eq!(st.ds_defs[0].name, "value");
    assert_eq!(st.ds_defs[0].ds_type, DsType::Gauge);
    assert_eq!(st.ds_defs[0].heartbeat, 600);
    assert_eq!(st.ds_defs[0].min, None);
    assert_eq!(st.ds_defs[0].max, None);
    assert_eq!(st.rra_defs.len(), 1);
    assert_eq!(st.rra_defs[0].cf, ConsolidationFunction::Average);
    assert_eq!(st.rra_defs[0].xff, 0.5);
    assert_eq!(st.rra_defs[0].pdp_cnt, 1);
    assert_eq!(st.rra_defs[0].row_cnt, 10);
    assert_eq!(st.rra_ptrs, vec![0]);
    assert_eq!(st.pdp_preps.len(), 1);
    assert_eq!(st.pdp_preps[0].last_ds, "U");
    assert!(st.pdp_preps[0].scratch[1].is_nan());
    assert_eq!(st.cdp_preps.len(), 1);
    assert!(st.cdp_preps[0].scratch[0].is_nan());
    // The validated layout matches the real file size; the data section holds
    // rows * ds_cnt doubles after data_off.
    let file_len = std::fs::metadata(&path).unwrap().len() as usize;
    assert_eq!(st.layout.total_len, file_len);
    assert_eq!(file_len - st.layout.data_off, 10 * 8);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn open_validates_a_multi_ds_rra_file() {
    let dir = temp_dir("multi");
    let path = dir.join("multi.rrd");
    rrrdb::create(&multi_spec(&path)).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.ds_cnt, 2);
    assert_eq!(st.rra_cnt, 2);
    assert_eq!(st.pdp_step, 60);
    assert_eq!(st.last_up, 1_700_000_000);
    assert_eq!(st.ds_defs[0].name, "cpu");
    assert_eq!(st.ds_defs[0].ds_type, DsType::Derive);
    assert_eq!(st.ds_defs[0].min, Some(0.0));
    assert_eq!(st.ds_defs[0].max, Some(100.0));
    assert_eq!(st.ds_defs[1].name, "mem");
    assert_eq!(st.rra_defs[1].cf, ConsolidationFunction::Maximum);
    assert_eq!(st.rra_defs[1].pdp_cnt, 6);
    assert_eq!(st.rra_defs[1].row_cnt, 20);
    assert_eq!(st.rra_ptrs, vec![0, 0]);
    assert_eq!(st.pdp_preps.len(), 2);
    // cdp_prep holds ds_cnt * rra_cnt entries.
    assert_eq!(st.cdp_preps.len(), 4);
    // Data section: (10 + 20) rows * 2 DS * 8 bytes.
    let file_len = std::fs::metadata(&path).unwrap().len() as usize;
    assert_eq!(file_len - st.layout.data_off, (10 + 20) * 2 * 8);

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn open_rejects_a_file_with_a_bad_magic() {
    let dir = temp_dir("badmagic");
    let path = dir.join("bad.rrd");
    std::fs::write(&path, b"NOT_AN_RRD_FILE_AT_ALL........").unwrap();
    let err = RrdState::open(&path).unwrap_err();
    assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn open_rejects_a_file_with_a_bad_version() {
    let dir = temp_dir("badversion");
    let path = dir.join("min.rrd");
    rrrdb::create(&minimal_spec(&path)).unwrap();
    // Overwrite the version field (bytes 4..9) with "0004\0".
    let mut bytes = std::fs::read(&path).unwrap();
    bytes[4..9].copy_from_slice(b"0004\0");
    std::fs::write(&path, &bytes).unwrap();
    let err = RrdState::open(&path).unwrap_err();
    assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn from_bytes_rejects_every_truncation_and_any_extra_byte() {
    let dir = temp_dir("trunc");
    let path = dir.join("min.rrd");
    rrrdb::create(&minimal_spec(&path)).unwrap();
    let bytes = std::fs::read(&path).unwrap();

    // The complete image is accepted.
    assert!(RrdState::from_bytes(&bytes).is_ok());
    // Every strict prefix (truncation at any boundary, including inside a
    // structure) is rejected.
    for len in 0..bytes.len() {
        assert!(
            RrdState::from_bytes(&bytes[..len]).is_err(),
            "prefix of {len} bytes must be rejected"
        );
    }
    // One extra trailing byte is rejected (length mismatch).
    let mut longer = bytes.clone();
    longer.push(0);
    let err = RrdState::from_bytes(&longer).unwrap_err();
    assert!(
        matches!(err, Error::CorruptFile(ref m) if m.contains("length mismatch")),
        "got {err:?}"
    );

    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn open_rejects_a_truncated_file_on_disk() {
    let dir = temp_dir("truncdisk");
    let path = dir.join("min.rrd");
    rrrdb::create(&minimal_spec(&path)).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    // Cut the file in the middle of the header (before the data section).
    std::fs::write(&path, &bytes[..bytes.len() / 2]).unwrap();
    let err = RrdState::open(&path).unwrap_err();
    assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn open_missing_file_is_an_io_error() {
    let dir = temp_dir("missing");
    let path = dir.join("no_such_file.rrd");
    let err = RrdState::open(&path).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");
    std::fs::remove_dir_all(&dir).unwrap();
}
