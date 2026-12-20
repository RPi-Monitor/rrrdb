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
//! ADR-0018: the pre-rename fsync applies to `create` as well as to
//! `update`, through this one shared helper. Replacement is deliberately
//! simple: concurrent writers are not serialized (last rename wins), and
//! permissions, ownership, symlinks and hard links are not preserved across
//! replacement — see `docs/update-integrity.md`.

use std::io::{self, Write};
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

/// Maximum length of a single file name on the supported filesystems
/// (`NAME_MAX` on ext4/tmpfs/…): generated side names never exceed it.
const NAME_MAX: usize = 255;

/// Suffix of our temp files, appended after the (possibly capped) target
/// name: `.{name}.rrrdb-tmp-{pid}-{counter}`.
const TMP_SUFFIX: &str = ".rrrdb-tmp";

/// Max attempts to find a free temp name: each attempt draws a fresh
/// counter value, so a collision can only come from a foreign file (e.g. a
/// stale temp of a crashed process whose pid was recycled).
const MAX_TMP_ATTEMPTS: u32 = 8;

/// Builds `head + tail` as an [`OsString`](std::ffi::OsString), capped at
/// [`NAME_MAX`] bytes.
///
/// When the concatenation fits, the raw — possibly non-UTF-8 — `head` is
/// kept verbatim. Otherwise `head` is replaced by a lossy prefix plus a
/// 64-bit hash of its raw bytes, so the result stays a valid file name,
/// unique per `head`, within the limit.
fn fit_name(head: &std::ffi::OsStr, tail: &str) -> std::ffi::OsString {
    let budget = NAME_MAX.saturating_sub(tail.len());
    if head.len() <= budget {
        let mut name = std::ffi::OsString::with_capacity(head.len() + tail.len());
        name.push(head);
        name.push(tail);
        name
    } else {
        use std::collections::hash_map::DefaultHasher;
        use std::hash::{Hash, Hasher};
        let mut hasher = DefaultHasher::new();
        head.hash(&mut hasher);
        let hashed = format!("-{:016x}", hasher.finish());
        let lossy = head.to_string_lossy();
        // Back off to a char boundary so the slice stays valid UTF-8.
        let end = lossy.floor_char_boundary(budget.saturating_sub(hashed.len()).min(lossy.len()));
        let mut name = std::ffi::OsString::with_capacity(NAME_MAX);
        name.push(&lossy[..end]);
        name.push(&hashed);
        name.push(tail);
        name
    }
}

/// Builds the temporary-file path used by the atomic write: same directory
/// as `path` (same filesystem, so `rename` is atomic), hidden, and unique
/// per process and per call.
///
/// The name is built from the raw [`OsStr`] bytes — any valid, possibly
/// non-UTF-8, file name is accepted — and capped at `NAME_MAX` bytes (see
/// [`fit_name`]); only a path without a file name (e.g. `/`) is rejected.
pub(crate) fn temp_path_for(path: &Path) -> Result<PathBuf, Error> {
    let dir = path.parent().unwrap_or_else(|| Path::new(""));
    let file_name = path
        .file_name()
        .ok_or_else(|| Error::InvalidSpec(format!("invalid target path: {}", path.display())))?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    let tail = format!(
        "{TMP_SUFFIX}-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    );
    let mut head = std::ffi::OsString::from(".");
    head.push(file_name);
    Ok(dir.join(fit_name(&head, &tail)))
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
/// The opener must create the temp with `create_new` semantics: an `Ok`
/// return means the file was created by this call, and only such a file is
/// ever removed by the cleanup below — a foreign file squatting on a temp
/// name is never deleted. On `AlreadyExists` the write is retried with a
/// fresh temp name, up to [`MAX_TMP_ATTEMPTS`] times.
///
/// Replaces `path` with `tmp` via `rename(2)` for `replace = true`, or
/// publishes without replacing (`hard_link`) for `replace = false` (P104).
/// On any error the temp file this call created is removed. No target
/// metadata is copied and no path is resolved: a symlink at `path` is
/// replaced by the new regular file, and concurrent writers are not
/// serialized (ADR-0018).
pub(crate) fn write_atomic_with<W, F, G>(
    path: &Path,
    replace: bool,
    mut open_tmp: F,
    write: G,
) -> Result<(), Error>
where
    W: SyncWrite,
    F: FnMut(&Path) -> io::Result<W>,
    G: FnOnce(&mut W) -> Result<(), Error>,
{
    // The temp file is tracked as soon as this call creates it, so the
    // cleanup below only ever removes a file it owns: after `rename` this
    // is a no-op, after `hard_link` the temp is unlinked, and a foreign file
    // at a colliding name was never touched (it leaves `tmp` unset).
    let mut tmp: Option<PathBuf> = None;
    let result = (|| -> Result<(), Error> {
        let mut file = None;
        for _ in 0..MAX_TMP_ATTEMPTS {
            let candidate = temp_path_for(path)?;
            match open_tmp(&candidate) {
                Ok(f) => {
                    tmp = Some(candidate);
                    file = Some(f);
                    break;
                }
                // Name taken by a foreign file: retry with a fresh name.
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e.into()),
            }
        }
        let mut file = file.ok_or_else(|| {
            Error::Io(io::Error::new(
                io::ErrorKind::AlreadyExists,
                "could not create a unique temporary file",
            ))
        })?;
        write(&mut file)?;
        file.sync_all()?;
        // `tmp` is always set here: `file` can only be `Some` once a temp
        // name was recorded.
        let tmp = tmp.as_ref().expect("temp file created");
        if replace {
            std::fs::rename(tmp, path)?;
        } else {
            publish_no_replace(tmp, path)?;
        }
        Ok(())
    })();
    if let Some(tmp) = &tmp {
        let _ = std::fs::remove_file(tmp);
    }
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
    F: FnMut(&Path) -> io::Result<W>,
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
    use std::path::{Path, PathBuf};

    /// RAII temporary directory under `target/tmp`, removed on drop (even on
    /// panic) so a failing test never leaks its artifacts.
    pub(crate) struct TempDir(PathBuf);

    impl TempDir {
        pub(crate) fn new(tag: &str) -> Self {
            let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("target/tmp")
                .join(format!("rrrdb_{tag}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).unwrap();
            TempDir(dir)
        }

        pub(crate) fn path(&self) -> &Path {
            &self.0
        }
    }

    impl std::ops::Deref for TempDir {
        type Target = Path;
        fn deref(&self) -> &Path {
            &self.0
        }
    }

    impl AsRef<Path> for TempDir {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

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
    ) -> impl FnMut(&Path) -> io::Result<InjectSink> {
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
    use super::testkit::{open_real_then_inject, TempDir};
    use super::*;
    use std::os::unix::fs::{symlink, PermissionsExt};

    fn test_dir(tag: &str) -> TempDir {
        TempDir::new(&format!("atomic_{tag}"))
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
    fn temp_path_for_accepts_non_utf8_file_name() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        let raw = OsStr::from_bytes(b"caf\xE9.rrd");
        let p = temp_path_for(&Path::new("/some/dir").join(raw)).unwrap();
        assert_eq!(p.parent().unwrap(), Path::new("/some/dir"));
        let name = p.file_name().unwrap().as_encoded_bytes();
        assert!(
            name.starts_with(b".caf\xE9.rrd.rrrdb-tmp-"),
            "raw non-UTF-8 bytes must be preserved: {name:?}"
        );
    }

    #[test]
    fn fit_name_keeps_short_and_boundary_names_verbatim() {
        use std::ffi::{OsStr, OsString};
        let tail = ".rrrdb-tmp-1-0"; // 14 bytes → budget = 255 - 14 = 241
        let short = fit_name(OsStr::new(".x.rrd"), tail);
        assert_eq!(short, OsString::from(".x.rrd.rrrdb-tmp-1-0"));
        // Exactly at the boundary (head of 241 bytes): kept verbatim,
        // total == NAME_MAX.
        let exact = format!(".{}", "n".repeat(240));
        let name = fit_name(OsStr::new(&exact), tail);
        assert_eq!(name, OsString::from(format!("{exact}{tail}")));
        assert_eq!(name.len(), NAME_MAX);
    }

    #[test]
    fn fit_name_caps_long_names_with_prefix_and_hash() {
        use std::ffi::OsStr;
        let tail = ".rrrdb-tmp-1-0";
        // One byte over the boundary: truncated to a prefix + hash.
        let over = format!(".{}", "n".repeat(241));
        let name = fit_name(OsStr::new(&over), tail);
        assert!(name.len() <= NAME_MAX, "temp name too long: {}", name.len());
        let s = name.to_str().unwrap();
        assert!(s.starts_with(".nnn"), "keeps a prefix of the target name");
        assert!(s.ends_with(tail), "keeps the unique tail");
        // The hash keeps distinct long names distinct.
        let a = fit_name(OsStr::new(&"a".repeat(300)), tail);
        let b = fit_name(OsStr::new(&"b".repeat(300)), tail);
        assert!(a.len() <= NAME_MAX && b.len() <= NAME_MAX);
        assert_ne!(a, b, "hash must distinguish different long names");
    }

    #[test]
    fn fit_name_truncates_multibyte_and_non_utf8_names_safely() {
        use std::ffi::OsStr;
        use std::os::unix::ffi::OsStrExt;
        // tail is 15 bytes → budget 240, cut at 240-17=223: an odd offset,
        // mid-char for "é" (2 bytes) — the cut must back off to a char
        // boundary, keeping the result valid UTF-8.
        let tail = ".rrrdb-tmp-12-3";
        let name = fit_name(OsStr::new(&"é".repeat(200)), tail);
        assert!(name.len() <= NAME_MAX);
        assert!(name.to_str().is_some(), "truncation must stay valid UTF-8");
        // Non-UTF-8 long name: lossy prefix + hash, still a valid file name.
        let bytes = [b'x', 0xE9, b'y'].repeat(100);
        let raw = OsStr::from_bytes(&bytes);
        let name = fit_name(raw, tail);
        assert!(name.len() <= NAME_MAX);
        assert!(name.to_str().is_some(), "lossy prefix must be valid UTF-8");
    }

    #[test]
    fn write_bytes_atomic_accepts_non_utf8_target_name() {
        use std::os::unix::ffi::OsStrExt;
        let dir = test_dir("non_utf8");
        let path = dir.join(std::ffi::OsStr::from_bytes(b"ba\xF0.rrd"));
        write_bytes_atomic(&path, b"data").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"data");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp leak");
    }

    #[test]
    fn write_bytes_atomic_accepts_target_name_near_name_max() {
        let dir = test_dir("long_name");
        // 250 chars: valid file name, but the raw temp name would exceed
        // NAME_MAX without the capping in `fit_name`.
        let path = dir.join("a".repeat(250));
        write_bytes_atomic(&path, b"data").unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"data");
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 1, "no temp leak");
    }

    #[test]
    fn write_atomic_with_retries_on_temp_name_collision_and_keeps_foreign_file() {
        let dir = test_dir("collision");
        let path = dir.join("x.bin");
        let mut squatted = None;
        let mut first = true;
        write_atomic_with(
            &path,
            true,
            |tmp| {
                if first {
                    first = false;
                    squatted = Some(tmp.to_path_buf());
                    // A foreign file already occupies this temp name (e.g.
                    // a stale temp from a crashed process with a recycled
                    // pid): `create_new` then fails with EEXIST.
                    std::fs::write(tmp, b"foreign")?;
                }
                open_tmp_file(tmp)
            },
            |file| {
                file.write_all(b"ours")?;
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"ours");
        let squatted = squatted.unwrap();
        assert_eq!(
            std::fs::read(&squatted).unwrap(),
            b"foreign",
            "the foreign file at the colliding temp name must survive"
        );
        // Target + the foreign squatter: no temp of ours left behind.
        assert_eq!(std::fs::read_dir(&dir).unwrap().count(), 2);
    }

    #[test]
    fn write_atomic_with_never_removes_a_file_it_did_not_create() {
        let dir = test_dir("no_delete_foreign");
        let path = dir.join("x.bin");
        let mut squatted = None;
        let err = write_atomic_with::<std::fs::File, _, _>(
            &path,
            true,
            |tmp| {
                squatted = Some(tmp.to_path_buf());
                std::fs::write(tmp, b"foreign")?;
                // EACCES: the open fails after the foreign file was created.
                Err(io::Error::from_raw_os_error(13))
            },
            |_file| Ok(()),
        )
        .unwrap_err();
        match &err {
            // The original EACCES must propagate — not a retry-then-
            // AlreadyExists rewrite of the failure.
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::PermissionDenied, "got {e:?}"),
            other => panic!("expected Io(PermissionDenied), got {other:?}"),
        }
        assert!(!path.exists());
        assert_eq!(
            std::fs::read(squatted.unwrap()).unwrap(),
            b"foreign",
            "cleanup must not delete a file this call did not create"
        );
    }

    #[test]
    fn write_atomic_with_fails_cleanly_when_all_temp_names_are_taken() {
        let dir = test_dir("all_collide");
        let path = dir.join("x.bin");
        let mut squatters = Vec::new();
        let err = write_atomic_with::<std::fs::File, _, _>(
            &path,
            true,
            |tmp| {
                squatters.push(tmp.to_path_buf());
                std::fs::write(tmp, b"foreign")?;
                open_tmp_file(tmp) // always EEXIST: the squatter is there
            },
            |_file| Ok(()),
        )
        .unwrap_err();
        match &err {
            Error::Io(e) => assert_eq!(e.kind(), io::ErrorKind::AlreadyExists),
            other => panic!("expected Io(AlreadyExists), got {other:?}"),
        }
        assert!(!path.exists());
        assert_eq!(squatters.len(), MAX_TMP_ATTEMPTS as usize);
        for s in &squatters {
            assert_eq!(
                std::fs::read(s).unwrap(),
                b"foreign",
                "foreign file must survive"
            );
        }
        assert_eq!(
            std::fs::read_dir(&dir).unwrap().count(),
            MAX_TMP_ATTEMPTS as usize
        );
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
    }

    #[test]
    fn publish_no_replace_propagates_non_exists_io_error() {
        let dir = test_dir("no_replace_io_err");
        let err = publish_no_replace(&dir.join("missing_tmp"), &dir.join("target")).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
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
    }

    #[test]
    fn write_bytes_atomic_does_not_preserve_target_mode() {
        let dir = test_dir("meta");
        let path = dir.join("x.bin");
        std::fs::write(&path, b"old").unwrap();
        // Give the old file execute bits, which a default-created file never
        // has (creation mode is 0o666 masked by the umask).
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();

        write_bytes_atomic(&path, b"new").unwrap();

        assert_eq!(std::fs::read(&path).unwrap(), b"new");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode() & 0o777;
        assert_ne!(mode, 0o700, "old mode must not be copied");
        assert_eq!(mode & 0o111, 0, "replacement gets default permissions");
    }

    #[test]
    fn write_bytes_atomic_replacement_carries_no_privilege_bits() {
        let dir = test_dir("meta_priv_bits");
        let path = dir.join("x.bin");
        std::fs::write(&path, b"old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o6755)).unwrap();

        write_bytes_atomic(&path, b"new").unwrap();

        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(
            mode & 0o7111,
            0,
            "old mode and privilege bits must not propagate"
        );
    }

    #[test]
    fn write_bytes_atomic_replaces_symlink_with_regular_file() {
        let dir = test_dir("symlink_replace");
        let target = dir.join("x.bin");
        let link = dir.join("link.bin");
        std::fs::write(&target, b"old target").unwrap();
        symlink("x.bin", &link).unwrap();

        write_bytes_atomic(&link, b"new").unwrap();

        assert!(
            !std::fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink(),
            "the symlink itself is replaced"
        );
        assert_eq!(std::fs::read(&link).unwrap(), b"new");
        assert_eq!(
            std::fs::read(&target).unwrap(),
            b"old target",
            "the old link target is untouched"
        );
    }
}
