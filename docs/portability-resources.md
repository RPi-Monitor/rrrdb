# Portability and resource guarantees (P72)

This document lists the portability and resource guarantees of `rrrdb`
that are exercised by integration tests (`tests/integration/p72_portability.rs`)
and by the multi-architecture test runner (`./run-tests.sh`, see
[run-tests.md](run-tests.md)).

Target platforms (ADR-0006/ADR-0007): **Linux x86_64, i686, arm64, armhf
(ARMv7)**. Windows and macOS are out of scope for V1.

## Architectures

The RRD binary format reuses the native C layout (`long` size, alignment,
endianness). Each architecture therefore produces a different binary layout:

| Architecture | `long` size | `time_t` size | Data alignment |
|---|---|---|---|
| x86_64 / arm64 | 8 bytes | 8 bytes | 8 bytes |
| armhf (ARMv7) / i686 | 4 bytes | 4 bytes | 4 bytes (data section) |

All four targets are validated: x86_64, arm64 and arm/v7 through
`./run-tests.sh` via Docker/QEMU, and i686 natively (or under QEMU) through
the 32-bit test run of `./scripts/generate-reports.sh`, run locally and in CI;
the scoped i686 mutation campaign (`./scripts/run-mutants-i686.sh`) runs in the
nightly/manual CI campaign (not on push or pull request) and locally on explicit
request (ADR-0007, `docs/testing-strategy.md` §2 and §6).

## Permissions

| Scenario | Behavior | Guarantee |
|---|---|---|
| Target file read-only (mode 0o444), directory writable | `update` succeeds; the new file gets default permissions | `update` never opens the target for writing; it writes a temp file in the same directory, then `rename(2)`s over the target. Old mode and ownership are not preserved (ADR-0018) |
| Target file unreadable (mode 0o000) | `RrdState::open` returns `Error::Io` | No panic; structured error |
| Directory read-only (mode 0o555) | `create` / `update` return `Error::Io`, no temp leak | Temp-file creation fails before any write; original file untouched (P34/P46) |
| Target is a symlink | The symlink is replaced by the new regular file; its old target is untouched | No path resolution before the atomic replace (ADR-0018) |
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
| File name near `NAME_MAX` (254 chars) | Works: the temp-file name is capped at 255 bytes (prefix + hash of the target name), and non-UTF-8 names are accepted (P113) |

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

Writers are not serialized (ADR-0018): concurrent `update` or
`create(overwrite=true)` calls on the same file can read the same state and
then publish their temp files; the last `rename` wins and the other update
is lost. Callers needing serialization must coordinate externally. No
filesystem lock support (`flock(2)`) is required, so a directory on any
local filesystem that supports `rename(2)` and `link(2)` works.

Each call reads, plans, and patches the full image in memory, then performs
a single atomic `rename` of a temp file in the same directory; the file at
the target path is **always a complete, valid RRD** — never a partial mix.
Readers see either the previous or the new complete image. The timestamp
check (`Error::InvalidTimestamp` when `ts` is not strictly after the
`last_up` read) runs once on the state the call read and is not re-checked
before the rename: a call planned from a stale read still publishes and
reports `Ok`, so its own change may be the one lost.

Concurrent `create(overwrite=false)` calls on the same path publish
through a non-replacing `hard_link` after fsync (P104): exactly one
creator wins and the others fail with `Error::FileExists`, without ever
overwriting the winner (requires a filesystem supporting `link(2)`).
