//! P72 — integration tests for portability and resource guarantees
//! (PLAN.md, Jalon 7): permissions, paths, large files, and concurrent
//! access on the target architectures (ADR-006/ADR-007: Linux x86_64,
//! arm64, armhf).
//!
//! Guarantees under test:
//! - a read-only target file can still be updated (atomic temp+rename in
//!   the same directory, ADR-018/ADR-0018 — the file itself is never opened
//!   for writing);
//! - an unreadable file yields a structured `Error::Io`, not a panic;
//! - paths with spaces, Unicode, relative paths and nested directories
//!   work identically;
//! - files of significant size (tens of MiB) create and update correctly,
//!   and the `MAX_FILE_SIZE` boundary (ADR-015) is enforced;
//! - concurrent `update` calls never corrupt the file and never silently
//!   lose an update: crate writers are serialized by a per-file sidecar
//!   try-lock (P108, ADR-038), so a contender fails immediately with
//!   `Error::Io`/`WouldBlock` (or `InvalidTimestamp` once it acquires the
//!   lock after a later timestamp landed), and the file is always a
//!   complete valid RRD.

use std::path::{Path, PathBuf};

use crate::common::{create_det, minimal_spec, temp_dir};
use rrrdb::{update, CreateSpec, Error, RrdState, Timestamp, UpdateValue, MAX_FILE_SIZE};

// ============================================================================
// Permissions
// ============================================================================

/// A file with mode 0o444 can still be updated: `update` never opens the
/// target for writing — it writes a temp file in the same (writable)
/// directory and `rename(2)`s it over the target.
#[test]
#[cfg(unix)]
fn update_on_readonly_file_succeeds_via_atomic_rename() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("p72_it", "ro_file");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();

    // Make the file read-only.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o444)).unwrap();

    // Update must still succeed (temp + rename in the writable directory).
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);

    // The atomic replace keeps the target's mode (ADR-033).
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o444, "update must not widen the target mode");

    // Restore writable for cleanup (Drop removes the dir anyway, but be tidy).
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// `update` preserves the target's permission bits and uid/gid (ADR-033).
#[test]
#[cfg(unix)]
fn update_preserves_mode_and_ownership() {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let dir = temp_dir("p72_it", "metadata");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let before = std::fs::metadata(&path).unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap();

    let after = std::fs::metadata(&path).unwrap();
    assert_eq!(after.permissions().mode() & 0o777, 0o600);
    assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
}

/// `create` overwriting an existing file keeps its mode (ADR-033).
#[test]
#[cfg(unix)]
fn create_overwrite_preserves_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("p72_it", "create_meta");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();

    let mut spec = minimal_spec_at(&path, base);
    spec.overwrite = true;
    create_det(&spec).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, 0o600);
}

/// A symlink at the target path is followed: the link survives and the real
/// file is updated (ADR-033).
#[test]
#[cfg(unix)]
fn update_follows_symlink_and_keeps_link() {
    use std::os::unix::fs::symlink;

    let dir = temp_dir("p72_it", "symlink");
    let target = dir.path().join("real.rrd");
    let link = dir.path().join("link.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&target, base)).unwrap();
    symlink("real.rrd", &link).unwrap();

    update(&link, Timestamp::At(base + 10), &[UpdateValue::Value(2.0)]).unwrap();

    assert!(
        std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink(),
        "the symlink must not be replaced by a regular file"
    );
    let st = RrdState::open(&target).unwrap();
    assert_eq!(st.last_up, base + 10, "the real target must be updated");
}

/// Hardlinks cannot survive an atomic rename: other names keep the previous
/// inode and data (documented limit, ADR-033).
#[test]
#[cfg(unix)]
fn update_detaches_hardlink_other_name_keeps_old_data() {
    let dir = temp_dir("p72_it", "hardlink");
    let path = dir.path().join("x.rrd");
    let other = dir.path().join("other.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    std::fs::hard_link(&path, &other).unwrap();
    let old = std::fs::read(&other).unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(3.0)]).unwrap();

    assert_eq!(
        std::fs::read(&other).unwrap(),
        old,
        "old inode is untouched"
    );
    assert_ne!(std::fs::read(&path).unwrap(), old, "named path is replaced");
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
}

/// Opening a file with no read permission returns `Error::Io`, never panics.
/// Skipped when running as root (root bypasses permission checks).
#[test]
#[cfg(unix)]
fn open_on_unreadable_file_returns_io_error() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("p72_it", "noread");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o000)).unwrap();

    // Root bypasses permission checks: probe with an actual read.
    if std::fs::read(&path).is_ok() {
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        return;
    }

    let err = RrdState::open(&path).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");

    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

// ============================================================================
// Chemins
// ============================================================================

#[test]
fn create_and_update_with_spaces_in_path() {
    let dir = temp_dir("p72_it", "spaces");
    let sub = dir.path().join("my data dir");
    std::fs::create_dir(&sub).unwrap();
    let path = sub.join("my file.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
}

#[test]
fn create_and_update_with_unicode_path() {
    let dir = temp_dir("p72_it", "unicode");
    let sub = dir.path().join("données_µ");
    std::fs::create_dir(&sub).unwrap();
    let path = sub.join("fichier_été.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(2.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
}

#[test]
fn create_and_update_with_relative_path() {
    let dir = temp_dir("p72_it", "relpath");
    let abs = dir.path().join("rel.rrd");
    // Compute a path relative to the current working directory.
    let cwd = std::env::current_dir().unwrap();
    let rel = make_relative(&abs, &cwd);
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&rel, base)).unwrap();
    update(&rel, Timestamp::At(base + 10), &[UpdateValue::Value(3.0)]).unwrap();
    let st = RrdState::open(&abs).unwrap();
    assert_eq!(st.last_up, base + 10);
}

#[test]
fn create_and_update_in_nested_existing_subdirectory() {
    let dir = temp_dir("p72_it", "nested");
    let deep = dir.path().join("a").join("b").join("c");
    std::fs::create_dir_all(&deep).unwrap();
    let path = deep.join("deep.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(4.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
}

// ============================================================================
// Tailles importantes
// ============================================================================

/// A file of ~8 MiB of ring data (1 000 000 rows × 8 bytes on 64-bit,
/// 4 MiB on 32-bit) creates and updates correctly — well under the
/// `MAX_FILE_SIZE` guard (ADR-015) but large enough to exercise real
/// multi-block I/O.
#[test]
fn create_and_update_large_file() {
    let dir = temp_dir("p72_it", "large");
    let path = dir.path().join("large.rrd");
    let base = 1_700_000_000i64;
    let mut spec = minimal_spec_at(&path, base);
    spec.archives[0].rows = 1_000_000;
    create_det(&spec).unwrap();

    let meta = std::fs::metadata(&path).unwrap();
    assert!(meta.len() > 4_000_000, "file too small: {}", meta.len());

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(9.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
}

/// The `MAX_FILE_SIZE` boundary is enforced before any filesystem access
/// (ADR-015): a spec just over the limit is rejected with `InvalidSpec`
/// and no file is created.
#[test]
fn spec_over_max_file_size_is_rejected_before_fs_access() {
    let dir = temp_dir("p72_it", "maxsize");
    let path = dir.path().join("huge.rrd");
    let mut spec = minimal_spec_at(&path, 1_700_000_000);
    spec.archives[0].rows = MAX_FILE_SIZE / 8 + 1;
    let err = rrrdb::create(&spec).unwrap_err();
    assert!(
        matches!(err, Error::InvalidSpec(ref m) if m.contains("exceeds the maximum")),
        "got {err:?}"
    );
    assert!(!path.exists());
}

// ============================================================================
// Accès concurrents
// ============================================================================

/// N threads call `update` concurrently on the same file with distinct
/// increasing timestamps. Writers are serialized by the sidecar try-lock
/// (ADR-038): contenders fail immediately with `Io`/`WouldBlock`, or with
/// `InvalidTimestamp` if they acquire the lock after a later timestamp
/// already landed — but no update is silently overwritten and the file
/// must remain a complete, valid RRD at all times.
#[test]
fn concurrent_updates_leave_valid_file_no_silent_loss() {
    let dir = temp_dir("p72_it", "concurrent");
    let path = dir.path().join("race.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();

    let n = 8;
    let mut handles = Vec::new();
    for i in 1..=n {
        let p = path.clone();
        let ts = base + 10 * i as i64;
        handles.push(std::thread::spawn(move || {
            update(&p, Timestamp::At(ts), &[UpdateValue::Value(i as f64)])
        }));
    }

    let mut ok_count = 0;
    let mut rejected = 0;
    let mut lock_count = 0;
    for h in handles {
        match h.join().unwrap() {
            Ok(()) => ok_count += 1,
            Err(Error::InvalidTimestamp(_)) => rejected += 1,
            Err(Error::Io(e)) if e.kind() == std::io::ErrorKind::WouldBlock => lock_count += 1,
            Err(e) => panic!("unexpected error: {e:?}"),
        }
    }
    assert!(ok_count >= 1, "at least one update must succeed");
    assert_eq!(
        ok_count + rejected + lock_count,
        n,
        "only Ok, InvalidTimestamp or lock contention (WouldBlock) allowed"
    );

    // The file is a valid RRD and last_up is one of the submitted timestamps.
    let st = RrdState::open(&path).unwrap();
    assert!(
        st.last_up > base,
        "last_up must have advanced: {}",
        st.last_up
    );
    assert!(st.last_up <= base + 10 * n as i64);
    assert!(
        (st.last_up - base) % 10 == 0,
        "last_up must be a submitted timestamp: {}",
        st.last_up
    );
}

/// P104: N threads race to `create` the same path with `overwrite = false`.
/// Exactly one thread must succeed, all others must fail with `FileExists`,
/// the winner's file must never be replaced, and no temp file may remain.
#[test]
fn concurrent_creates_without_overwrite_never_replace_winner() {
    use std::sync::{Arc, Barrier};

    let dir = temp_dir("p72_it", "concurrent_create");
    let base = 1_700_000_000i64;
    let n = 8usize;

    for round in 0..5 {
        let path = dir.path().join(format!("race_{round}.rrd"));
        let barrier = Arc::new(Barrier::new(n));
        let mut handles = Vec::with_capacity(n);

        for i in 0..n {
            let p = path.clone();
            let b = Arc::clone(&barrier);
            let start = base + i as i64 + 1;
            handles.push(std::thread::spawn(move || {
                let spec = minimal_spec_at(&p, start);
                b.wait();
                let res = rrrdb::create(&spec);
                (start, res)
            }));
        }

        let mut winners = Vec::new();
        let mut exists_count = 0usize;
        for h in handles {
            let (start, res) = h.join().unwrap();
            match res {
                Ok(()) => winners.push(start),
                Err(Error::FileExists(_)) => exists_count += 1,
                Err(e) => panic!("round {round}: unexpected error: {e:?}"),
            }
        }

        assert_eq!(winners.len(), 1, "round {round}: exactly one creator wins");
        assert_eq!(
            exists_count,
            n - 1,
            "round {round}: every other creator must get FileExists"
        );
        let st = RrdState::open(&path).unwrap();
        assert_eq!(
            st.last_up, winners[0],
            "round {round}: winner file must not be overwritten"
        );
    }

    let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 5, "no temp file must remain");
}

/// P108/ADR-038: while the sidecar `<path>.lock` is held, `update` and
/// `create(overwrite=true)` fail immediately with `Io`/`WouldBlock`
/// ("could not lock RRD", the oracle's message) and leave the file
/// untouched; releasing the lock lets writers through again, and a
/// no-overwrite `create` on a fresh path creates no sidecar at all.
#[test]
#[cfg(unix)]
fn held_sidecar_lock_rejects_writers_until_released() {
    use std::ffi::c_int;
    use std::os::unix::io::AsRawFd;

    extern "C" {
        fn flock(fd: c_int, operation: c_int) -> c_int;
    }

    let dir = temp_dir("p72_it", "sidecar_lock");
    let path = dir.path().join("locked.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();

    let lock_path = PathBuf::from(format!("{}.lock", path.display()));
    let guard = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .unwrap();
    // LOCK_EX | LOCK_NB
    assert_eq!(unsafe { flock(guard.as_raw_fd(), 2 | 4) }, 0);

    let err = update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(
        matches!(&err, Error::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock
            && e.to_string().contains("could not lock RRD")),
        "update under held lock must fail with WouldBlock, got {err:?}"
    );

    let mut overwrite_spec = minimal_spec_at(&path, base);
    overwrite_spec.overwrite = true;
    let err = rrrdb::create(&overwrite_spec).unwrap_err();
    assert!(
        matches!(&err, Error::Io(e) if e.kind() == std::io::ErrorKind::WouldBlock),
        "overwrite create under held lock must fail with WouldBlock, got {err:?}"
    );
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base, "rejected writers must not touch the file");

    drop(guard);
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap();
    assert!(lock_path.exists(), "the sidecar lock file stays in place");

    // No-overwrite creation takes no lock: a fresh path gets no sidecar.
    let fresh = dir.path().join("fresh.rrd");
    create_det(&minimal_spec_at(&fresh, base)).unwrap();
    assert!(
        !PathBuf::from(format!("{}.lock", fresh.display())).exists(),
        "create(overwrite=false) must not create a sidecar lock file"
    );
}

// ============================================================================
// Helpers
// ============================================================================

fn minimal_spec_at(path: &Path, start: i64) -> CreateSpec {
    let mut spec = minimal_spec(path);
    spec.start = Timestamp::At(start);
    spec
}

/// Computes a relative path from `from` (a directory) to `to`, without
/// external crates. Both must be absolute.
fn make_relative(to: &Path, from: &Path) -> PathBuf {
    let to = to.canonicalize().unwrap_or_else(|_| to.to_path_buf());
    let from = from.canonicalize().unwrap_or_else(|_| from.to_path_buf());
    let mut rel = PathBuf::new();
    let mut to_iter = to.iter();
    let mut from_iter = from.iter();
    // Strip common prefix.
    loop {
        match (to_iter.clone().next(), from_iter.clone().next()) {
            (Some(a), Some(b)) if a == b => {
                to_iter.next();
                from_iter.next();
            }
            _ => break,
        }
    }
    for _ in from_iter {
        rel.push("..");
    }
    for c in to_iter {
        rel.push(c);
    }
    rel
}
