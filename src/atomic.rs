//! Shared atomic file write used by both [`crate::create`] and
//! [`crate::update`] (P64 A1, audit finding CA-1).
//!
//! The file is swapped by a single atomic `rename(2)`: a temporary file is
//! created in the same directory as the target (same filesystem, so the
//! rename is atomic), fully written, **fsync'd**, then renamed over the
//! target. On any error the temporary file is removed and the target is
//! left untouched, so the file at `path` is always either the complete
//! previous state or the complete new state — never a partial mix.
//!
//! ADR-024 extends ADR-018: the pre-rename fsync applies to `create` as
//! well as to `update`, through this one shared helper.
//!
//! Metadata of an existing target is carried over to the replacement
//! (ADR-033): permission bits are copied with the setuid/setgid/sticky bits
//! masked off, uid/gid are restored with `chown` (or the write fails), and
//! a symlink target is replaced instead of the symlink itself. Hardlinks,
//! ACLs and extended attributes are not preserved — see
//! `docs/update-integrity.md`.

use std::io::{self, Write};
use std::os::unix::fs::{chown, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use crate::error::Error;

/// A writable sink that can also be flushed to stable storage.
///
/// `std::fs::File` implements it via `fsync`. Tests implement it with a
/// sink that can be told to fail at the write or sync phase, so each
/// phase of the atomic write can be fault-injected (P46).
pub(crate) trait SyncWrite: Write {
    /// Flushes all buffered data to stable storage.
    fn sync_all(&mut self) -> io::Result<()>;
}

impl SyncWrite for std::fs::File {
    fn sync_all(&mut self) -> io::Result<()> {
        std::fs::File::sync_all(self)
    }
}

/// Opens `tmp` as a brand-new file for writing: the real temp-file opener
/// shared by every atomic write.
pub(crate) fn open_tmp_file(tmp: &Path) -> io::Result<std::fs::File> {
    use std::fs::OpenOptions;

    OpenOptions::new().write(true).create_new(true).open(tmp)
}

/// Builds the temporary-file path used by the atomic write: same directory
/// as `path` (same filesystem, so `rename` is atomic), hidden, and unique
/// per process and per call.
pub(crate) fn temp_path_for(path: &Path) -> Result<PathBuf, Error> {
    let dir = path.parent().unwrap_or_else(|| Path::new(""));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::InvalidSpec(format!("invalid target path: {}", path.display())))?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    Ok(dir.join(format!(
        ".{file_name}.rrrdb-tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Metadata of an existing target that the atomic replace must keep
/// (ADR-033).
struct TargetMeta {
    mode: u32,
    uid: u32,
    gid: u32,
}

impl TargetMeta {
    fn capture(meta: &std::fs::Metadata) -> Self {
        Self {
            // Privilege bits are deliberately dropped: propagating them to
            // the newly written file would widen permissions (ADR-033).
            mode: meta.permissions().mode() & 0o777,
            uid: meta.uid(),
            gid: meta.gid(),
        }
    }

    /// Applies the captured metadata to the temp file before it receives
    /// any data. A failure (e.g. `chown` without the required privilege)
    /// aborts the write, so ownership never changes silently.
    fn apply(&self, tmp: &Path) -> io::Result<()> {
        std::fs::set_permissions(tmp, std::fs::Permissions::from_mode(self.mode))?;
        chown(tmp, Some(self.uid), Some(self.gid))
    }
}

/// Resolves `path` to the file the rename must replace, plus its metadata.
///
/// An existing symlink is followed so the link survives and its target is
/// replaced (ADR-033). A missing path (creation, or a broken symlink) is
/// used as-is and has no metadata to preserve.
fn resolve_target(path: &Path) -> Result<(PathBuf, Option<TargetMeta>), Error> {
    match std::fs::canonicalize(path) {
        Ok(real) => {
            let meta = std::fs::metadata(&real)
                .ok()
                .map(|m| TargetMeta::capture(&m));
            Ok((real, meta))
        }
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((path.to_path_buf(), None)),
        Err(e) => Err(e.into()),
    }
}

/// Total grace window for re-trying a contended lock (P108, ADR-038, ADR-040
/// amendment in the step report): a child forked from this process (e.g. a
/// subprocess spawned by another thread of the calling application)
/// transiently inherits the open file description — and its lock — until
/// it execs, which can make a released lock look held for a few
/// milliseconds. Re-trying within this budget rides out that artifact
/// without turning the oracle's try-lock into a blocking lock: a real
/// holder still yields `WouldBlock` once the budget is spent.
const LOCK_GRACE: std::time::Duration = std::time::Duration::from_millis(100);
const LOCK_RETRY_STEP: std::time::Duration = std::time::Duration::from_millis(1);

/// Takes the exclusive non-blocking lock via `try_lock`, riding out the
/// bounded fork-artifact grace window (P108, ADR-038 as revised by ADR-040).
///
/// `std::fs::File::try_lock` is `flock(LOCK_EX | LOCK_NB)` on Linux, so
/// locks stay per open-file description and threads of the same process
/// exclude each other — unlike POSIX `fcntl` locks, which are per process
/// (the oracle CLI can use `fcntl` because each invocation is its own
/// process). Sustained contention yields `Error::Io` with kind
/// `WouldBlock` and the oracle's message; any other failure propagates as
/// the raw OS error and the caller may retry the whole operation.
///
/// The lock attempt is a closure so tests can inject failures without FFI
/// (ADR-040): production passes `|| file.try_lock()`.
fn lock_with_grace(
    mut try_lock: impl FnMut() -> Result<(), std::fs::TryLockError>,
) -> Result<(), Error> {
    let start = std::time::Instant::now();
    loop {
        match try_lock() {
            Ok(()) => return Ok(()),
            Err(std::fs::TryLockError::WouldBlock) => {
                if start.elapsed() >= LOCK_GRACE {
                    return Err(Error::Io(io::Error::new(
                        io::ErrorKind::WouldBlock,
                        "could not lock RRD",
                    )));
                }
                std::thread::sleep(LOCK_RETRY_STEP);
            }
            Err(std::fs::TryLockError::Error(e)) => return Err(e.into()),
        }
    }
}

/// Sidecar lock path for `path`: `<resolved target>.lock` (ADR-038). An
/// existing symlink is followed through [`resolve_target`], so locks taken
/// through different links to the same file still exclude each other.
fn lock_path_for(path: &Path) -> Result<PathBuf, Error> {
    let (resolved, _meta) = resolve_target(path)?;
    // Same contract as `temp_path_for`: a path without a file name (e.g.
    // "/") is an invalid target, rejected before touching the filesystem.
    if resolved.file_name().is_none() {
        return Err(Error::InvalidSpec(format!(
            "invalid target path: {}",
            path.display()
        )));
    }
    let mut lock_path = resolved.into_os_string();
    lock_path.push(".lock");
    Ok(PathBuf::from(lock_path))
}

/// Acquires the per-file writer lock for `path`, creating the sidecar
/// `<path>.lock` file if needed (P108, ADR-038).
///
/// The returned file is the guard: the exclusive try-lock is held until it
/// is dropped (close releases it, including on process death). The sidecar
/// file itself is intentionally never removed — unlinking it would let two
/// processes lock different inodes under the same name. It is opened
/// write+create; if that is refused for permission reasons, an existing
/// sidecar is reopened read-only (an exclusive `try_lock` (flock LOCK_EX) works on a read-only
/// fd), so a sidecar created by another user stays usable.
///
/// shortcut: try-lock only (oracle default) plus the bounded fork-artifact
/// grace window of [`lock_with_grace`]; blocking or `RRD_LOCKING`-style
/// modes are added only when a caller needs waiting instead of retrying.
pub(crate) fn lock_target(path: &Path) -> Result<std::fs::File, Error> {
    let lock_path = lock_path_for(path)?;
    let file = match std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
    {
        Ok(file) => file,
        // Another user's sidecar (default mode 0644): reopen read-only —
        // an exclusive `try_lock` (flock LOCK_EX) works on a read-only fd. If that also fails,
        // the original permission error propagates (it names the real
        // cause, e.g. a read-only directory with no sidecar yet).
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => {
            match std::fs::OpenOptions::new().read(true).open(&lock_path) {
                Ok(file) => file,
                Err(_) => return Err(e.into()),
            }
        }
        Err(e) => return Err(e.into()),
    };
    lock_with_grace(|| file.try_lock())?;
    Ok(file)
}

/// Publishes `tmp` at `path` without replacing an existing entry.
///
/// Uses `hard_link` so the check-and-publish step is a single atomic kernel
/// operation (`EEXIST` → [`Error::FileExists`], including on symlinks).
fn publish_no_replace(tmp: &Path, path: &Path) -> Result<(), Error> {
    match std::fs::hard_link(tmp, path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            Err(Error::FileExists(path.display().to_string()))
        }
        Err(e) => Err(e.into()),
    }
}

/// Core of the atomic write, with an injectable temp-file opener so tests
/// can fail each phase independently (P46 fault injection).
///
/// When `replace` is `true`, an existing symlink is resolved and its target's
/// metadata is carried over before `rename(2)` swaps the file. When `replace`
/// is `false` (P104), the temp file is published via [`publish_no_replace`]
/// (`hard_link`), so a concurrently created target is never overwritten. On
/// completion or error, the temporary entry is removed.
pub(crate) fn write_atomic_with<W, F, G>(
    path: &Path,
    replace: bool,
    open_tmp: F,
    write: G,
) -> Result<(), Error>
where
    W: SyncWrite,
    F: FnOnce(&Path) -> io::Result<W>,
    G: FnOnce(&mut W) -> Result<(), Error>,
{
    let (path, target) = if replace {
        resolve_target(path)?
    } else {
        (path.to_path_buf(), None)
    };
    let tmp = temp_path_for(&path)?;
    let result = (|| -> Result<(), Error> {
        let mut file = open_tmp(&tmp)?;
        if let Some(meta) = &target {
            meta.apply(&tmp)?;
        }
        write(&mut file)?;
        file.sync_all()?;
        if replace {
            std::fs::rename(&tmp, &path)?;
        } else {
            publish_no_replace(&tmp, &path)?;
        }
        Ok(())
    })();
    // Best-effort cleanup: `hard_link` keeps `tmp` on success and any error
    // before `rename` may leave `tmp` behind; after `rename` this is a no-op.
    let _ = std::fs::remove_file(&tmp);
    result
}

/// Byte-slice variant of [`write_atomic_with`], with an injectable
/// temp-file opener (P46 fault injection).
pub(crate) fn write_bytes_atomic_with<W, F>(
    path: &Path,
    bytes: &[u8],
    open_tmp: F,
) -> Result<(), Error>
where
    W: SyncWrite,
    F: FnOnce(&Path) -> io::Result<W>,
{
    write_atomic_with(path, true, open_tmp, |file| {
        file.write_all(bytes)?;
        Ok(())
    })
}

/// Writes `bytes` atomically to `path`: temp file in the same directory,
/// fully written and fsync'd, then renamed over `path`. On error the temp
/// file is removed and the original file is left untouched (P46).
pub(crate) fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    write_bytes_atomic_with(path, bytes, open_tmp_file)
}

/// Fault-injection helpers shared by the atomic-write tests of `atomic.rs`,
/// `lib.rs` and `update.rs` (P46, P64 A1) — one sink definition instead of
/// a copy per module.
#[cfg(test)]
pub(crate) mod testkit {
    use super::{io, SyncWrite, Write};
    use std::path::Path;

    /// Test sink wrapping a real temp file, able to fail at the write or
    /// sync phase on demand.
    pub(crate) struct InjectSink {
        file: std::fs::File,
        fail_write: bool,
        fail_sync: bool,
    }

    impl Write for InjectSink {
        fn write(&mut self, data: &[u8]) -> io::Result<usize> {
            if self.fail_write {
                // EIO: simulated disk error during write.
                return Err(io::Error::from_raw_os_error(5));
            }
            self.file.write(data)
        }
        fn flush(&mut self) -> io::Result<()> {
            self.file.flush()
        }
    }

    impl SyncWrite for InjectSink {
        fn sync_all(&mut self) -> io::Result<()> {
            if self.fail_sync {
                // EIO: simulated disk error during fsync.
                return Err(io::Error::from_raw_os_error(5));
            }
            self.file.sync_all()
        }
    }

    /// Opens a real temp file (so cleanup of a real temp is exercised),
    /// then wraps it in an [`InjectSink`] with the requested failure flags.
    pub(crate) fn open_real_then_inject(
        fail_write: bool,
        fail_sync: bool,
    ) -> impl FnOnce(&Path) -> io::Result<InjectSink> {
        move |tmp| {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(tmp)?;
            Ok(InjectSink {
                file,
                fail_write,
                fail_sync,
            })
        }
    }
}

#[cfg(test)]
mod tests {
    use super::testkit::open_real_then_inject;
    use super::*;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    fn test_dir(tag: &str) -> PathBuf {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("target/tmp")
            .join(format!("rrrdb_atomic_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn temp_path_for_builds_hidden_unique_name_in_same_dir() {
        let p1 = temp_path_for(Path::new("/some/dir/x.rrd")).unwrap();
        let p2 = temp_path_for(Path::new("/some/dir/x.rrd")).unwrap();
        assert_eq!(p1.parent().unwrap(), Path::new("/some/dir"));
        let name = p1.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with(".x.rrd.rrrdb-tmp-"),
            "unexpected temp name: {name}"
        );
        assert_ne!(p1, p2, "temp names must be unique per call");
    }

    #[test]
    fn temp_path_for_rejects_path_without_file_name() {
        let err = temp_path_for(Path::new("/")).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    #[test]
    fn write_bytes_atomic_rejects_path_without_file_name() {
        // "/" has no file_name → InvalidSpec, no temp file created.
        let err = write_bytes_atomic(Path::new("/"), b"x").unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    #[test]
    fn write_bytes_atomic_cleans_up_temp_file_on_rename_failure() {
        // Target is an existing directory: rename fails, temp must be removed.
        let dir = test_dir("atomic_rename_fail");
        let target = dir.join("occupied");
        std::fs::create_dir(&target).unwrap();
        let err = write_bytes_atomic(&target, b"data").unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        // Only the directory remains: no temp file leak.
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "no temp file must remain");
        assert_eq!(entries[0].as_ref().unwrap().file_name(), "occupied");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_with_runs_write_closure_then_syncs_and_renames() {
        let dir = test_dir("ok");
        let path = dir.join("x.bin");
        write_atomic_with(&path, true, open_tmp_file, |file| {
            file.write_all(b"hello")?;
            file.write_all(b" world")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"hello world");
        // Only the target file remains: no temp file left.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_with_cleans_up_temp_when_write_closure_fails() {
        let dir = test_dir("write_closure_fail");
        let path = dir.join("x.bin");
        let err = write_atomic_with(&path, true, open_tmp_file, |_file| {
            Err(Error::InvalidSpec("boom".into()))
        })
        .unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
        assert!(!path.exists(), "no target file must be created");
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            0,
            "no temp file must remain"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_with_no_replace_publishes_new_file_without_temp_leak() {
        let dir = test_dir("no_replace_ok");
        let path = dir.join("x.bin");
        write_atomic_with(&path, false, open_tmp_file, |file| {
            file.write_all(b"fresh")?;
            Ok(())
        })
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"fresh");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_atomic_with_no_replace_refuses_concurrent_target_and_cleans_temp() {
        // Simulates a concurrent creator winning the race between any
        // upfront check and final publication: hard_link fails with EEXIST,
        // FileExists is returned, the winner is untouched, and no temp leaks.
        let dir = test_dir("no_replace_race");
        let path = dir.join("x.bin");
        let path_for_race = path.clone();
        let err = write_atomic_with(
            &path,
            false,
            move |tmp| {
                std::fs::write(&path_for_race, b"concurrent-winner")?;
                open_tmp_file(tmp)
            },
            |file| {
                file.write_all(b"loser")?;
                Ok(())
            },
        )
        .unwrap_err();
        assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"concurrent-winner");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn publish_no_replace_propagates_non_exists_io_error() {
        let dir = test_dir("no_replace_io_err");
        let err = publish_no_replace(&dir.join("missing_tmp"), &dir.join("target")).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_bytes_atomic_with_injected_sync_failure_leaves_original_untouched() {
        let dir = test_dir("sync_fail");
        let path = dir.join("x.bin");
        std::fs::write(&path, b"original").unwrap();
        let err =
            write_bytes_atomic_with(&path, b"new", open_real_then_inject(false, true)).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"original");
        // Only the original file remains: no temp file leak.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_bytes_atomic_preserves_mode_and_ownership_of_existing_target() {
        let dir = test_dir("meta");
        let path = dir.join("x.bin");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let before = std::fs::metadata(&path).unwrap();

        write_bytes_atomic(&path, b"new").unwrap();

        let after = std::fs::metadata(&path).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        assert_eq!(after.permissions().mode() & 0o777, 0o600);
        assert_eq!((after.uid(), after.gid()), (before.uid(), before.gid()));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_bytes_atomic_drops_setuid_and_setgid_bits() {
        let dir = test_dir("meta_priv_bits");
        let path = dir.join("x.bin");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o6755)).unwrap();

        write_bytes_atomic(&path, b"new").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o7777, 0o755, "privilege bits must not propagate");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_bytes_atomic_follows_symlink_and_keeps_it() {
        let dir = test_dir("symlink");
        let target = dir.join("x.bin");
        let link = dir.join("link.bin");
        std::fs::write(&target, b"old").unwrap();
        symlink("x.bin", &link).unwrap();

        write_bytes_atomic(&link, b"new").unwrap();

        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(std::fs::read(&target).unwrap(), b"new");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_bytes_atomic_rejects_symlink_loop() {
        let dir = test_dir("symlink_loop");
        let a = dir.join("a.bin");
        let b = dir.join("b.bin");
        symlink("b.bin", &a).unwrap();
        symlink("a.bin", &b).unwrap();

        let err = write_bytes_atomic(&a, b"data").unwrap_err();

        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        // Only the two links remain: no temp file leak.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_target_excludes_second_acquisition_until_released() {
        // Two separate opens in the same process must conflict: `flock`
        // locks are per open-file description (ADR-038).
        let dir = test_dir("lock_contention");
        let path = dir.join("x.rrd");
        std::fs::write(&path, b"data").unwrap();
        let guard = lock_target(&path).unwrap();
        let lock_file = dir.join("x.rrd.lock");
        assert!(lock_file.exists(), "the sidecar lock file is created");

        let err = lock_target(&path).unwrap_err();
        match &err {
            Error::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                assert!(
                    e.to_string().contains("could not lock RRD"),
                    "unexpected lock error message: {e}"
                );
            }
            other => panic!("expected Io(WouldBlock), got {other:?}"),
        }

        drop(guard);
        let _guard2 = lock_target(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_target_retries_until_holder_releases() {
        // The bounded grace window (ADR-038): a holder that releases
        // quickly — the fork/exec artifact case — lets a contender in
        // instead of failing it with `WouldBlock`.
        let dir = test_dir("lock_grace");
        let path = dir.join("x.rrd");
        std::fs::write(&path, b"data").unwrap();
        let guard = lock_target(&path).unwrap();
        let releaser = std::thread::spawn(move || {
            // 5 ms against the 100 ms grace budget (20× margin) so a loaded
            // CI runner cannot starve this thread past the budget.
            std::thread::sleep(std::time::Duration::from_millis(5));
            drop(guard);
        });
        let _guard2 = lock_target(&path).unwrap();
        releaser.join().unwrap();
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_with_grace_propagates_non_contention_errors() {
        // EBADF via closure injection feeds the non-WouldBlock branch of
        // `lock_with_grace` (ADR-040: testable without FFI).
        let err = lock_with_grace(|| {
            Err(std::fs::TryLockError::Error(io::Error::from_raw_os_error(
                9,
            )))
        })
        .unwrap_err();
        match &err {
            Error::Io(e) => assert_ne!(
                e.kind(),
                io::ErrorKind::WouldBlock,
                "EBADF must not masquerade as lock contention"
            ),
            other => panic!("expected Io, got {other:?}"),
        }
    }

    #[test]
    fn lock_with_grace_expires_after_the_grace_window_on_sustained_contention() {
        // Always-WouldBlock closure: after the grace window (100 ms) the
        // oracle-style WouldBlock error must be returned.
        let start = std::time::Instant::now();
        let err = lock_with_grace(|| Err(std::fs::TryLockError::WouldBlock)).unwrap_err();
        assert!(start.elapsed() >= LOCK_GRACE);
        match &err {
            Error::Io(e) => {
                assert_eq!(e.kind(), io::ErrorKind::WouldBlock);
                assert!(
                    e.to_string().contains("could not lock RRD"),
                    "unexpected lock error message: {e}"
                );
            }
            other => panic!("expected Io(WouldBlock), got {other:?}"),
        }
    }

    #[test]
    fn lock_target_falls_back_to_readonly_open_without_write_permission() {
        // A sidecar owned by another user (mode 0644) cannot be opened for
        // writing by this caller; `lock_target` must reopen it read-only
        // (flock LOCK_EX works on a read-only fd). Root bypasses permission
        // checks, so detect that and skip the permission scenarios.
        let dir = test_dir("lock_perm");
        let path = dir.join("x.rrd");
        std::fs::write(&path, b"data").unwrap();
        let lock_file = dir.join("x.rrd.lock");
        std::fs::write(&lock_file, b"").unwrap();
        std::fs::set_permissions(&lock_file, std::fs::Permissions::from_mode(0o444)).unwrap();
        if std::fs::OpenOptions::new()
            .write(true)
            .open(&lock_file)
            .is_ok()
        {
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        let guard = lock_target(&path).unwrap();
        drop(guard);

        // Mode 0000: read-only reopen fails too and its error propagates.
        std::fs::set_permissions(&lock_file, std::fs::Permissions::from_mode(0o000)).unwrap();
        let err = lock_target(&path).unwrap_err();
        assert!(
            matches!(&err, Error::Io(e) if e.kind() == io::ErrorKind::PermissionDenied),
            "got {err:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn lock_target_fails_when_lock_path_is_a_directory() {
        let dir = test_dir("lock_is_dir");
        let path = dir.join("x.rrd");
        std::fs::write(&path, b"data").unwrap();
        std::fs::create_dir(dir.join("x.rrd.lock")).unwrap();
        let err = lock_target(&path).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
