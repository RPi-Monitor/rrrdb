# Portability and resource guarantees (P72)

This document lists the portability and resource guarantees of `rrrdb`
that are exercised by integration tests (`tests/integration/p72_portability.rs`)
and by the multi-architecture test runner (`./run-tests.sh`, see
[run-tests.md](run-tests.md)).

Target platforms (ADR-0006/ADR-0007): **Linux x86_64, i686, arm64, armhf
(ARMv7)**. Windows and macOS are out of scope for V1.

> The sidecar lock and metadata-preservation behaviour described below is
> still present in the current code; ADR-0018 drops both and the first code
> ticket after the documentation migration removes them and updates this page.

## Architectures

The RRD binary format reuses the native C layout (`long` size, alignment,
endianness). Each architecture therefore produces a different binary layout:

| Architecture | `long` size | `time_t` size | Data alignment |
|---|---|---|---|
| x86_64 / arm64 | 8 bytes | 8 bytes | 8 bytes |
| armhf (ARMv7) / i686 | 4 bytes | 4 bytes | 4 bytes (data section) |

All four targets are validated: x86_64, arm64 and arm/v7 through
`./run-tests.sh` via Docker/QEMU, and i686 natively (or under QEMU) through
`./scripts/run-mutants-i686.sh` and the 32-bit runs in
`./scripts/generate-reports.sh` (ADR-0007, `docs/testing-strategy.md` §2).

## Permissions

| Scenario | Behavior | Guarantee |
|---|---|---|
| Target file read-only (mode 0o444), directory writable | `update` succeeds and the file stays `0o444` | `update` never opens the target for writing; it writes a temp file in the same directory, copies the target mode (setuid/setgid/sticky masked off), then `rename(2)`s over the target (ADR-0018) |
| Target file unreadable (mode 0o000) | `RrdState::open` returns `Error::Io` | No panic; structured error |
| Directory read-only (mode 0o555) | `create` / `update` return `Error::Io`, no temp leak | Temp-file creation fails before any write; original file untouched (P34/P46) |
| Target is a symlink | The real target is updated and the link is preserved | The target is resolved before the atomic replace; a link loop fails with `Error::Io` (ADR-0018) |
| Target has hardlinks | Only the named path is replaced; other names keep the old inode | Documented limit: atomic rename cannot preserve hardlinks (ADR-0018) |

> Tests running as root bypass Unix permission checks; the corresponding
> tests detect root with a probe write and skip gracefully.

## Paths

| Scenario | Behavior |
|---|---|
| Absolute path | Works |
| Relative path | Works (resolved against the process CWD) |
| Path with spaces | Works |
| Path with Unicode characters | Works |
| Nested existing subdirectory | Works |
| Missing parent directory | `Error::Io` (no implicit `mkdir -p`) |
| Parent is a regular file | `Error::Io` (NotADirectory) |
| File name near `NAME_MAX` (254 chars) | Works: the temp-file and `.lock` sidecar names are capped at 255 bytes (prefix + hash of the target name), and non-UTF-8 names are accepted (P113) |

## File sizes

- **Hard limit**: `MAX_FILE_SIZE = 1 GiB` (`rrrdb::MAX_FILE_SIZE`, ADR-015).
  A `CreateSpec` whose computed total size exceeds this limit is rejected
  with `Error::InvalidSpec` **before any filesystem access**.
- **Large files**: files of several MiB (e.g. 8 MiB of ring data) create
  and update correctly on all architectures.
- The largest observed RPi-Monitor profile is ~70 KiB of
  data; 1 GiB leaves four orders of magnitude of headroom.
- **Update resource use** (P107): an `update` reads the whole image
  (pre-sized to the metadata length, so the read buffer does not overshoot
  by doubling), keeps it patched in memory, and writes the whole image to
  the temporary file before the atomic rename — memory and I/O are
  therefore proportional to the file size, bounded by the 1 GiB limit
  above. On top of the image, the parsed state and the update plan are
  proportional to the header sections only (`ds_cnt`, `rra_cnt`,
  `ds_cnt * rra_cnt` prep entries): ring-buffer writes are planned as one
  compact run per RRA and batch, so a huge time jump saturating every ring
  does not materialize one plan entry per written cell. The only
  per-written-cell cost left is the in-memory patch loop itself.

## Concurrent access

Crate writers are serialized per file by a sidecar try-lock (still present in
the current code; ADR-0018 drops it): `update` and `create(overwrite=true)`
hold an exclusive non-blocking
`flock(2)` on the `<resolved target>.lock` sidecar file from before
reading until the atomic `rename` completes. The target directory must
be on a local filesystem supporting `flock(2)` (e.g. ext4); on a
filesystem without it (e.g. FAT), the lock attempt fails with
`Error::Io`. Concurrent calls on the
same file:

- the lock holder reads, plans, and patches the full image in memory,
  then performs a single atomic `rename` of a temp file in the same
  directory;
- the file at the target path is **always a complete, valid RRD** — never
  a partial mix;
- a contender fails with `Error::Io` of kind `WouldBlock`
  ("could not lock RRD") after a bounded grace window (which rides out
  `fork`-inherited lock artifacts from subprocesses of a multithreaded
  caller) and can simply retry — an update is never silently
  overwritten by another crate writer; a child forked by the caller
  that never `exec`s (e.g. a prefork worker) keeps the inherited lock
  until it exits, and updates fail until then;
- a call whose timestamp is no longer strictly after the current `last_up`
  once it acquires the lock (a concurrent update with a later timestamp
  already landed) is rejected with `Error::InvalidTimestamp`;
- the (empty) `.lock` sidecar file is left in place on purpose (kernel
  releases the lock on close or process death; unlinking the sidecar
  would reopen a lock race).

Readers take no lock — the atomic rename gives them a complete image at
all times. Serialization is per resolved path: hardlink aliases of one
inode take different sidecars and are not serialized against each other
(ADR-0018). Limit: an `rrdtool` process ignores the sidecar (it `fcntl`-
locks the target inode itself), so mixed crate/oracle writers must
still be coordinated externally by the caller.

Concurrent `create(overwrite=false)` calls on the same path publish
through a non-replacing `hard_link` after fsync (P104): exactly one
creator wins and the others fail with `Error::FileExists`, without ever
overwriting the winner (requires a filesystem supporting `link(2)`).
