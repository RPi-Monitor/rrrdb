//! P32 — integration tests of `create` (minimal case: 1 DS + 1 RRA) against
//! the rrdtool oracle (test-only, never a runtime dependency of the crate).

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf); see p02_format_skeleton.rs for the rationale.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::path::Path;
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::process::Command;

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use crate::common::TempDir;
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use rrrdb::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Error, Timestamp,
};

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p32_it_{tag}"))
}

/// Deterministic `create`: all `cur_row` start at 0 (ADR-023).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn create_det(spec: &CreateSpec) -> Result<(), Error> {
    let zeros = vec![0u64; spec.archives.len()];
    rrrdb::create_with_cur_row(spec, &zeros)
}

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn minimal_spec(path: &Path) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(10),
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

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn rrdtool(args: &[&str], path: &Path) -> std::process::Output {
    Command::new("rrdtool")
        .args(args)
        .arg(path)
        .output()
        .expect("rrdtool must be installed for tests (oracle)")
}

/// A file created by `create` must be recognized by the rrdtool oracle with
/// exactly the requested metadata (`info` and `dump`).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_minimal_matches_rrdtool_info_and_dump() {
    let dir = temp_dir("oracle");
    let path = dir.path().join("min.rrd");
    create_det(&minimal_spec(&path)).unwrap();

    let out = rrdtool(&["info"], &path);
    assert!(
        out.status.success(),
        "rrdtool info failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let info = String::from_utf8_lossy(&out.stdout).replace(',', ".");
    for expected in [
        "rrd_version = \"0003\"",
        "ds[value].type = \"GAUGE\"",
        "ds[value].minimal_heartbeat = 600",
        "ds[value].min = NaN",
        "ds[value].max = NaN",
        "ds[value].last_ds = \"U\"",
        "ds[value].value = NaN",
        "ds[value].unknown_sec = 0",
        "rra[0].cf = \"AVERAGE\"",
        "rra[0].rows = 10",
        "rra[0].pdp_per_row = 1",
        "rra[0].xff = 5.0000000000e-01",
        "rra[0].cur_row = 0",
        "rra[0].cdp_prep[0].value = NaN",
        "step = 10",
        "last_update = 10",
    ] {
        assert!(
            info.contains(expected),
            "rrdtool info missing {expected:?}\n{info}"
        );
    }

    let out = rrdtool(&["dump"], &path);
    assert!(
        out.status.success(),
        "rrdtool dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dump = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "<version>0003</version>",
        "<step>10</step>",
        "<lastupdate>10</lastupdate>",
        "<name> value </name>",
        "<type> GAUGE </type>",
        "<minimal_heartbeat>600</minimal_heartbeat>",
        "<last_ds>U</last_ds>",
        "<value>NaN</value>",
        "<cf>AVERAGE</cf>",
        "<pdp_per_row>1</pdp_per_row>",
    ] {
        assert!(
            dump.contains(expected),
            "rrdtool dump missing {expected:?}\n{dump}"
        );
    }
    let nan_rows = dump.matches("<row><v>NaN</v></row>").count();
    assert_eq!(nan_rows, 10, "expected only NaN rows");
}

/// `Timestamp::Now` must initialize `last_update` to the current time.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_with_now_start_sets_last_update_near_now() {
    let dir = temp_dir("now");
    let path = dir.path().join("now.rrd");
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    let mut spec = minimal_spec(&path);
    spec.start = Timestamp::Now;
    create_det(&spec).unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;

    let out = rrdtool(&["info"], &path);
    assert!(out.status.success());
    let info = String::from_utf8_lossy(&out.stdout);
    let line = info
        .lines()
        .find(|l| l.starts_with("last_update = "))
        .expect("last_update line");
    let last_update: i64 = line
        .trim_start_matches("last_update = ")
        .parse()
        .expect("integer last_update");
    assert!(
        before <= last_update && last_update <= after,
        "last_update={last_update} not in [{before}, {after}]"
    );
}

/// A target inside a missing directory must fail with `Error::Io` and leave
/// nothing behind (no partial file, no temp file).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_in_missing_directory_fails_with_io_and_leaves_nothing() {
    let dir = temp_dir("missing");
    let path = dir.path().join("no_such_subdir").join("x.rrd");
    let err = create_det(&minimal_spec(&path)).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");
    assert!(!path.exists());
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}

/// ADR-005: an existing file without `overwrite` fails with `FileExists` and
/// is left untouched; with `overwrite` it is replaced by a valid RRD file.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_existing_file_requires_overwrite() {
    let dir = temp_dir("exists");
    let path = dir.path().join("x.rrd");
    std::fs::write(&path, b"sentinel").unwrap();

    let err = create_det(&minimal_spec(&path)).unwrap_err();
    assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");

    let mut spec = minimal_spec(&path);
    spec.overwrite = true;
    create_det(&spec).unwrap();
    let out = rrdtool(&["info"], &path);
    assert!(
        out.status.success(),
        "replaced file must be a valid RRD file: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    // No temp file left next to the target.
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
}

/// An invalid spec must be rejected before any filesystem access.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_rejects_invalid_spec_without_touching_the_filesystem() {
    let dir = temp_dir("invalid");
    let path = dir.path().join("x.rrd");
    let mut spec = minimal_spec(&path);
    spec.step = 0;
    let err = create_det(&spec).unwrap_err();
    assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
}
