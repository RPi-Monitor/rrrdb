# Update integrity and failure guarantees

This document defines what `rrrdb::update` guarantees when something fails
mid-operation, and the explicit limits of that guarantee. It covers the
`update` path; `rrrdb::create` uses the **same shared atomic-write helper**
(`src/atomic.rs`, P64 A1): temp file in the same directory, fully written,
fsync'd, then published atomically — via `rename(2)` when replacing
(`update`, `create(overwrite=true)`) or via non-replacing `hard_link` +
temp removal when `create(overwrite=false)` (P104). The
fsync-before-publish guarantee applies to `create` as well (ADR-0018).

> The metadata-preservation and sidecar-lock behaviour described below is
> still present in the current code; ADR-0018 drops both and the first code
> ticket after the documentation migration removes them and updates this page.

## Guarantee: whole-file atomic swap

`update` never modifies the target file in place. It:

1. reads and validates the file at `path`;
2. validates the timestamp and computes the full update plan (PDPs,
   CDP consolidations, ring pointers) **in memory**;
3. patches the complete file image in memory — only the sections that
   changed (`live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr` and the
   ring-buffer rows that received a CDP);
4. writes the new image to a temporary file **in the same directory**
   (same filesystem), fsync's it, then `rename(2)`s it over `path`.

Because `rename` is atomic on the same filesystem, the file at `path` is
**always either the complete previous state or the complete new state —
never a partial mix**. In particular, a ring pointer (`rra_ptr.cur_row`)
is never advanced without its CDP data: both live in the same image and
are swapped together.

## Metadata and path semantics

The rename replaces the inode, so the metadata that would otherwise be
lost is carried over explicitly when the target already exists (ADR-0018):

| Property | Behavior |
| :--- | :--- |
| Permission bits | Copied from the target, masked to `0o777`. `setuid`, `setgid` and sticky bits are **never** copied, so a replacement cannot widen privileges. |
| Owner / group | Restored on the temp file with `chown` before it is written. If the process lacks the required privilege, the operation fails with `Error::Io` and the target is untouched: ownership never changes silently. For a file owned by the calling user this is a no-op. |
| Symlink | When replacing (`update` or `create(overwrite=true)`), `path` is resolved first, so the link survives and its target is replaced (a broken symlink is replaced at `path`; a loop fails with `Error::Io`). When `create(overwrite=false)`, any existing symlink (even broken) fails with `Error::FileExists` and is left untouched (P104). |
| Hardlink | **Not preserved.** Only the named path is swapped; other hardlink names keep the previous inode and data. |
| ACLs, xattrs, SELinux labels, file flags | **Not preserved.** The temp file gets the directory defaults for a newly created file. |
| New file | `create` uses the process umask as before; there is no target metadata to copy. |

## Behavior on error, per phase

| Phase | Error behavior |
| :--- | :--- |
| read / validate / plan / patch (in memory) | `path` is never opened for writing; no temp file is created; the original file is untouched |
| temp file creation | original file untouched; nothing to clean up |
| write of the temp file | temp file removed; original file untouched |
| fsync of the temp file | temp file removed; original file untouched |
| rename | temp file removed; original file untouched |

After **any** returned error, the file at `path` is still a valid RRD
(readable by `rrdtool` and `javascriptrrd`), byte-identical to its state
before the failed call, and the update can simply be retried.

## Durability limits (power loss)

- The temp file is fsync'd **before** the rename, so once `update`
  returns `Ok`, the new data is on stable storage.
- The **parent directory is not fsync'd** in V1. If power is lost right
  after a successful return, the rename itself may not be durable: the
  file then shows the previous (still complete and valid) state — the
  update appears lost, but the file is never partial or corrupt.
- If the process is killed (or power is lost) between temp creation and
  rename, an orphan temp file `.name.rrrdb-tmp-<pid>-<counter>` may
  remain in the directory. It is harmless: temp names are unique per
  process and per call, `update` never renames a foreign temp over the
  target, and the `.rrd` file itself is untouched.
- Temp and `.lock` sidecar names are built from the raw (possibly
  non-UTF-8) target name and capped at `NAME_MAX` (255 bytes) with a
  hash of the full name, so any valid path works whatever its length
  (P113). Cleanup only ever removes a temp file created by the current
  call: on a name collision the write retries with a fresh name and
  leaves the foreign file untouched.

## Concurrency

Crate writers are serialized per file by a sidecar try-lock (still present in
the current code; ADR-0018 drops it): `update` and `create(overwrite=true)`
hold an exclusive non-blocking `flock(2)` on `<path>.lock` (next to the target, derived from
the resolved target path) from before reading the file until the atomic
rename completes. A concurrent writer through this crate therefore fails
with `Error::Io` of kind `WouldBlock` ("could not lock RRD", the oracle's
message) after a bounded grace window that rides out lock artifacts
inherited across `fork` by subprocesses of the calling process — retry
the rejected call; no crate update is
silently overwritten by another. The lock is released by closing the
sidecar descriptor (the kernel also releases it if the holder process
dies) and the empty sidecar file is intentionally left in place (removing
it would reopen an unlink race between two lockers). Readers take no
lock: the atomic rename guarantees they always see a complete image.

The target directory must be on a local filesystem supporting
`flock(2)` (e.g. ext4); on a filesystem without it (e.g. FAT), the lock
attempt fails with `Error::Io`. Serialization is per resolved path:
hardlink aliases of one inode take different sidecars and are not
serialized against each other (ADR-0018).

Limit: an `rrdtool` process ignores the sidecar — it locks the target
inode itself with `fcntl` by default — so a crate writer and an oracle
writer running concurrently on the same file are **not** mutually
excluded; coordinate externally when mixing both.

For `create(overwrite=false)`, publication uses an atomic non-replacing
`hard_link`: concurrent creations never silently overwrite the first file
(one succeeds, the others fail with `Error::FileExists`, P104). This
assumes the target filesystem supports POSIX hard links (`link(2)`).

## Recovery procedure

On any `Err` returned by `update`:

1. the file at `path` is valid and unchanged — no repair is needed;
2. fix the cause (bad timestamp, wrong value count, permissions, disk
   full, ...);
3. retry the same `update` call.
