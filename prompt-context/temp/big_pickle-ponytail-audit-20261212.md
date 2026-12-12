What this repo does:
`rrrdb` is a small Rust library that creates and updates RRD (round-robin database) files in the standard `0003` format, so tools like `javascriptrrd` and `rrdtool` can read them. It has no network/server code; the main work is file read/validate, in-memory math for updates, and atomic file replace on disk.

Load assumed: a local monitor (like RPi-Monitor) calling `create`/`update` now and then on small files (KB to a few MB), usually one process, sometimes a few concurrent updates on the same file (Linux x86_64/arm64/armhf).

**Must fix**

1. **Whole file read has no size limit** (`src/reader.rs:L122-126`, `src/update.rs:L408-414`)
   - **What this is:** `RrdState::open` and `update` read the whole target file into memory with `fs::read` before checking it.
   - **Problem:** A very large file is fully loaded first. Example: if a caller points `open`/`update` at a 10 GB file, the process tries to allocate 10 GB, even though `create` refuses files over `MAX_FILE_SIZE` (`src/api.rs:L20-L23`, `src/api.rs:L338-L350`).
   - **Fix:** Before reading, check file size (`metadata().len()`) and reject anything larger than `MAX_FILE_SIZE` with a clear error; then read. Same guard in both places.
   - **If we skip it:** A wrong path or hostile file can make the process run out of memory and crash.

2. **Temp-file name breaks valid non-UTF8 Linux paths** (`src/atomic.rs:L47-L62`)
   - **What this is:** Atomic write builds a temp name from the target file name.
   - **Problem:** It converts the file name with `to_str()` and fails if it is not UTF-8. Example: on Linux a file name can contain bytes like `0xFF`; `create`/`update` on that valid path returns `InvalidSpec("invalid target path...")`.
   - **Fix:** Build the temp name with `OsStr`/`OsString` (keep the bytes), not `String`/`to_str()`. Keep the same temp-file pattern.
   - **If we skip it:** The library fails on some real Linux file names, even though the OS allows them.

**Should fix**

3. **Internal errors are reported as caller input errors** (`src/update.rs:L318-L381`)
   - **What this is:** When patching the file image, encoding failures are turned into `Error::InvalidSpec`.
   - **Problem:** These failures come from internal state/encoding, not from the `update` values the caller passed. Example: a bad internal `last_ds` encoding path would be reported as "invalid specification", which conflicts with the split already made in ADR-027 (`InvalidSpec` vs `InternalInvariant`, `src/error.rs:L10-L43`).
   - **Fix:** Return `Error::InternalInvariant` (or `Error::Io` where it is truly an I/O/encoding write issue) for these internal patch/encode failures.
   - **If we skip it:** Callers get the wrong error kind and may debug their input instead of a crate bug.

4. **Old hidden public API is still exposed** (`src/lib.rs:L60-L173`, used by `tests/integration/p02_format_skeleton.rs`, `tests/integration/p31_write_minimal.rs`)
   - **What this is:** `SkeletonSpec`, `write_skeleton`, and `skeleton_len` are still public (only hidden from docs).
   - **Problem:** This path skips the typed spec checks (`CreateSpec::validate`, `MAX_FILE_SIZE`) and accepts raw strings like `ds_type`. It is extra public surface that must be kept working and understood.
   - **Fix:** Move these helpers into test-only code (or `pub(crate)` behind a test helper) and keep one small internal builder for the two format tests.
   - **If we skip it:** More API to maintain by accident; future users may call the hidden path and bypass the safety checks.

**Nice to have**

5. **Create does heavy work before the “file exists” check** (`src/lib.rs:L247-L277`)
   - **What this is:** `create` validates input, draws random rows, builds the full file image, then checks `overwrite`/existing file.
   - **Problem:** For a large valid spec, it can build a big in-memory image before failing with `FileExists`. Example: a near-limit spec on an already-existing path allocates and formats data, then errors.
   - **Fix:** When `overwrite` is false, check `path.exists()` before building the image (keep the final atomic create behavior as-is).
   - **If we skip it:** Extra CPU/memory on a failing create call; no data corruption.

Verdict: Healthy overall; fix 1 and 2 first (memory blow-up on big files, and non-UTF8 paths failing).
Lean: -3 public items possible (the hidden skeleton API) if moved to test-only code.
Not checked: I did not run `cargo test`/coverage/mutation or Docker multi-arch here; I did not read every integration/fuzz test case; I did not audit `scripts/` Python/awk in detail; I assumed the differential oracle results reported in `prompt-context/current-task.md` and ADRs are current.
