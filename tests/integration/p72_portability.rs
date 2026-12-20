//! P72 — integration tests for portability and resource guarantees
//! (PLAN.md, Jalon 7): permissions, paths, large files, and concurrent
//! access on the target architectures (ADR-0006/ADR-0007: Linux x86_64,
//! i686, arm64, armhf).
//!
//! Guarantees under test:
//! - a read-only target file can still be updated (atomic temp+rename in
//!   the same directory, ADR-0018 — the file itself is never opened for
//!   writing), and the replacement is a fresh file: old permissions,
//!   ownership and symlinks are not preserved;
//! - an unreadable file yields a structured `Error::Io`, not a panic;
//! - paths with spaces, Unicode, relative paths and nested directories
//!   work identically;
//! - files of significant size (tens of MiB) create and update correctly,
//!   and the `MAX_FILE_SIZE` boundary (ADR-0015) is enforced;
//! - concurrent `update` calls are not serialized (last rename wins): calls
//!   may succeed or fail with `InvalidTimestamp` when they read an advanced
//!   state, and the file is always a complete, valid RRD.

use std::path::{Path, PathBuf};

use crate::common::{create_det, minimal_spec, temp_dir};
use rrrdb::{update, CreateSpec, Error, RrdState, Timestamp, UpdateValue, MAX_FILE_SIZE};

// ============================================================================
// Permissions
// ============================================================================

/// A file with mode 0o444 can still be updated: `update` never opens the
/// target for writing — it writes a temp file in the same (writable)
/// directory and `rename(2)`s it over the target. The replacement is a new
/// file and gets the default permissions, not the old mode (ADR-0018).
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

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);

    // The replacement is created with the process defaults, not the old mode.
    let fresh = dir.path().join("fresh.rrd");
    std::fs::write(&fresh, b"x").unwrap();
    let default_mode = std::fs::metadata(&fresh).unwrap().permissions().mode() & 0o777;
    std::fs::remove_file(&fresh).unwrap();
    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode, default_mode, "replacement uses default permissions");

    // Restore writable for cleanup (Drop removes the dir anyway, but be tidy).
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
}

/// `update` replaces the file with a new one; the target's old permission
/// bits (including execute bits) are not copied (ADR-0018).
#[test]
#[cfg(unix)]
fn update_does_not_preserve_target_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("p72_it", "metadata");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode & 0o111, 0, "new file must not inherit execute bits");
    assert_ne!(mode, 0o700, "old mode must not be copied");
}

/// `create` overwriting an existing file writes a new file and does not keep
/// the old mode (ADR-0018).
#[test]
#[cfg(unix)]
fn create_overwrite_does_not_preserve_mode() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("p72_it", "create_meta");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&path, base)).unwrap();
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

    let mut spec = minimal_spec_at(&path, base);
    spec.overwrite = true;
    create_det(&spec).unwrap();

    let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
    assert_eq!(mode & 0o111, 0, "new file must not inherit execute bits");
    assert_ne!(mode, 0o700, "old mode must not be copied");
}

/// A symlink at the target path is replaced by the new regular file; the old
/// link target is left untouched (ADR-0018).
#[test]
#[cfg(unix)]
fn update_replaces_symlink_with_regular_file() {
    use std::os::unix::fs::symlink;

    let dir = temp_dir("p72_it", "symlink");
    let target = dir.path().join("real.rrd");
    let link = dir.path().join("link.rrd");
    let base = 1_700_000_000i64;
    create_det(&minimal_spec_at(&target, base)).unwrap();
    symlink("real.rrd", &link).unwrap();

    update(&link, Timestamp::At(base + 10), &[UpdateValue::Value(2.0)]).unwrap();

    let link_meta = std::fs::symlink_metadata(&link).unwrap();
    assert!(
        !link_meta.file_type().is_symlink(),
        "the symlink must be replaced by a regular file"
    );
    assert!(link_meta.file_type().is_file());
    let st = RrdState::open(&link).unwrap();
    assert_eq!(st.last_up, base + 10, "the new regular file is updated");
    let target_st = RrdState::open(&target).unwrap();
    assert_eq!(
        target_st.last_up, base,
        "the old symlink target must be untouched"
    );
}

/// Hardlinks cannot survive an atomic rename: other names keep the previous
/// inode and data (documented limit, ADR-0018).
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
/// increasing timestamps. Writers are not serialized (ADR-0018): a call
/// succeeds or fails with `InvalidTimestamp` when it read a state already
/// advanced past its timestamp. A stale read may overwrite another call's
/// result (last rename wins), but the file must remain a complete, valid RRD
/// whose timestamp is one of the submitted ones.
#[test]
fn concurrent_updates_leave_valid_file_last_rename_wins() {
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
    for h in handles {
        match h.join().unwrap() {
            Ok(()) => ok_count += 1,
            Err(Error::InvalidTimestamp(_)) => rejected += 1,
            Err(e) => panic!("unexpected error: {e:?}"),
        }
    }
    assert!(ok_count >= 1, "at least one update must succeed");
    assert_eq!(
        ok_count + rejected,
        n,
        "only Ok or InvalidTimestamp allowed"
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
    let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1, "no temp file must remain");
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
