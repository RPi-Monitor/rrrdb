# Audit ponytail — rrrdb (DeepSeek V4.1 Flash Free, effort max)

What this repo does: A zero-dependency Rust library that creates and updates RRD time-series files (format `0003`, `GAUGE`/`DERIVE` only) readable by `rrdtool` and the `javascriptrrd` reader. Entry points are `create`, `update`, and `RrdState::open`; there is no server, CLI, login, or network code in `src/`.

Load assumed: One local writer process per file on a Pi-class Linux machine (arm64/armhf/x86_64), updating every few seconds, with RPi-Monitor profiles around 70 KiB — but the API allows files up to 1 GiB, and the reader can be handed malformed or crafted files. `cargo test` is 390/390 green on this x86_64 host; `rrdtool` 1.11.0 and Node are installed and were used for the oracle checks.

## Must fix

1. **Reader accepts step/last_up values the update path cannot handle** (`src/reader.rs:140-142`, `src/time_seq.rs:127-136`, `src/api.rs:272-280`)
   - **What this is:** The reader rejects only `pdp_step == 0`; `create` also rejects a step above `i64::MAX`. `last_up` is accepted at the extremes of `i64`.
   - **Problem:** `rrdtool create --step 18446744073709551615` succeeds; the crate reads that file and `update` returns `Ok` while treating the step as `-1`, so the step and ring math are wrong. A crafted `last_up = i64::MIN` makes `update`/`RrdState::resolve_time` panic at `time_seq.rs:131` (“attempt to subtract with overflow”); a huge step can also panic at line 128. Both were reproduced.
   - **Fix:** In `RrdState::from_bytes`, reject `pdp_step > i64::MAX` (mirror `api.rs:275`) and reject negative `last_up` (or normalize with checked arithmetic and Euclidean modulo). Add regression tests from an oracle file with `--step u64::MAX` and a crafted `last_up`.
   - **If we skip it:** A legal-looking rrdtool file or a hostile file can crash the monitoring process or silently write wrong data.

2. **DERIVE sign handling diverges from rrdtool** (`src/pdp.rs:42-47`, `src/pdp.rs:59-77`, `src/pdp.rs:89-92`)
   - **What this is:** `strtod_prefix` returns NaN for any leading `-` in `last_ds`. rrdtool’s `rrd_diff` allows two same-sign integers and rejects only mixed signs.
   - **Problem:** Verified against rrdtool 1.11.0: `-42` then `-10` gives 3.2 in rrdtool but NaN in the crate; `42` then `-10` gives NaN in rrdtool but -5.2 in the crate. Negative readings are valid DERIVE inputs, so the crate silently loses or invents data. The parser also drops fractional digits; rrdtool only accepts simple signed integers for DERIVE.
   - **Fix:** Parse the sign of both values; return NaN when signs differ; compute the signed difference when both are negative; reject non-integer DERIVE readings. Add differential tests for negative→negative and positive→negative.
   - **If we skip it:** Valid DERIVE series with negative or mixed-sign readings are silently wrong or become unknown.

3. **Atomic rename drops file mode, owner, symlinks, and hard links** (`src/atomic.rs:38-42`, `src/atomic.rs:80`, `src/update.rs:407-413`)
   - **What this is:** Every write creates a fresh temp file with default permissions and renames it over the target. The old inode’s metadata and link relationships are discarded.
   - **Problem:** Verified: a `0600` file becomes `0644` after one update; a `0444` file becomes writable; a symlink is replaced by a regular file and the real target stays stale; two hard links diverge permanently. Owner, ACLs, and xattrs are also lost, and the temp file is world-readable under umask 022 while it is being written.
   - **Fix:** For `update` and `create(overwrite=true)`, stat the existing target (follow symlinks via `canonicalize`), create the temp with mode `0600`, copy the target’s permissions before rename, and document that hard links cannot survive a rename. At minimum, preserve mode and resolve symlinks.
   - **If we skip it:** Permissions quietly widen, and users updating a symlink write to the wrong file without any error.

4. **`create(overwrite=false)` has a check-then-use race** (`src/lib.rs:248-251`, `src/atomic.rs:80`)
   - **What this is:** The code checks `path.exists()`, then builds and writes a temp file, then renames it over the path anyway.
   - **Problem:** Two creators can both pass the existence check before either rename; the second rename silently replaces the first file, despite the documented `FileExists` guarantee. The race window includes the whole temp write, so it is large for big files.
   - **Fix:** When `overwrite=false`, publish the finished temp with `std::fs::hard_link(temp, path)` (which fails atomically if the target exists) and then remove the temp. Use rename only for `overwrite=true`. Add a racing test.
   - **If we skip it:** Concurrent boot scripts can silently destroy one writer’s file, exactly when two starters race.

5. **License files disagree** (`Cargo.toml:6`, `LICENSE:1-2`)
   - **What this is:** The manifest says `MIT`; the `LICENSE` file is GPL-3.
   - **Problem:** Users and publishers cannot tell which terms apply. This is a release blocker, and the vendored `javascriptrrd` files have their own MIT notice.
   - **Fix:** Pick one license with the author, then make `Cargo.toml`, `LICENSE`, the README, and any vendored notices agree. If GPL-3 is intended, check that the whole crate is compatible.
   - **If we skip it:** The crate may be published under the wrong terms.

## Should fix

6. **The whole file is read before any size check** (`src/reader.rs:121-124`, `src/update.rs:407-409`, `src/api.rs:20`)
   - **What this is:** `RrdState::open` and `update` call `std::fs::read` before any size guard. `MAX_FILE_SIZE` is enforced only inside `create`.
   - **Problem:** A 20 GiB sparse file, a 4 GiB corrupt file on a small Pi, `/dev/zero`, or a FIFO is read without limit — out-of-memory abort or hang — before the layout check can reject it. `fs::read` on a FIFO blocks.
   - **Fix:** Stat the file first and reject sizes over `MAX_FILE_SIZE` and non-regular files with a structured error. Read through `Read::take(MAX_FILE_SIZE + 1)` so growing or special files are also bounded. Add tests for a sparse oversized file and a FIFO.
   - **If we skip it:** One stray file can kill the monitoring process instead of returning `CorruptFile`.

7. **Update memory and I/O grow with the whole file, plus one `RingWrite` per cell** (`src/update.rs:32-43`, `src/update.rs:104-116`, `src/update.rs:407-413`, `src/format.rs:1069-1078`)
   - **What this is:** Each update reads the whole file, builds a `RingWrite` entry for every data cell to be written, patches, then writes and fsyncs the whole image. `create` writes each NaN double one call.
   - **Problem:** A long offline gap on an 80 MiB file (10 DS × 1M rows) can allocate about 320 MiB for `RingWrite` entries alone; at the 1 GiB API cap it is about 4 GiB. Every sample also rewrites and fsyncs the whole file: at 70 KiB and 6 updates/min that is roughly 620 MB of writes per day, and at 1 GiB it is 1 GiB per sample. This is a design limit, but the cap does not reflect it.
   - **Fix:** Store per-archive write ranges `{start_row, count, primary, secondary}` instead of per-cell entries; write the create data section in repeated chunks; document or lower `MAX_FILE_SIZE` for whole-file updates. Defer in-place patching to P73 measurements.
   - **If we skip it:** A large legal file or a long outage can OOM or crawl exactly when the device recovers, and SD-card wear is higher than expected.

8. **`write_skeleton` is a public writer that produces unreadable files** (`src/lib.rs:53-172`, `src/lib.rs:115-162`)
   - **What this is:** A `#[doc(hidden)] pub` legacy API with stringly typed fields, no spec validation, and a direct `create_new` write instead of the atomic helper.
   - **Problem:** Verified: `step=0`, `xff=9.9`, `pdp_cnt=0`, and `ds_type="FOO"` all return `Ok`, but the crate’s own reader rejects every resulting file. A write error after `create_new` leaves a partial or 0-byte file, and a huge `row_cnt` can fail mid-write and block retries with `AlreadyExists`.
   - **Fix:** Delete `SkeletonSpec`, `write_skeleton`, and `skeleton_len`; move the few test uses to `create_with_cur_row`. If the API must stay, route it through the validated `create`/`create_inner` path and the atomic helper.
   - **If we skip it:** Callers can produce files no reader accepts, and the public surface carries a test-only prototype.

9. **No CI, and the manual test environment is unpinned** (`.github/` contains only `.gitkeep`, `run-tests.sh:86-89`, `tests/docker/Dockerfile:21-27`)
   - **What this is:** Nothing runs fmt, clippy, or tests automatically. The manual runner is the only gate. The Docker image floats `debian:bookworm` and installs Rust `stable` via `curl | sh` as root, while `rust-toolchain.toml` pins 1.97.1.
   - **Problem:** A fresh test run without `rrdtool` or `node` panics; armhf-only regressions are found by hand, if at all; the environment can drift. P81 plans CI, but it is not present today.
   - **Fix:** Add one GitHub Actions workflow calling the existing scripts (fmt, clippy, test; install rrdtool/node; keep the i686 exclusions). Pin the Docker base and toolchain to the repository’s pinned versions instead of floating `stable`.
   - **If we skip it:** The strong test suite exists but does not protect the branch.

10. **Oracle fixtures are only checked for existence** (`tests/integration/p12_fixtures.rs:19-42`, `tests/fixtures/cases/*`)
    - **What this is:** p12 checks that each `.info.txt` has a non-empty `.dump.xml`/`.fetch.txt` and that `MANIFEST.md` contains two strings. No test reads the fixture content.
    - **Problem:** There are 20 fixture files (666 lines) plus `generate.sh`; break the reader completely and p12 stays green. The suite claims oracle-fixture coverage it does not have.
    - **Fix:** Either add a real test that parses a case and compares it to `.info.txt`/`.fetch.txt`, or delete `cases/`, `generate.sh`, `MANIFEST.md`, and p12. Keep the `javascriptrrd` fixtures used by p51.
    - **If we skip it:** False confidence and maintenance burden from reference data that never runs.

11. **The fuzz harness is hard to run and the reader fuzzer is blind to time resolution** (`tests/fuzz/README.md:22-28`, `tests/fuzz/fuzz_targets/fuzz_reader.rs:16-19`)
    - **What this is:** The README says `cd tests/fuzz` then `cargo fuzz run ...`; cargo-fuzz then looks for `tests/fuzz/fuzz/Cargo.toml` and fails (verified: “could not read … /workspace/rrrdb/fuzz/Cargo.toml”). `fuzz_reader` only calls `RrdState::from_bytes`; only `fuzz_update` reaches `update`.
    - **Problem:** The documented commands do not run, no CI runs fuzzing, and the reader target cannot find parser→time-resolution panics such as finding 1. Corpus and artifacts are gitignored and empty.
    - **Fix:** Change the README to run from the repository root with `--fuzz-dir tests/fuzz`; add `resolve_time` to `fuzz_reader`; add the step/negative case to p71; document the campaign as manual or wire a short job.
    - **If we skip it:** The tool meant to catch parser panics stays undiscoverable and misses a known panic class.

12. **`update` rustdoc omits the single-writer rule** (`src/update.rs:393-406`, `docs/update-integrity.md:57-62`)
    - **What this is:** The integrity section documents the atomic swap and durability, but not that concurrent `update` calls are unsynchronized and last-rename-wins. The separate docs file does document it.
    - **Problem:** A caller reading only the API docs can run two writers; both return `Ok`, and one sample is silently lost. The p72 test checks only that the file stays valid.
    - **Fix:** Add one paragraph to the `update` rustdoc: callers must serialize writers per file. Mention a lockfile only if multi-process writes become a real requirement.
    - **If we skip it:** Users who read only the API docs will race and lose samples silently.

## Nice to have

13. **Temp-file naming rejects valid paths and cleanup can delete a foreign file** (`src/atomic.rs:47-58`, `src/atomic.rs:76-86`)
    - **What this is:** The temp name embeds the target filename via `to_str()`, and cleanup runs on every error, including `open_tmp` failing because the temp already exists.
    - **Problem:** Verified: a valid non-UTF-8 filename returns `InvalidSpec`; a 240-character name fails with `ENAMETOOLONG` even though the target is valid (the long-name limit is partly documented). If a stale or planted file occupies the predictable `.{name}.rrrdb-tmp-{pid}-0` slot, the call fails and then deletes a file it did not create.
    - **Fix:** Build the temp name from `OsString` raw bytes with a short fixed prefix and a random suffix; retry on `EEXIST`; remove the temp only when this call created it. Add tests for non-UTF-8 and long names.
    - **If we skip it:** Some legal paths are unusable, and cleanup can delete foreign files.

14. **Reader and writer disagree on valid DS names and `last_up_usec`** (`src/reader.rs:215-225`, `src/reader.rs:272-294`, `src/api.rs:141-162`)
    - **What this is:** `create` requires DS names of 1–19 bytes in `[A-Za-z0-9_-]`; the reader checks only UTF-8 and duplicates. `create` always writes `last_up_usec=0`; the reader copies any `u64` value.
    - **Problem:** A crafted file can expose empty names, 20-byte names with no NUL, spaces, slashes, or newlines. A C-style consumer that expects a NUL can read into the next field; newlines also make error messages confusing. `last_up_usec = u64::MAX` leaks bogus state.
    - **Fix:** Reuse the `api.rs` name checks in `RrdState::from_bytes` and report `CorruptFile`. Reject `last_up_usec >= 1_000_000`.
    - **If we skip it:** The same validity rule is enforced in one direction only, and bogus public state reaches downstream consumers.

15. **Crafted prep counters can divide by zero and write infinity** (`src/reader.rs:272-287`, `src/pdp.rs:135-149`)
    - **What this is:** The reader copies `pdp_prep`/`cdp_prep` scratch counters verbatim. `process_pdp_st` divides by `elapsed*step - unkn - pre_unknown` without checking the denominator.
    - **Problem:** Verified: patch a file to `unknown_sec=5`, `PDP_val=42`, step 10, then update at 15 with an out-of-bounds value; the denominator is zero and the ring receives `inf`. The existing denominator-zero test uses a zero carry, not a non-zero one.
    - **Fix:** Validate scratch counters against legal bounds when reading (check oracle-produced files first), or guard with `if denominator <= 0.0 { NaN }`. Add a regression test with a non-zero carry.
    - **If we skip it:** Corrupt or foreign prep state silently falsifies the next update instead of being rejected.

16. **`--skip-docker` still runs the full report campaign** (`run-tests.sh:4-6`, `run-tests.sh:89`)
    - **What this is:** The “fast” local-only flag still runs `./scripts/generate-reports.sh` (two coverage runs plus the mutant campaign, about 10 minutes).
    - **Problem:** The quick check costs as much as the full gate, so it is run less often. Lines 93–101 also reassign `CACHED` redundantly.
    - **Fix:** Add a `--skip-reports` flag (or make reports opt-in with `--skip-docker`) and remove the redundant `CACHED` branch.
    - **If we skip it:** Slower feedback and fewer checks.

17. **Test helpers are still copied per file and leak directories on panic** (`src/lib.rs:455-474`, `src/update.rs:424-430`, `src/atomic.rs:178-185`, `tests/integration/p70_properties.rs:27`, `tests/integration/p71_fuzz.rs:31`)
    - **What this is:** The shared `common.rs` covers integration tests, but the unit tests have their own temp-dir helpers, and p70/p71 each define an `Rng`.
    - **Problem:** A panicking test leaks its `target/tmp` directory forever, and a helper fix lands in one copy and misses others.
    - **Fix:** Move the RAII temp dir into `atomic::testkit`, and move `Rng`/`mutate`/oracle runners/spec builders into `tests/integration/common.rs`. Delete the copies.
    - **If we skip it:** Slow disk creep and divergent test infrastructure.

18. **`create` writes the data section one NaN double at a time** (`src/format.rs:1069-1078`)
    - **What this is:** `RrdFile::write_to` loops over every ring cell and calls `write_bytes` with 8 bytes.
    - **Problem:** A 1 GiB file means about 134 million calls. `BufWriter` avoids one syscall per value, but the per-call overhead is still significant.
    - **Fix:** Fill a repeated chunk buffer (for example 8 KiB of NaN) and write it block by block.
    - **If we skip it:** Large creations are slower than necessary.

19. **Pre-epoch timestamps inflate intervals** (`src/time_seq.rs:124-136`)
    - **What this is:** The step alignment uses truncated `%` like C. For negative times, `pre_int` can exceed the elapsed time and `post_int` can go negative. For example, `last_up=-15`, update at `-5`, step 10 gives `pre_int=15` for 10 seconds elapsed.
    - **Problem:** A crafted file with a negative `last_up` gets inflated values (1.5× in the example); the negative carry is silently masked when written as an unsigned count.
    - **Fix:** Reject negative `last_up`/`at` in `resolve_update_time` (cheapest), or use Euclidean modulo with signed counters.
    - **If we skip it:** Hand-crafted pre-1970 files get quietly wrong values instead of a structured error.

20. **`heartbeat` escapes the native-range check on 32-bit** (`src/api.rs:163-168`, `src/format.rs:299-307`)
    - **What this is:** `DataSourceSpec::validate` checks `heartbeat > 0` only; `step`, `pdp_per_cdp`, and `rows` also get `fits_ulong`.
    - **Problem:** On 32-bit targets, `heartbeat = 2^32` passes validation, then fails during the write as `Io(InvalidInput)` after the temp file was created, instead of `InvalidSpec` up front. Cleanup still works, so there is no corruption.
    - **Fix:** Add `fits_ulong(self.heartbeat, ULONG_SIZE)` to `DataSourceSpec::validate`, plus the 32-bit test beside the existing range tests.
    - **If we skip it:** 32-bit callers get a confusing late I/O error for a plain validation problem.

Verdict: The core format and layout engine is careful: checked `u64` math, zero `unsafe`, 390 tests green, and real differential, fuzz, and portability work. The risks are at the API boundary: fix the reader/update validation panic and the DERIVE sign bug first, then the atomic-replace metadata loss and the `create` race. The rest is hardening, documentation, and dead-weight removal.

Lean: -~1,200 lines, -0 dependencies possible (mostly the legacy skeleton writer, unused oracle fixtures, duplicate smoke test, and copied test helpers; if the fixtures are kept and asserted instead, roughly -360 lines).

Not checked: 32-bit/armhf/i686 execution (only x86_64 tests were run; the 32-bit notes are code-based), clippy/fmt/coverage/mutation/Docker runs, the bodies of p33–p51/p70/p71 beyond the paths cited, `scripts/`, `reports/`, vendored JavaScript line by line, and the semantic validity of stored ring doubles. Per repository rules I did not read `VIBE_CODDING_REX.md`; the parent-directory fsync limit is documented and not counted. No files were changed; all repro programs ran under `/tmp/opencode`.
