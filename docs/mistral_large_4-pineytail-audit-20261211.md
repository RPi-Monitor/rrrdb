# Ponytail audit — mistral_large_4 — 2026-12-11

One-shot audit of the whole repository. No code changed.

What this repo does: `rrrdb` is a pure Rust **library** (zero dependencies, `Cargo.toml` has an empty `[dependencies]`) that creates and updates RRD files (rrdtool format `0003`) so RPi-Monitor's `javascriptrrd` can read them. Assumed load: one writer process per file, an `update` every few seconds, files ~70 KiB typical (capped at 1 GiB by `create`), no network, no auth, no money. The "user input" is `CreateSpec`/`update` values; the "data write" is the `.rrd` file itself; the only shared state is that file across processes.

## Must fix

(nothing rises to data corruption in the single-writer case — all write paths are atomic temp+rename with fsync and temp cleanup, and every input is validated before any I/O)

1. **Concurrent `update` on the same file loses updates** — `src/update.rs:407-414`
   - What this is: `update` is read → patch in memory → atomic rename, with no lock. Two processes updating the same file concurrently both read the old state; the last rename wins and the other update is silently lost.
   - Problem: silent data loss under multi-process use; the file stays valid (tested in `tests/integration/p72_portability.rs:188`), but an update disappears without any error.
   - Fix: serialize writers — e.g. a `create_new` lockfile next to the target held for the duration of `update`, or state the single-writer contract in the crate-level docs and on `update`.
   - If we skip it: anyone running two updaters against one file loses samples with no error; documented in `docs/update-integrity.md` but not enforced.

2. **`create` with `overwrite: false` has a check-then-rename race** — `src/lib.rs:248-251`
   - What this is: `if !spec.overwrite && spec.path.exists() { return Err(FileExists) }` followed later by an unconditional rename in `atomic.rs:80`.
   - Problem: if another process creates the file between the `exists()` check and the rename, `create` silently replaces it instead of failing with `FileExists`.
   - Fix: when `overwrite` is false, open the temp file and use `link(2)`/`renameat2(RENAME_NOREPLACE)` semantics — smallest std-only option: try `OpenOptions::create_new` on the target first, or accept and document the race.
   - If we skip it: rare silent overwrite of a file another process just created; low probability, but the guarantee the API advertises ("never truncates an existing file", ADR-005) is not airtight.

## Should fix

3. **Legacy hidden API `write_skeleton`/`SkeletonSpec`/`skeleton_len` is still `pub` and non-atomic** — `src/lib.rs:115-172`
   - What this is: a stringly typed prototype kept `#[doc(hidden)] pub` "for tests"; unlike `create`/`update` it writes directly to the target (`create_new` + write, `lib.rs:158-161`) with no temp file and no fsync.
   - Problem: a crash mid-write leaves a partial, invalid file; it also contradicts the typed-contract ADR-008 the crate otherwise enforces. Used only by tests (`tests/integration/p02_format_skeleton.rs`, `p31_write_minimal.rs`, `src/reader.rs:787`); earlier internal audits flagged the same (docs/audit-actions.md CA-2).
   - Fix: delete the three items and port those few tests to `create_with_cur_row`.
   - If we skip it: anyone calling the hidden API gets a weaker durability guarantee than the main API; zero runtime risk for users of `create`/`update`.

4. **`update` has no file-size cap; only `create` enforces `MAX_FILE_SIZE`** — `src/update.rs:408-413`, `src/api.rs:20`
   - What this is: `update` does `std::fs::read(path)` (whole file in RAM) then rewrites the whole image via `write_bytes_atomic`.
   - Problem: a large file (e.g. a multi-GB RRD made by real `rrdtool`, which this crate happily reads) costs 2× file size in memory and a full-file write per update. The reader's count checks (`reader.rs:149-152`) prevent malicious-allocation blowup, so this is a resource bound issue, not a crash.
   - Fix: reject files above `MAX_FILE_SIZE` in `RrdState::from_bytes` (one `if`), or document the limit on `update`.
   - If we skip it: one oversized file makes every update allocate its full size twice; fine for RPi-Monitor's ~70 KiB profiles.

## Nice to have

5. **No parent-directory fsync after rename** — `src/atomic.rs:76-88`
   - What this is: temp file is fsync'd, then renamed, but the directory entry is never fsync'd.
   - Problem: power loss right after a successful return can lose the rename (update appears not applied). File is never partial. Already documented in `update.rs:402-406`.
   - Fix: `File::open(dir)?.sync_all()` after rename.
   - If we skip it: on power loss an update may be silently absent after reboot; data is never corrupted.

6. **`update` resets file permissions and replaces the inode** — `src/atomic.rs:80`
   - What this is: rename swaps in the temp file (default `0666 & ~umask`), so the original mode/ownership are lost.
   - Problem: a read-only or specially-owned `.rrd` becomes a normal writable file after one update (the p72 test relies on this to succeed).
   - Fix: copy the target's `Permissions` onto the temp file before rename when it exists.
   - If we skip it: cosmetic/ops surprise (mode bits change), no data loss.

7. **`update` on a symlinked path replaces the symlink with a regular file** — `src/update.rs:413`
   - What this is: rename-over-target semantics; the symlink itself is replaced, not its target.
   - Problem: surprising for users who symlink RRD files; the read at `:408` follows the link but the write does not.
   - Fix: document, or `canonicalize` before writing.
   - If we skip it: symlinks silently become regular files on first update.

8. **Test-helper near-copies across modules** — `src/lib.rs:907` vs `src/format.rs:1830` (`FailingWriter`), `src/update.rs:272` vs `src/reader.rs:397` (`poke_ulong`), `src/lib.rs:450`/`src/update.rs:424`/`src/atomic.rs:178` (`test_dir`), `src/reader.rs:333` vs `src/format.rs:1695` (`build_parts`), `src/lib.rs:548` vs `src/update.rs:432` (`minimal_spec`)
   - What this is: the same ~5 test fixtures copy-pasted per module.
   - Problem: any fix to one copy must be repeated in the others (already happened once — the atomic-write helpers were unified in P64 A1, these were not).
   - Fix: move them into one `#[cfg(test)]` shared module (e.g. extend `atomic::testkit`).
   - If we skip it: ~150 lines of test-only duplication; no runtime impact.

9. **No CI pipeline exists** — `.github/` contains only `.gitkeep`
   - What this is: AGENTS.md and README reference GitHub Actions / `run-tests.sh` with multi-arch Docker runs, but there is no workflow file.
   - Problem: the 32-bit (armhf/i686) coverage and mutation campaigns only run manually.
   - Fix: add one workflow running `./run-tests.sh --skip-docker` + fmt/clippy on push.
   - If we skip it: regressions are caught only locally.

10. **32-bit-only test branches are dead on the 64-bit host** — e.g. `src/update.rs:871-886`, `src/api.rs:609-648`, `src/format.rs:1099-1107`
    - What this is: `#[cfg(target_pointer_width = "32")]` tests that can never execute on x86_64/arm64.
    - Problem: they only run via the manual i686 Docker proxy; a regression there is invisible in normal `cargo test`.
    - Fix: none needed beyond wiring the i686 job into CI (see #9); or keep as-is.
    - If we skip it: acceptable today, but the safety net depends on a manually-run script.

Verdict: The crate is small, dependency-free, and disciplined: every write is atomic (temp + fsync + rename, temp cleaned on error — fault-injected at each phase in tests), all caller input is validated before I/O, overflow-prone arithmetic is checked, and the numeric behavior is pinned against the rrdtool oracle. The real risks are at the file level, not in the math: no writer locking (lost updates), a small `FileExists` race in `create`, and a hidden legacy API with a weaker write path. Nothing here corrupts data in the intended single-writer usage.

Lean: about -270 lines possible (legacy skeleton API ~120 lines in `src/lib.rs:53-172` plus its tests, duplicated test helpers ~150 lines); -0 dependencies possible (already zero).

Not checked: the bodies of most `tests/integration/*.rs` and `tests/fuzz/*` (only entry points and the p72 concurrency test were read), `scripts/*.sh` beyond their headers, the `docs/` and `prompt-context/` reports in depth, `VIBE_CODDING_REX.md` (explicitly marked do-not-read), and `target/`. No code was run or changed.
