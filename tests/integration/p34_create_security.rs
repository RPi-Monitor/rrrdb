//! P34 — integration tests for the hardening of `create`: size limits,
//! explicit replacement policy (ADR-005), atomic temp+rename strategy, and
//! reproducible I/O errors. Every failure path must leave no partial file at
//! the target path and no leftover temporary file in the directory.

use std::path::{Path, PathBuf};

use rrrdb::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Error, Timestamp,
    MAX_FILE_SIZE,
};

fn temp_dir(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("rrrdb_p34_it_{tag}_{}", std::process::id()));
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

/// Asserts that `dir` contains exactly `expected` entries and none of them
/// is a leftover rrrdb temporary file.
fn assert_no_temp_leak(dir: &Path, expected: usize) {
    let entries: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().file_name())
        .collect();
    assert_eq!(
        entries.len(),
        expected,
        "unexpected entries in {dir:?}: {entries:?}"
    );
    for name in &entries {
        let name = name.to_string_lossy();
        assert!(
            !name.contains("rrrdb-tmp"),
            "leftover temp file in {dir:?}: {name}"
        );
    }
}

#[test]
fn create_rejects_spec_exceeding_max_file_size_without_touching_fs() {
    let dir = temp_dir("maxsize");
    let path = dir.join("huge.rrd");
    let mut spec = minimal_spec(&path);
    spec.archives[0].rows = MAX_FILE_SIZE / 8 + 1;
    let err = rrrdb::create(&spec).unwrap_err();
    assert!(
        matches!(err, Error::InvalidSpec(ref msg) if msg.contains("exceeds the maximum")),
        "got {err:?}"
    );
    assert!(!path.exists());
    assert_no_temp_leak(&dir, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_rejects_overflowing_layout_without_touching_fs() {
    let dir = temp_dir("overflow");
    let path = dir.join("x.rrd");
    let mut spec = minimal_spec(&path);
    spec.archives[0].rows = u64::MAX;
    let err = rrrdb::create(&spec).unwrap_err();
    assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    assert!(!path.exists());
    assert_no_temp_leak(&dir, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_in_missing_directory_is_io_error_without_temp_leak() {
    let dir = temp_dir("missing");
    let path = dir.join("no_such_subdir").join("x.rrd");
    let err = rrrdb::create(&minimal_spec(&path)).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");
    assert!(!path.exists());
    assert_no_temp_leak(&dir, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_with_file_as_parent_is_io_error_without_temp_leak() {
    // The parent "directory" is a regular file: temp creation fails with
    // NotADirectory. Deterministic, no permission games.
    let dir = temp_dir("notdir");
    let blocker = dir.join("blocker");
    std::fs::write(&blocker, b"not a directory").unwrap();
    let path = blocker.join("x.rrd");
    let err = rrrdb::create(&minimal_spec(&path)).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");
    assert!(!path.exists());
    // The blocker file is untouched, no temp next to it.
    assert_eq!(std::fs::read(&blocker).unwrap(), b"not a directory");
    assert_no_temp_leak(&dir, 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_in_readonly_directory_is_io_error_without_temp_leak() {
    // Read-only directory (chmod 0o555). Skipped when running as root:
    // detected by trying to write a probe file.
    let dir = temp_dir("readonly");
    let ro = dir.join("ro");
    std::fs::create_dir(&ro).unwrap();
    let mut perms = std::fs::metadata(&ro).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o555);
    std::fs::set_permissions(&ro, perms).unwrap();

    if std::fs::write(ro.join(".probe"), b"x").is_ok() {
        // We are root: permission checks bypassed, test not meaningful.
        let _ = std::fs::remove_file(ro.join(".probe"));
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&ro, perms).unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
        return;
    }

    let path = ro.join("x.rrd");
    let err = rrrdb::create(&minimal_spec(&path)).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");
    assert!(!path.exists());
    assert_no_temp_leak(&ro, 0);

    let mut perms = std::fs::metadata(&ro).unwrap().permissions();
    std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
    std::fs::set_permissions(&ro, perms).unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_refuses_existing_file_without_overwrite_and_leaves_it_untouched() {
    // ADR-005: FileExists, existing content preserved, no temp leak.
    let dir = temp_dir("exists");
    let path = dir.join("x.rrd");
    std::fs::write(&path, b"sentinel-content").unwrap();
    let err = rrrdb::create(&minimal_spec(&path)).unwrap_err();
    assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
    assert_eq!(std::fs::read(&path).unwrap(), b"sentinel-content");
    assert_no_temp_leak(&dir, 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_with_overwrite_replaces_existing_file_without_temp_leak() {
    let dir = temp_dir("overwrite");
    let path = dir.join("x.rrd");
    std::fs::write(&path, b"old").unwrap();
    let mut spec = minimal_spec(&path);
    spec.overwrite = true;
    rrrdb::create(&spec).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..4], b"RRD\0");
    assert_no_temp_leak(&dir, 1);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_failure_during_rename_leaves_no_temp_file() {
    // Target is an existing directory with overwrite=true: the rename fails
    // (target is a non-empty directory), the temp file must be cleaned up.
    let dir = temp_dir("rename_fail");
    let target = dir.join("occupied");
    std::fs::create_dir(&target).unwrap();
    std::fs::write(target.join("keep"), b"x").unwrap(); // make it non-empty
    let mut spec = minimal_spec(&target);
    spec.overwrite = true;
    let err = rrrdb::create(&spec).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");
    // Only the directory and its content remain: no temp file leak.
    assert_no_temp_leak(&dir, 1);
    assert!(target.join("keep").exists());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_with_invalid_spec_leaves_no_file_and_no_temp() {
    // An invalid spec (step = 0) must fail before any filesystem access.
    let dir = temp_dir("invalid");
    let path = dir.join("x.rrd");
    let mut spec = minimal_spec(&path);
    spec.step = 0;
    let err = rrrdb::create(&spec).unwrap_err();
    assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    assert!(!path.exists());
    assert_no_temp_leak(&dir, 0);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn create_success_leaves_exactly_one_file_and_no_temp() {
    // Happy path: exactly the target file, no temp leak.
    let dir = temp_dir("ok");
    let path = dir.join("ok.rrd");
    rrrdb::create(&minimal_spec(&path)).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..4], b"RRD\0");
    assert_eq!(&bytes[4..9], b"0003\0");
    assert_no_temp_leak(&dir, 1);
    std::fs::remove_dir_all(&dir).unwrap();
}
