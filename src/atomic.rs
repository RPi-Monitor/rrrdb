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
}
