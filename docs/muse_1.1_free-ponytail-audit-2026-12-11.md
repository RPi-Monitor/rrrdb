What this repo does: A zero-dependency Rust library that creates and updates RRD time-series files (format `0003`, `GAUGE`/`DERIVE` only) readable by `rrdtool` and the `javascriptrrd` reader. Entry points are `create`, `update`, and `RrdState::open`; there is no server, CLI, login, or network code in `src/`.

Load assumed: One local writer process per file on a Pi-class Linux machine (arm64/armhf/x86_64), updating every few seconds, files around the RPi-Monitor profiles (~70 KiB) — but the API allows up to 1 GiB, and the reader may be handed malformed or crafted files. I ran `cargo test`: 390/390 green in 24 s.

## Must fix

1. **Reader accepts `pdp_step > i64::MAX`: panic and garbage updates** (`src/reader.rs:140-142`, `src/time_seq.rs:127-136`)
   - **What this is:** The reader checks only `pdp_step == 0`. `create` rejects step above i64::MAX because the update math casts it to a signed long (`src/api.rs:272-280`); the file-reading path has no equivalent check, so the cast wraps negative.
   - **Problem:** A crafted file with `pdp_step = u64::MAX` and `last_up = i64::MIN` makes public `update()` panic at `time_seq.rs:128` ("attempt to calculate the remainder with overflow") — reproduced. With step just above i64::MAX, updates return `Ok` but silently write wrong ring rows or none at all.
   - **Fix:** Reject `pdp_step > i64::MAX` in `RrdState::from_bytes` as `CorruptFile`, mirroring `api.rs:275`; add the same guard in `resolve_update_time`.
   - **If we skip it:** Opening a hostile or corrupt file can crash the caller, and milder cases silently corrupt monitoring data.

2. **License files disagree** (`Cargo.toml:6`, `LICENSE:1-2`)
   - **What this is:** The manifest says `MIT`. The `LICENSE` file is GPL-3.
   - **Problem:** A publisher or user cannot tell which licence applies. This blocks a clean first release.
   - **Fix:** Pick one licence and make both files say the same thing.
   - **If we skip it:** The crate may be published under the wrong terms.

3. **Whole file is loaded into memory before any size check** (`src/reader.rs:121-124`, `src/update.rs:408`)
   - **What this is:** `open` and `update` call `std::fs::read` before any size guard. The 1 GiB cap (`MAX_FILE_SIZE`, `src/api.rs:20`) is enforced only inside `create`; checks happen after allocation.
   - **Problem:** A sparse 20 GiB file, a 4 GiB corrupt `.rrd` on a small Pi, `/dev/zero`, or a FIFO is read without limit — out-of-memory abort or hang — before the layout check at `reader.rs:179` can reject it.
   - **Fix:** Stat the file first and reject sizes over `MAX_FILE_SIZE` with a normal error, then read through `Read::take(MAX_FILE_SIZE + 1)` so growing or special files are also bounded.
   - **If we skip it:** One stray large file kills the monitoring process instead of returning `CorruptFile`.

4. **`create` with `overwrite=false` has a race** (`src/lib.rs:248-251`, `src/atomic.rs:80`)
   - **What this is:** The code checks "file exists?", then writes a temp file and later renames it over the path anyway. The docs promise `FileExists` and an untouched existing file (`src/lib.rs:188-189`).
   - **Problem:** Two processes both pass the check (the window lasts the whole temp-file write). The second rename silently replaces the first file. The documented "concurrent calls are the caller's problem" note covers `update`, not this flag.
   - **Fix:** When `overwrite=false`, link the finished temp file to the target with `std::fs::hard_link` instead of renaming. The link fails if the target exists. Standard library only.
   - **If we skip it:** A second writer can silently destroy the first writer's file, exactly when two starters race at boot.

5. **`write_skeleton` writes invalid files and leaves empty files** (`src/lib.rs:53-172`)
   - **What this is:** A public legacy writer (doc-hidden) with string fields and no spec checks, writing directly with `create_new` instead of the atomic helper.
   - **Problem:** Verified: `step=0`, `ds_type="FOO"`, `xff=9.9`, `pdp_cnt=0` all return `Ok`, but this crate's own reader then rejects the file. A huge `row_cnt` fails inside the write after the file is created, leaving a 0-byte file that blocks retries with `AlreadyExists`; a disk-full error mid-write leaves a truncated file.
   - **Fix:** Delete `SkeletonSpec`/`write_skeleton`/`skeleton_len` and move their few test uses (p02, p31, one in `reader.rs:787`) to `create_with_cur_row`.
   - **If we skip it:** Callers can produce files no reader accepts, and debris blocks a retry.

## Should fix

6. **A long offline gap materializes one `RingWrite` per data cell** (`src/update.rs:32-43`, `src/update.rs:104-116`)
   - **What this is:** `plan_update` builds a vector with one 32-byte entry per ring cell to be written, on top of the whole file already in memory.
   - **Problem:** An 80 MiB file (10 DS × 1M rows) updated after a year offline pushes 10M entries ≈ 320 MiB transient memory — likely OOM on a Pi; at the 1 GiB API maximum it is ~4 GiB. Steps are capped per archive (`src/rra.rs:50-56`), but the cells are not.
   - **Fix:** Record per-archive write ranges (start row, count, primary, secondary value) instead of per-cell entries, and stream them into the byte buffer in `apply_plan_to_bytes`.
   - **If we skip it:** The first update after a long outage — exactly when the device recovers — can crash the process.

7. **Huge and non-finite values poison DERIVE round-trips and GAUGE rings** (`src/pdp.rs:42-47`, `src/pdp.rs:59-77`, `src/unknown.rs:89-103`)
   - **What this is:** The last submitted value is stored as text (`last_ds`), truncated to 29 chars, and parsed back for the next DERIVE diff; the parser knows no `inf`/`nan` words. Separately, `decide_pdp` rejects NaN rates but lets infinite rates through as "known".
   - **Problem:** Verified: submitting `1e30` twice on DERIVE gives a bogus diff of `9.9e29` instead of 0 (truncated baseline parses back as `1e28`). Submitting `±∞` is accepted as a known measurement, writes infinity bytes into the ring, and breaks the DERIVE chain after it; `rrdtool` itself rejects `inf`/`nan` for DERIVE.
   - **Fix:** Treat a non-finite rate as unknown in `decide_pdp` (one line beside the NaN arm at `unknown.rs:99`, mirroring the oracle-tested NaN behavior), and reject DERIVE submissions whose plain form exceeds 29 chars until an exponent form is probed against the oracle end-to-end. Add tests: no test submits infinity anywhere today.
   - **If we skip it:** One odd value poisons every later DERIVE point in that file, or plants non-finite values downstream consumers may choke on.

8. **Rename on write drops file mode, symlinks, and hard links** (`src/atomic.rs:38-42`, `src/atomic.rs:80`, `src/update.rs:408-413`)
   - **What this is:** Every write creates a fresh temp file with default permissions and renames it over the target, discarding the old inode's mode, owner, and link relationships.
   - **Problem:** Verified: a `0600` file becomes `0644` after one update (a `0444` file becomes writable `0644`); updating through a symlink returns `Ok`, replaces the symlink with a regular file, and leaves the real target stale; two hardlinks to one inode diverge permanently.
   - **Fix:** Canonicalize the target path at `update`/`create` entry so symlinks survive, copy the existing file's permissions onto the temp file before rename, and document that hardlinks cannot survive a rename.
   - **If we skip it:** Permissions quietly widen, and symlink users update the wrong file without any error.

9. **Concurrent `update` calls silently lose data, and the API doc hides it** (`src/update.rs:407-414`, `docs/update-integrity.md:57-62`)
   - **What this is:** `update` reads the file, plans, then renames. No lock (documented V1 decision in `docs/update-integrity.md`), but the rustdoc on `update()` itself (lines 393–406) never states the single-writer rule.
   - **Problem:** Writer A plans at t=1010, writer B writes t=1020 first, then A renames its stale plan over B. Both returned `Ok`; B's sample is lost with no error. The p72 concurrency test asserts only that the file stays valid.
   - **Fix:** Add one paragraph to the `update` rustdoc: callers must serialize writers per file. Add a sidecar lockfile only if multi-process writes become a real need (locking the `.rrd` inode itself does not survive rename).
   - **If we skip it:** Users who read only the API doc will race and lose samples silently.

10. **Every update rewrites and fsyncs the whole file; `create` writes doubles one by one** (`src/update.rs:407-413`, `src/format.rs:1074-1078`, `src/api.rs:14-20`)
    - **What this is:** `update` reads, patches, writes, and fsyncs all bytes per sample, even when no step boundary is crossed. `create` loops one 8-byte `write_bytes` call per NaN double in the data section.
    - **Problem:** Fine at ~70 KiB, but the allowed 1 GiB max means 1 GiB read + write + fsync per update and ~134M tiny write calls per create. Whole-file rewrite is the documented atomicity trade-off; the trap is that nothing warns that legally-created large files make every sample cost a full rewrite.
    - **Fix:** Write `create`'s data section in chunks from a repeated buffer (safe, local). Document the per-update whole-file cost next to `MAX_FILE_SIZE`; skip in-place patching unless P73 measurements on large profiles demand it.
    - **If we skip it:** Large files wear the SD card and crawl; real profiles are unaffected.

11. **Fixture test asserts only that files are non-empty; smoke test duplicates a unit test** (`tests/integration/p12_fixtures.rs:19-42`, `tests/integration/smoke.rs:4-28`)
    - **What this is:** p12 checks the 21 committed oracle fixture files exist and have length > 0, and that `MANIFEST.md` contains two substrings. No test ever compares reader output against fixture content (grep: only p12 references `fixtures/cases`).
    - **Problem:** Break the reader's parsing completely and p12 stays green; the 666 lines of fixtures plus `generate.sh` are dead weight that looks like coverage.
    - **Fix:** Either make one real test compare parsed output to the `.info`/`.fetch` fixtures, or delete p12, `cases/`, `generate.sh`, `MANIFEST.md`, and `smoke.rs` (its assertion already lives in `src/api.rs:400-403`).
    - **If we skip it:** The suite claims oracle-fixture coverage it does not have, and 24 files of reference data rot untested.

12. **Fuzz harness: documented commands fail, and the reader fuzzer never reaches time resolution** (`tests/fuzz/README.md:24-27`, `tests/fuzz/fuzz_targets/fuzz_reader.rs:16-19`)
    - **What this is:** The README says `cd tests/fuzz && cargo fuzz run …`, which fails (verified: wrong manifest path; `--fuzz-dir tests/fuzz` from the root works). `fuzz_reader` calls only `RrdState::from_bytes`.
    - **Problem:** Nobody can run the fuzzer by following the docs, and even when run it cannot find panic-class bugs like finding 1, because `resolve_time`/`update` are never called on parsed states. No script or CI ever runs it; there is no corpus.
    - **Fix:** Correct the three README commands to use `--fuzz-dir`, and in `fuzz_reader` also call `resolve_time(Timestamp::At(last_up + 1))` on successful parses.
    - **If we skip it:** The one tool meant to catch parser panics stays undiscoverable and blind to the exact bug class already found.

13. **No CI, and the test environment is unpinned** (`.github/` holds only `.gitkeep`; `run-tests.sh:86-89`; `tests/docker/Dockerfile`)
    - **What this is:** Nothing runs fmt/clippy/tests automatically (P81 in `prompt-context/PLAN.md` plans it). Manual runs use `run-tests.sh`. The Docker image floats `debian:bookworm` and installs Rust via `curl | sh` with latest stable as root, even though versions are documented in `docs/run-tests.md` but never enforced.
    - **Problem:** A fresh `cargo test` without `rrdtool` installed panics ("rrdtool must be installed"), armhf-only regressions are found by hand if at all, and the Docker environment is not reproducible.
    - **Fix:** Add one CI workflow calling the existing scripts (fmt, clippy, test, with `rrdtool` + `node` installed; `rrdtool` oracle tests cfg'd out on the i686 proxy), and pin the Docker base/toolchain to match `rust-toolchain.toml` instead of a fifth copy of the command list.
    - **If we skip it:** Breakage is found late, on one machine, with a drifting environment.

14. **Remaining test helpers are still copied per file, and leak directories on panic** (`src/lib.rs:450-474`, `src/update.rs:424-430`, `src/atomic.rs:178-185`; runners in `p33`/`p46`/`p50`, PRNG in `p70`/`p71`)
    - **What this is:** `common.rs` now shares the main integration helpers (the bulk of the previous report's finding), but copies remain: the RAII temp dir exists in `lib.rs` while `update.rs`/`atomic.rs` use plain-path copies with 21 manual cleanups; `Rng` is byte-identical in p70/p71; three files re-implement oracle runners (one with blanket comma replacement that diverges from `common::normalize_locale`); spec builders near-copy `spec_with_rras` in p33/p46/p50/p51.
    - **Problem:** A panicking test (common during mutation campaigns) leaks its `target/tmp` directory forever, and a helper fix lands in some files and misses others.
    - **Fix:** Move the RAII `TestDir` into the existing shared `atomic::testkit` home and `Rng`/`mutate`/runners/spec builders into `tests/integration/common.rs`; delete the copies and manual cleanups (~140 lines net).
    - **If we skip it:** Slow disk creep in `target/tmp` and divergent test infrastructure.

## Nice to have

15. **Crafted prep counters are trusted into a division** (`src/reader.rs:272-287`, `src/pdp.rs:144-149`)
    - **What this is:** The reader copies `pdp_prep`/`cdp_prep` scratch counters verbatim (e.g. unknown-second counts far above any legal value, or above 2^53 where the f64 conversion loses precision), and `process_pdp_st` divides by `step − unkn − pre_unknown` with no guard.
    - **Problem:** A crafted cdp counter ≥ `pdp_cnt` forces the next known CDP to NaN (known data silently discarded); a crafted pdp state can make the denominator zero or negative, producing ±∞ or sign-flipped values in the ring. The denominator-zero test uses a zero carry (`0/0 = NaN`), not a nonzero one.
    - **Fix:** Validate counter ranges in the reader conversion (check the legal bound against oracle-produced files first), and add a one-line `denominator <= 0.0 → NaN` guard in `process_pdp_st`.
    - **If we skip it:** Corrupt or foreign-written prep state silently eats or falsifies the next update instead of being rejected as corrupt.

16. **Reader accepts DS names and `last_up_usec` values that `create` forbids** (`src/reader.rs:215-225`, `src/reader.rs:294`, `src/api.rs:141-162`)
    - **What this is:** The reader checks only UTF-8 and duplicates for names; `create` also requires 1–19 bytes and charset `[a-zA-Z0-9_-]`. `last_up_usec` is copied unchecked.
    - **Problem:** Empty names, 20-byte names with no NUL terminator, and names containing spaces, slashes, or newlines (echoed into error strings) are accepted from files; `last_up_usec = u64::MAX` is exposed as-is where the semantic range is < 1,000,000.
    - **Fix:** Reuse the `api.rs` name checks in the reader loop (as `CorruptFile`) and reject `last_up_usec >= 1_000_000`.
    - **If we skip it:** The same rule is enforced in one direction only, and bogus public state leaks to downstream consumers like the JS reader.

17. **Pre-epoch timestamps produce inflated intervals** (`src/time_seq.rs:124-131`)
    - **What this is:** Step alignment uses truncated `%` (matching C), so for negative times `pre_int` can exceed the elapsed time and `post_int` goes negative (e.g. `last_up=-15, at=-5, step=10` gives `pre_int=15` for 10 s elapsed). Negative `start` at `create` is now a deliberate, tested oracle-matching policy (`src/lib.rs:240-245`); this is about negative `last_up` read from a file.
    - **Problem:** A known update over a pre-epoch interval accumulates `rate × 15` into a 10-second step (1.5× inflation) and stores a negative carry that is silently masked to 0 on disk. Realism is low — neither this crate nor the oracle CLI creates such files — hence the rank.
    - **Fix:** Reject negative `at`/`last_up` in `resolve_update_time` (cheaper than Euclidean modulo plus signed step counters).
    - **If we skip it:** Hand-crafted pre-1970 files get quietly inflated values instead of a structured error.

18. **Temp-file naming rejects valid paths and cleanup can delete foreign files** (`src/atomic.rs:47-58`, `src/atomic.rs:83-86`)
    - **What this is:** Temp names embed the full target filename via `to_str()`, and any error — including "temp already exists" — triggers `remove_file` on that path.
    - **Problem:** Verified: a valid Linux filename with non-UTF-8 bytes makes `create`/`update` fail with `InvalidSpec`; names ≳230 bytes exceed `NAME_MAX` through the embedded prefix (this failure is currently clean and tested in p46). Separately, if a stale or planted file occupies the predictable `.{name}.rrrdb-tmp-{pid}-0` slot (pid reuse after a crash), the call fails once and deletes a file it never created.
    - **Fix:** Build the temp name as an `OsString` from raw bytes with a short fixed prefix plus a random suffix (the codebase already seeds randomness this way in `draw_cur_rows`), retry on `EEXIST`, and only remove the temp when this call created it.
    - **If we skip it:** Legal filenames are unusable, and a crashed predecessor's leftover temp becomes a spurious first-call failure.

19. **`run-tests.sh --skip-docker` ("fast") still runs the full ~10-minute reports campaign** (`run-tests.sh:5-6`, `run-tests.sh:89`)
    - **What this is:** The reports step (two full llvm-cov runs plus the 594-mutant campaign, recorded at 10 min in `decisions.md`) runs unconditionally; there is no `--skip-reports` flag. Lines 93–101 also reassign `CACHED` redundantly.
    - **Problem:** The advertised fast path takes as long as the full local gate, discouraging running tests at all.
    - **Fix:** Add a `--skip-reports` flag (~6 lines) and delete the redundant `CACHED` branch.
    - **If we skip it:** Every quick check costs ten minutes, so fewer checks happen.

20. **Heartbeat escapes the native-range check on 32-bit** (`src/api.rs:163-168`, `src/format.rs:299-307`)
    - **What this is:** `validate` bounds step, `pdp_per_cdp`, and rows with `fits_ulong`, but heartbeat is checked only for `> 0`.
    - **Problem:** On 32-bit targets `heartbeat = 2^32` passes validation, then fails mid-write as `Io(InvalidInput)` instead of `InvalidSpec` up front (temp cleanup still works, so no corruption — just the wrong error at the wrong time).
    - **Fix:** Add the same `fits_ulong(self.heartbeat, ULONG_SIZE)` check in `DataSourceSpec::validate`, plus the 32-bit test beside the existing ones at `api.rs:611-648`.
    - **If we skip it:** 32-bit callers get a confusing late I/O-flavored error for a plain validation problem.

Left out as smaller (7): no doctest `Examples` on `create`/`update` although `prompt-context/RULES.md` asks for one (verified: zero `Examples` sections); no `rust-version` floor in `Cargo.toml` although newer std APIs are used (`div_ceil`, `is_some_and`); no `#![forbid(unsafe_code)]` in `src/lib.rs`; `poke_ulong`/`poke_time_t` still report internal invariants as `InvalidSpec` (`src/update.rs:272-287`); duplicated mutant-triage blocks in the two report scripts and a phantom `index.html` path printed by `run-mutants-i686.sh:95`; per-call `Vec` allocation in `encode_ulong` (`src/format.rs:97-103`); duplicate NaN→0 counter logic in `src/rra.rs:70-74` vs `unkn_of` at `src/rra.rs:174-180`.

Verdict: Fix 1–5 first (panic on crafted file, licence mismatch, unbounded read, `create` race, skeleton writer). The core engine is otherwise strong: checked layout math, zero dependencies, zero `unsafe`, oracle-differential tests, and all 390 tests verified green for this audit.
Lean: -1320 lines, -0 dependencies possible (root crate already has none; assumes finding 5 and 11 deletions are accepted — if fixtures are kept and asserted instead, about -480 lines).
Not checked: generated `reports/` and `target/` artifacts; `VIBE_CODDING_REX.md` (repo rules say do not read it); `INVENTAIRE_P00.md`, `CONTRAT_COMPATIBILITE.md`, `STRATEGIE_TESTS.md`, and most of `prompt-context/decisions.md` in full; integration-test bodies p33–p51 and p70/p71 in full (read p12 and p72 partially, plus `common.rs`); unit-test sections below the production code in `pdp.rs`/`rra.rs`/`unknown.rs`/`format.rs`; `scripts/render_reports_html.py` and `scripts/merge-lcov.awk` internals; the vendored `rrdFile.js`/`binaryXHR.js` bodies line by line; coverage/mutation/fuzz campaigns, clippy/fmt, and the 32-bit/armhf Docker runs were not re-run (only `cargo test` on this host — the previous report's line numbers and its `inf`-parser claim were re-checked against current code where they differed); the semantic validity of stored ring-buffer doubles, which the reader never parses by design; parent-directory fsync after rename, a documented deliberate limit (`docs/update-integrity.md:43-55`).
