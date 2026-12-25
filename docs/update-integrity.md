# Update integrity and failure guarantees

This document defines what `rrrdb::update` guarantees when something fails
mid-operation, and the explicit limits of that guarantee. It covers the
`update` path; `rrrdb::create` uses the **same shared atomic-write helper**
(`src/atomic.rs`, P64 A1): temp file in the same directory, fully written,
fsync'd, then published atomically — via `rename(2)` when replacing
(`update`, `create(overwrite=true)`) or via non-replacing `hard_link` +
temp removal when `create(overwrite=false)` (P104). The
fsync-before-publish guarantee applies to `create` as well (ADR-0018).

## Guarantee: whole-image publication

`update` never modifies the target file in place; the target is always
published as one complete image. It:

1. reads and validates the file at `path`;
2. validates the timestamp and computes the full update plan (PDPs,
   CDP consolidations, ring pointers) **in memory**;
3. patches the complete file image in memory — only the sections that
   changed (`live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr` and the
   ring-buffer rows that received a CDP);
4. writes the new image to a temporary file **in the same directory**
   (same filesystem), fsync's it, then `rename(2)`s it over `path`.

The file prefix (magic, version, `float_cookie`) is preserved byte-for-byte:
updating a `0003` or `0005` file keeps its version on disk, including a
foreign legacy `0003` file containing `DCOUNTER` or `DDERIVE` (matching
RRDtool 1.11.0).

Because `rename` is atomic on the same filesystem, the file at `path` is
**always either the complete previous state or the complete new state —
never a partial mix**. In particular, a ring pointer (`rra_ptr.cur_row`)
is never advanced without its CDP data: both live in the same image and
are swapped together.

## Metadata and path semantics

The replacement is a newly created file, so metadata and links of the
existing target are not preserved (ADR-0018):

| Property | Behavior |
| :--- | :--- |
| Permission bits | **Not preserved.** The temp file gets the default creation mode (`0o666` masked by the process umask), so a read-only target can be updated in a writable directory and its old mode is not kept. |
| Owner / group | **Not preserved.** The new file is owned by the calling process and its default group (no `chown`). |
| Symlink | When replacing (`update` or `create(overwrite=true)`), the symlink itself is replaced by the new regular file; its old target is untouched. When `create(overwrite=false)`, any existing symlink (even broken) fails with `Error::FileExists` and is left untouched (P104). |
| Hardlink | **Not preserved.** Only the named path is swapped; other hardlink names keep the previous inode and data. |
| ACLs, xattrs, SELinux labels, file flags | **Not preserved.** The temp file gets the directory defaults for a newly created file. |
| New file | `create` uses the process umask as before; replacement temps use the same defaults. |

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
- Temp names are built from the raw (possibly non-UTF-8) target name and
  capped at `NAME_MAX` (255 bytes) with a hash of the full name, so any
  valid path works whatever its length (P113). Cleanup only ever removes a
  temp file created by the current call: on a name collision the write
  retries with a fresh name and leaves the foreign file untouched.

## Concurrency

Writers are not serialized (ADR-0018): two concurrent `update` calls, or
`update` and `create(overwrite=true)`, can both read the same state and
publish their temp files; the last `rename` wins and the other change is
lost. Callers that need serialization must coordinate externally (for
example with a process-level mutex or a dedicated writer). No lock is taken
on the target or on a sidecar file: the operation needs no filesystem lock
support, only `rename(2)` and `link(2)`.

The file at `path` is always a complete, valid RRD: the atomic rename gives
readers either the previous or the new image, never a partial mix. The
timestamp check (`Error::InvalidTimestamp` when `ts` is not strictly after
the `last_up` read) runs once, on the state the call read: it is not
re-checked before the rename, so a writer that read a state already
advanced by a concurrent call still publishes and reports `Ok` — the
concurrent change is lost (last rename wins), never an error.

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
