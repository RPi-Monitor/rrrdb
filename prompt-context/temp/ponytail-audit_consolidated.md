# Ponytail audit — consolidated

One file that merges the four ponytail-style reports in `prompt-context/temp/`. Duplicate findings are merged; the original numbering is kept in the “Sources” line of each finding and in the map at the end. No code was changed.

Sources:

- **B** — `big_pickle-ponytail-audit-20261212.md` (5 findings)
- **D** — `deepseek_v4.1_flash_free_effort_max_ponytail-audit-20261212.md` (20 findings)
- **M** — `mistral_large_4-pineytail-audit-20261211.md` (10 findings)
- **Mu** — `muse_ember_1.1_free-ponytail-audit-2026-12-11.md` (20 findings)

What this repo does: A zero-dependency Rust library that creates and updates RRD time-series files (format `0003`, `GAUGE`/`DERIVE` only) readable by `rrdtool` and the `javascriptrrd` reader. Entry points are `create`, `update`, and `RrdState::open`. There is no server, CLI, login, or network code in `src/`.

Load assumed: One local writer process per file on a Pi-class Linux machine (arm64/armhf/x86_64), updating every few seconds, with RPi-Monitor profiles around 70 KiB. The API allows files up to 1 GiB, and the reader can be handed malformed or crafted files. `cargo test` is reported green in every report that ran it (390/390, 24 s on x86_64).

## Must fix

1. **Reader accepts extreme `pdp_step` and `last_up`, then update panics or writes garbage** (`src/reader.rs:140-142`, `src/time_seq.rs:127-136`, `src/api.rs:272-280`)
   - **What this is:** The reader rejects only `pdp_step == 0`; `create` also rejects a step above `i64::MAX`. `last_up` is accepted at the extremes of `i64`.
   - **Problem:** `rrdtool create --step 18446744073709551615` succeeds. The crate reads that file and `update` returns `Ok` while treating the step as `-1`, so the step and ring math are wrong. A crafted `last_up = i64::MIN` makes `update`/`RrdState::resolve_time` panic at `time_seq.rs:131` (“attempt to subtract with overflow”); a huge step can also panic at line 128. Both were reproduced.
   - **Fix:** In `RrdState::from_bytes`, reject `pdp_step > i64::MAX` (mirror `api.rs:275`) and reject negative `last_up` (or normalize with checked arithmetic and Euclidean modulo). Add regression tests from an oracle file with `--step u64::MAX` and a crafted `last_up`.
   - **If we skip it:** A legal-looking rrdtool file or a hostile file can crash the monitoring process or silently write wrong data.
   - **Sources:** D1, Mu1.

2. **The whole file is read before any size check** (`src/reader.rs:121-126`, `src/update.rs:407-414`, `src/api.rs:20`)
   - **What this is:** `RrdState::open` and `update` call `std::fs::read` before any size guard. `MAX_FILE_SIZE` (1 GiB) is enforced only inside `create`; `update` also rewrites the whole image with no cap.
   - **Problem:** A 20 GiB sparse file, a 4 GiB corrupt file on a small Pi, `/dev/zero`, or a FIFO is read without limit — out-of-memory abort or hang — before the layout check can reject it. `fs::read` on a FIFO blocks. The per-update cost of whole-file rewriting is covered in finding 8.
   - **Fix:** Stat the file first and reject sizes over `MAX_FILE_SIZE` and non-regular files with a structured error, in both `open` and `update`. Read through `Read::take(MAX_FILE_SIZE + 1)` so growing or special files are also bounded. Add tests for a sparse oversized file and a FIFO.
   - **If we skip it:** One stray file can kill the monitoring process instead of returning `CorruptFile`.
   - **Sources:** B1, D6, M4, Mu3.

3. **DERIVE value handling diverges from rrdtool: signs, infinity, and truncation** (`src/pdp.rs:42-47`, `src/pdp.rs:59-77`, `src/pdp.rs:89-92`, `src/unknown.rs:89-103`)
   - **What this is:** `strtod_prefix` returns NaN for any leading `-` in `last_ds`. rrdtool’s `rrd_diff` allows two same-sign integers and rejects only mixed signs. The last value is stored as text truncated to 29 chars and parsed back for the next difference; `decide_pdp` rejects NaN rates but lets infinite rates through.
   - **Problem:** Verified against rrdtool 1.11.0: `-42` then `-10` gives 3.2 in rrdtool but NaN in the crate; `42` then `-10` gives NaN in rrdtool but -5.2 in the crate. Submitting `1e30` twice gives a bogus non-zero diff instead of 0 (reported as 9.9e28 in D and 9.9e29 in Mu) because the baseline is truncated and parsed back wrong. Submitting `±∞` is accepted, writes infinity into the ring, and breaks the DERIVE chain; rrdtool rejects `inf`/`nan` for DERIVE. The parser also drops fractional digits, while rrdtool accepts only simple signed integers for DERIVE.
   - **Fix:** Parse the sign of both values; return NaN when signs differ; compute the signed difference when both are negative; reject non-integer DERIVE readings. Reject non-finite DERIVE submissions and treat a non-finite rate as unknown (one line beside the NaN arm). Handle exponent form or reject plain forms over 29 chars until the oracle is probed end to end.
   - **If we skip it:** Valid DERIVE series with negative or mixed-sign readings are silently wrong, and one odd value poisons every later DERIVE point in that file.
   - **Sources:** D2, Mu7.

4. **Atomic rename drops file mode, owner, symlinks, and hard links** (`src/atomic.rs:38-42`, `src/atomic.rs:80`, `src/update.rs:407-413`)
   - **What this is:** Every write creates a fresh temp file with default permissions and renames it over the target. The old inode’s metadata and link relationships are discarded.
   - **Problem:** Verified: a `0600` file becomes `0644` after one update; a `0444` file becomes writable; a symlink is replaced by a regular file and the real target stays stale; two hard links diverge permanently. Owner, ACLs, and xattrs are also lost, and the temp file is world-readable under umask 022 while it is being written.
   - **Fix:** For `update` and `create(overwrite=true)`, stat the existing target (follow symlinks via `canonicalize`), create the temp with mode `0600`, copy the target’s permissions before rename, and document that hard links cannot survive a rename. At minimum, preserve mode and resolve symlinks.
   - **If we skip it:** Permissions quietly widen, and users updating a symlink write to the wrong file without any error.
   - **Sources:** D3, M6, M7, Mu8.

5. **`create(overwrite=false)` has a check-then-use race, and it builds the full image first** (`src/lib.rs:247-277`, `src/lib.rs:248-251`, `src/atomic.rs:80`)
   - **What this is:** The code checks `path.exists()`, then validates, draws rows, builds the full file image, writes a temp file, and renames it over the path anyway.
   - **Problem:** Two creators can both pass the existence check before either rename; the second rename silently replaces the first file, despite the documented `FileExists` guarantee. The race window includes the whole temp write, so it is large for big files. Separately, a near-limit spec on an already-existing path allocates and formats the image before failing with `FileExists`.
   - **Fix:** When `overwrite=false`, publish the finished temp with `std::fs::hard_link(temp, path)` (which fails atomically if the target exists) and then remove the temp. Use rename only for `overwrite=true`. Also check `path.exists()` before building the image. Add a racing test.
   - **If we skip it:** Concurrent boot scripts can silently destroy one writer’s file, exactly when two starters race.
   - **Sources:** B5, D4, M2, Mu4.

6. **License files disagree** (`Cargo.toml:6`, `LICENSE:1-2`)
   - **What this is:** The manifest says `MIT`; the `LICENSE` file is GPL-3.
   - **Problem:** Users and publishers cannot tell which terms apply. This is a release blocker, and the vendored `javascriptrrd` files have their own MIT notice.
   - **Fix:** Pick one license with the author, then make `Cargo.toml`, `LICENSE`, the README, and any vendored notices agree. If GPL-3 is intended, check that the whole crate is compatible.
   - **If we skip it:** The crate may be published under the wrong terms.
   - **Sources:** D5, Mu2.

## Should fix

7. **`write_skeleton` is a public writer that produces unreadable files, non-atomically** (`src/lib.rs:53-172`, `src/lib.rs:115-162`)
   - **What this is:** A `#[doc(hidden)] pub` legacy API with stringly typed fields, no spec validation, and a direct `create_new` write instead of the atomic helper.
   - **Problem:** Verified: `step=0`, `xff=9.9`, `pdp_cnt=0`, and `ds_type="FOO"` all return `Ok`, but the crate’s own reader rejects every resulting file. A write error after `create_new` leaves a partial or 0-byte file, and a huge `row_cnt` can fail mid-write and block retries with `AlreadyExists`. It is used only by tests (`tests/integration/p02_format_skeleton.rs`, `p31_write_minimal.rs`, `src/reader.rs:787`).
   - **Fix:** Delete `SkeletonSpec`, `write_skeleton`, and `skeleton_len`; move the few test uses to `create_with_cur_row`. If the API must stay, route it through the validated `create`/`create_inner` path and the atomic helper.
   - **If we skip it:** Callers can produce files no reader accepts, and the public surface carries a test-only prototype.
   - **Sources:** B4, D8, M3, Mu5.

8. **Update memory and I/O grow with the whole file, plus one `RingWrite` per cell; `create` writes one double at a time** (`src/update.rs:32-43`, `src/update.rs:104-116`, `src/update.rs:407-413`, `src/format.rs:1069-1078`)
   - **What this is:** Each update reads the whole file, builds a `RingWrite` entry for every data cell to be written, patches, then writes and fsyncs the whole image. `create` loops over every ring cell and calls `write_bytes` with 8 bytes.
   - **Problem:** A long offline gap on an 80 MiB file (10 DS × 1M rows) can allocate about 320 MiB for `RingWrite` entries alone; at the 1 GiB API cap it is about 4 GiB. Every sample also rewrites and fsyncs the whole file: at 70 KiB and 6 updates/min that is roughly 620 MB of writes per day, and at 1 GiB it is 1 GiB per sample. `create` of a 1 GiB file means about 134 million tiny write calls. Whole-file rewrite is the documented atomicity trade-off, but the 1 GiB cap does not reflect it.
   - **Fix:** Store per-archive write ranges `{start_row, count, primary, secondary}` instead of per-cell entries; write the create data section from a repeated NaN chunk (for example 8 KiB); document or lower `MAX_FILE_SIZE` for whole-file updates. Defer in-place patching to P73 measurements.
   - **If we skip it:** A large legal file or a long outage can OOM or crawl exactly when the device recovers, and SD-card wear is higher than expected.
   - **Sources:** D7, D18, Mu6, Mu10.

9. **Concurrent `update` calls silently lose samples, and the API docs hide the single-writer rule** (`src/update.rs:393-414`, `docs/update-integrity.md:57-62`)
   - **What this is:** `update` reads, plans, then renames, with no lock. `docs/update-integrity.md` documents last-rename-wins, but the rustdoc on `update()` never states that callers must serialize writers.
   - **Problem:** Writer A plans at t=1010, writer B writes t=1020 first, then A renames its stale plan over B. Both return `Ok`; B’s sample is lost with no error. The p72 concurrency test asserts only that the file stays valid.
   - **Fix:** Add one paragraph to the `update` rustdoc: callers must serialize writers per file. Add a sidecar lockfile only if multi-process writes become a real requirement (locking the `.rrd` inode does not survive rename).
   - **If we skip it:** Users who read only the API docs will race and lose samples silently.
   - **Sources:** D12, M1, Mu9. (M1 calls this a must-fix; the race itself is a documented V1 decision, so the smallest complete fix is the doc paragraph.)

10. **No CI, and the manual test environment is unpinned** (`.github/` contains only `.gitkeep`, `run-tests.sh:86-89`, `tests/docker/Dockerfile`)
    - **What this is:** Nothing runs fmt, clippy, or tests automatically. The manual runner is the only gate. The Docker image floats `debian:bookworm` and installs Rust `stable` via `curl | sh` as root, while `rust-toolchain.toml` pins 1.97.1.
    - **Problem:** A fresh test run without `rrdtool` or `node` panics; armhf-only regressions are found by hand, if at all; the environment can drift. P81 plans CI, but it is not present today.
    - **Fix:** Add one GitHub Actions workflow calling the existing scripts (fmt, clippy, test; install `rrdtool`/`node`; keep the i686 exclusions). Pin the Docker base and toolchain to the repository’s pinned versions instead of floating `stable`.
    - **If we skip it:** The strong test suite exists but does not protect the branch.
    - **Sources:** D9, M9, Mu13.

11. **Oracle fixtures are only checked for existence; the smoke test duplicates a unit test** (`tests/integration/p12_fixtures.rs:19-42`, `tests/integration/smoke.rs:4-28`, `tests/fixtures/cases/*`)
    - **What this is:** p12 checks that each `.info.txt` has a non-empty `.dump.xml`/`.fetch.txt` and that `MANIFEST.md` contains two strings. No test reads the fixture content. `smoke.rs` repeats the spec validation already covered in `src/api.rs`.
    - **Problem:** There are 20 committed fixture files (666 lines) plus `generate.sh`; break the reader completely and p12 stays green. The suite claims oracle-fixture coverage it does not have, and the smoke file is redundant.
    - **Fix:** Either add a real test that parses a case and compares it to `.info.txt`/`.fetch.txt`, or delete `cases/`, `generate.sh`, `MANIFEST.md`, p12, and `smoke.rs`. Keep the `javascriptrrd` fixtures used by p51.
    - **If we skip it:** False confidence and maintenance burden from reference data that never runs.
    - **Sources:** D10, Mu11.

12. **The fuzz harness is hard to run and the reader fuzzer is blind to time resolution** (`tests/fuzz/README.md:22-28`, `tests/fuzz/fuzz_targets/fuzz_reader.rs:16-19`)
    - **What this is:** The README says `cd tests/fuzz` then `cargo fuzz run ...`; cargo-fuzz then looks for `tests/fuzz/fuzz/Cargo.toml` and fails (verified: “could not read … /workspace/rrrdb/fuzz/Cargo.toml”). `fuzz_reader` only calls `RrdState::from_bytes`; only `fuzz_update` reaches `update`.
    - **Problem:** The documented commands do not run, no script or CI runs fuzzing, and the reader target cannot find parser→time-resolution panics such as finding 1. Corpus and artifacts are gitignored and empty.
    - **Fix:** Change the README to a working invocation from the repository root using `--fuzz-dir tests/fuzz` (verify the exact syntax). Add `resolve_time` to `fuzz_reader`; add the step/negative case to p71; document the campaign as manual or wire a short job.
    - **If we skip it:** The tool meant to catch parser panics stays undiscoverable and misses a known panic class.
    - **Sources:** D11, Mu12.

13. **Internal invariant failures are reported as caller input errors** (`src/update.rs:272-287`, `src/update.rs:318-381`)
    - **What this is:** When patching the file image, encoding failures are turned into `Error::InvalidSpec`; `poke_ulong`/`poke_time_t` do the same.
    - **Problem:** These failures come from internal state or encoding, not from the `update` values the caller passed. Example: a bad internal `last_ds` encoding path would be reported as “invalid specification”, which conflicts with the split already made in ADR-027 (`InvalidSpec` vs `InternalInvariant`, `src/error.rs:10-43`). Callers debug their input instead of a crate bug.
    - **Fix:** Return `Error::InternalInvariant` (or `Error::Io` where it is truly an I/O/encoding write issue) for these internal patch/encode failures.
    - **If we skip it:** Callers get the wrong error kind and may chase a crate bug as if it were their own input.
    - **Sources:** B3, plus Mu’s smaller-items list.

## Nice to have

14. **Temp-file naming rejects valid paths and cleanup can delete a foreign file** (`src/atomic.rs:47-58`, `src/atomic.rs:76-86`)
    - **What this is:** The temp name embeds the target filename via `to_str()`, and cleanup runs on every error, including `open_tmp` failing because the temp already exists.
    - **Problem:** Verified: a valid non-UTF-8 filename returns `InvalidSpec`; a 240-character name fails with `ENAMETOOLONG` even though the target is valid (the long-name limit is partly documented and cleanly tested in p46). If a stale or planted file occupies the predictable `.{name}.rrrdb-tmp-{pid}-0` slot, the call fails and then deletes a file it did not create.
    - **Fix:** Build the temp name from `OsString` raw bytes with a short fixed prefix and a random suffix; retry on `EEXIST`; remove the temp only when this call created it. Add tests for non-UTF-8 and long names.
    - **If we skip it:** Some legal paths are unusable, and cleanup can delete foreign files.
    - **Sources:** B2, D13, Mu18.

15. **Reader and writer disagree on valid DS names and `last_up_usec`** (`src/reader.rs:215-225`, `src/reader.rs:272-294`, `src/api.rs:141-162`)
    - **What this is:** `create` requires DS names of 1–19 bytes in `[A-Za-z0-9_-]`; the reader checks only UTF-8 and duplicates. `create` always writes `last_up_usec=0`; the reader copies any `u64` value.
    - **Problem:** A crafted file can expose empty names, 20-byte names with no NUL, spaces, slashes, or newlines. A C-style consumer that expects a NUL can read into the next field; newlines also make error messages confusing. `last_up_usec = u64::MAX` leaks bogus state.
    - **Fix:** Reuse the `api.rs` name checks in `RrdState::from_bytes` and report `CorruptFile`. Reject `last_up_usec >= 1_000_000`.
    - **If we skip it:** The same validity rule is enforced in one direction only, and bogus public state reaches downstream consumers.
    - **Sources:** D14, Mu16.

16. **Crafted prep counters can divide by zero and write infinity** (`src/reader.rs:272-287`, `src/pdp.rs:135-149`)
    - **What this is:** The reader copies `pdp_prep`/`cdp_prep` scratch counters verbatim, even values far above any legal bound or above 2^53 where the `f64` conversion loses precision. `process_pdp_st` divides by `elapsed*step - unkn - pre_unknown` without checking the denominator.
    - **Problem:** Verified: patch a file to `unknown_sec=5`, `PDP_val=42`, step 10, then update at 15 with an out-of-bounds value; the denominator is zero and the ring receives `inf`. A crafted cdp counter ≥ `pdp_cnt` forces the next known CDP to NaN, silently discarding known data. The existing denominator-zero test uses a zero carry, not a non-zero one.
    - **Fix:** Validate scratch counters against legal bounds when reading (check oracle-produced files first), or guard with `if denominator <= 0.0 { NaN }`. Add a regression test with a non-zero carry.
    - **If we skip it:** Corrupt or foreign prep state silently falsifies the next update instead of being rejected.
    - **Sources:** D15, Mu15.

17. **Pre-epoch timestamps inflate intervals** (`src/time_seq.rs:124-136`)
    - **What this is:** The step alignment uses truncated `%` like C. For negative times, `pre_int` can exceed the elapsed time and `post_int` can go negative. For example, `last_up=-15`, update at `-5`, step 10 gives `pre_int=15` for 10 seconds elapsed.
    - **Problem:** A crafted file with a negative `last_up` gets inflated values (1.5× in the example); the negative carry is silently masked when written as an unsigned count. Negative `start` at `create` is a deliberate, tested oracle-matching policy; this is about negative `last_up` read from a file.
    - **Fix:** Reject negative `last_up`/`at` in `resolve_update_time` (cheapest), or use Euclidean modulo with signed counters.
    - **If we skip it:** Hand-crafted pre-1970 files get quietly wrong values instead of a structured error.
    - **Sources:** D19, Mu17.

18. **`--skip-docker` still runs the full report campaign** (`run-tests.sh:4-6`, `run-tests.sh:89`)
    - **What this is:** The “fast” local-only flag still runs `./scripts/generate-reports.sh` (two coverage runs plus the 594-mutant campaign, about 10 minutes).
    - **Problem:** The quick check costs as much as the full gate, so it is run less often. Lines 93–101 also reassign `CACHED` redundantly.
    - **Fix:** Add a `--skip-reports` flag (or make reports opt-in with `--skip-docker`) and remove the redundant `CACHED` branch.
    - **If we skip it:** Slower feedback and fewer checks.
    - **Sources:** D16, Mu19.

19. **Test helpers are still copied per file and leak directories on panic** (`src/lib.rs:450-474`, `src/update.rs:424-430`, `src/atomic.rs:178-185`, `tests/integration/p70_properties.rs:27`, `tests/integration/p71_fuzz.rs:31`)
    - **What this is:** The shared `common.rs` covers integration tests, but the unit tests have their own temp-dir helpers, p70/p71 each define an `Rng`, and several files re-implement oracle runners or spec builders. `update.rs`/`atomic.rs` use plain paths with about 21 manual cleanups.
    - **Problem:** A panicking test (common during mutation campaigns) leaks its `target/tmp` directory forever, and a helper fix lands in one copy and misses others. Other near-copies: `FailingWriter` (`src/lib.rs:907` vs `src/format.rs:1830`), `poke_ulong` (`src/update.rs:272` vs `src/reader.rs:397`), `build_parts` (`src/reader.rs:333` vs `src/format.rs:1695`), `minimal_spec` (`src/lib.rs:548` vs `src/update.rs:432`).
    - **Fix:** Move the RAII temp dir into `atomic::testkit`, and move `Rng`/`mutate`/oracle runners/spec builders into `tests/integration/common.rs`. Delete the copies and manual cleanups (about 140–150 lines net).
    - **If we skip it:** Slow disk creep and divergent test infrastructure.
    - **Sources:** D17, M8, Mu14.

20. **`heartbeat` escapes the native-range check on 32-bit** (`src/api.rs:163-168`, `src/format.rs:299-307`)
    - **What this is:** `DataSourceSpec::validate` checks `heartbeat > 0` only; `step`, `pdp_per_cdp`, and `rows` also get `fits_ulong`.
    - **Problem:** On 32-bit targets, `heartbeat = 2^32` passes validation, then fails during the write as `Io(InvalidInput)` after the temp file was created, instead of `InvalidSpec` up front. Cleanup still works, so there is no corruption.
    - **Fix:** Add `fits_ulong(self.heartbeat, ULONG_SIZE)` to `DataSourceSpec::validate`, plus the 32-bit test beside the existing range tests.
    - **If we skip it:** 32-bit callers get a confusing late I/O error for a plain validation problem.
    - **Sources:** D20, Mu20.

21. **No parent-directory fsync after rename** (`src/atomic.rs:76-88`) — **documented deliberate limit**
    - **What this is:** The temp file is fsync’d, then renamed, but the directory entry is never fsync’d.
    - **Problem:** Power loss right after a successful return can lose the rename (the update appears not applied). The file is never partial. This is already documented in `update.rs:402-406` and `docs/update-integrity.md`.
    - **Fix:** `File::open(dir)?.sync_all()` after rename.
    - **If we skip it:** On power loss an update may be silently absent after reboot; data is never corrupted.
    - **Sources:** M5.

22. **32-bit-only test branches never run on the 64-bit host** (`src/update.rs:871-886`, `src/api.rs:609-648`, `src/format.rs:1099-1107`)
    - **What this is:** `#[cfg(target_pointer_width = "32")]` tests can never execute on x86_64/arm64.
    - **Problem:** They only run via the manual i686 Docker proxy; a regression there is invisible in normal `cargo test`.
    - **Fix:** None beyond wiring the i686 job into CI (finding 10), or keep as-is.
    - **If we skip it:** Acceptable today, but the safety net depends on a manually run script.
    - **Sources:** M10.

## Smaller items not ranked

Reported by at least one audit, but too small for a full finding:

- No doctest `Examples` on `create`/`update`, although `prompt-context/RULES.md` asks for one (verified: zero `Examples` sections). — Mu
- No `rust-version` floor in `Cargo.toml`, although newer std APIs are used (`div_ceil`, `is_some_and`). — Mu
- No `#![forbid(unsafe_code)]` in `src/lib.rs`. — Mu
- `poke_ulong`/`poke_time_t` report internal invariants as `InvalidSpec`; merged into finding 13. — Mu
- Duplicated mutant-triage blocks in the two report scripts, and a phantom `index.html` path printed by `run-mutants-i686.sh:95`. — Mu
- Per-call `Vec` allocation in `encode_ulong` (`src/format.rs:97-103`). — Mu
- Duplicate NaN→0 counter logic in `src/rra.rs:70-74` vs `unkn_of` at `src/rra.rs:174-180`. — Mu

## Duplicate map

| Consolidated | Original findings |
|---|---|
| 1 | D1, Mu1 |
| 2 | B1, D6, M4, Mu3 |
| 3 | D2, Mu7 |
| 4 | D3, M6, M7, Mu8 |
| 5 | B5, D4, M2, Mu4 |
| 6 | D5, Mu2 |
| 7 | B4, D8, M3, Mu5 |
| 8 | D7, D18, Mu6, Mu10 |
| 9 | D12, M1, Mu9 |
| 10 | D9, M9, Mu13 |
| 11 | D10, Mu11 |
| 12 | D11, Mu12 |
| 13 | B3 (+ Mu smaller items) |
| 14 | B2, D13, Mu18 |
| 15 | D14, Mu16 |
| 16 | D15, Mu15 |
| 17 | D19, Mu17 |
| 18 | D16, Mu19 |
| 19 | D17, M8, Mu14 |
| 20 | D20, Mu20 |
| 21 | M5 |
| 22 | M10 |

## Notes and disagreements between reports

- **Fixture count:** D says 20 fixture files and Mu says 21; the directory currently contains 20 files (6 cases × 3–4 files). The 666-line total is consistent.
- **`1e30` DERIVE result:** D reports `9.9e28`, Mu reports `9.9e29`. Both agree the result should be 0 and is wrong because of the 29-char `last_ds` truncation.
- **Ranking of metadata loss:** D ranks the rename metadata loss as must-fix; M ranks the permissions and symlink parts as nice-to-have. This consolidation keeps it as must-fix because a `0444` file becomes writable and a symlink update silently writes the wrong file.
- **Concurrent updates:** M calls the lost-update race a must-fix and proposes a lockfile; D and Mu treat the lack of locking as a documented V1 decision and find only the missing rustdoc. The consolidated finding keeps the documentation fix as the smallest complete change.
- **Parent-directory fsync:** M notes it, but the project documents it as a deliberate limit. It is kept for completeness, not counted as a defect.
- **Lean estimates:** B says −3 public items; M says about −270 lines; D says about −1,200 lines; Mu says −1,320 (or −480 if fixtures are kept and asserted). The estimates overlap and use different assumptions.

Verdict: The core format and layout engine is careful: checked `u64` math, zero `unsafe`, zero dependencies, 390 tests green, and real differential, fuzz, and portability work. The risks are at the API and file boundaries. Fix the reader/update panic and the DERIVE value handling first, then the atomic-replace metadata loss and the `create` race. The rest is hardening, documentation, and dead-weight removal.

Lean: roughly −1,200 to −1,400 lines and −0 dependencies possible. The main removable blocks are the legacy skeleton writer and its tests, the unused oracle fixtures plus `generate.sh`/`p12`/`smoke.rs`, and the copied test helpers. If the fixtures are kept and actually asserted instead of deleted, the estimate drops to about −360 to −480 lines. The root crate already has no dependencies.

Not checked: 32-bit/armhf/i686 execution (only x86_64 tests were run; the 32-bit notes are code-based), clippy/fmt/coverage/mutation/Docker runs, the bodies of p33–p51/p70/p71 beyond the paths cited, `scripts/` beyond their headers, `reports/` and `target/`, the vendored JavaScript line by line, and the semantic validity of stored ring doubles. Per repository rules `VIBE_CODDING_REX.md` was not read. No code was changed; reproduction programs ran under `/tmp/opencode`.
