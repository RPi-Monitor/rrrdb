//! Shared test helpers: a RAII temporary directory that cleans itself up
//! on drop (even on panic) and lives under `CARGO_TARGET_TMPDIR` (the
//! `target/tmp` directory on the main disk) instead of `/tmp` (a 16 GiB
//! tmpfs on this host), so test artifacts never exhaust the tmpfs quota.

use std::path::{Path, PathBuf};

/// A temporary directory that is removed automatically when dropped.
///
/// Uses `CARGO_TARGET_TMPDIR` (set by cargo for integration tests) so the
/// directory lives on the main filesystem, not in the size-limited `/tmp`
/// tmpfs. The `Drop` impl guarantees cleanup even if the test panics.
pub struct TempDir(PathBuf);

impl TempDir {
    /// Creates a fresh unique temporary directory for `tag`.
    pub fn new(tag: &str) -> Self {
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("rrrdb_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    /// Path of the temporary directory.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}
