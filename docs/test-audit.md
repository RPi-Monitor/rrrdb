# Test audit — P61 (Jalon 6)

**Scope:** the whole test suite of the crate, at both levels, as requested for P61:

- **unit tests**: the `#[cfg(test)]` modules of the 10 `src/` modules — 249 tests;
- **integration tests**: the 16 files of `tests/integration/` — 134 tests (~4 900 lines).

The audit is **read-only**: no source or test file was modified. The only file created
is this report.

**Method:** full read of every test (all 10 `src/` modules end to end, all 16
integration files end to end), then two mechanical cross-checks:

1. a brace-depth scan flagging any `#[test]` function containing no `assert!` call
   (directly or via a local helper such as `check_file` / `assert_fetch_eq`);
2. a cross-reference with the last mutation campaign (`reports/mutation/mutants.out/`,
   cargo-mutants 27.1.0, see ADR-021) to judge *significance*: a test suite that kills
   mutants in every module is demonstrably not decorative.

Significance criterion (STRATEGIE_TESTS.md §4.A): every test must assert a precise
result or a precise error, not merely "does not panic". Redundancy criterion: no test
should exercise the same code path with the same assertions as another test, at the
same level or across levels.

## Executive summary

The suite is **significant and well-disciplined**: the assert-less scan finds **zero**
tests without assertions (the three P51 scenario tests delegate to `check_file`,
which asserts acceptance, every metadata field and every ring element against the
oracle). The mutation campaign kills **577 of 638 mutants, distributed over all 10
modules** (format 151, pdp 115, update 104, rra 82, reader 30, api 29, time_seq 28,
unknown 19, lib 16, error 3); the 13 survivors are exactly the equivalents documented
in ADR-021, plus 3 timeouts and 45 unviable. Boundary discipline is systematic
(exact / ±1 around step boundaries, heartbeat limit, inclusive min/max, strict `>` on
xff and on the count check, truncation at *every* byte length, writer failure injected
at every byte boundary).

The audit finds **no weak or vacuous test**. It finds **redundancy of three kinds**,
none blocking: (1) helper code copy-pasted across seven integration files with drift;
(2) cross-level duplication — several integration files re-test, through the public
API, error paths that the `src/lib.rs` unit tests already exercise with real temporary
directories; (3) historical layering — the differential tests of P42/P44/P45 are
subsumed by the systematic P50 suite. Eight findings are detailed below with arguments
and proposals; **no change was applied** (this step is an audit, improvements are
proposals for a later decision).

## Part 1 — Unit tests (249 tests, 10 modules)

### What is done well

- **One rule per test, precise assertions.** Validation tests target one invariant
  each (empty/long/charset DS name, heartbeat > 0, NaN bounds, min < max, xff ∈ [0,1),
  pdp_per_cdp/rows > 0, duplicate names, overflow, MAX_FILE_SIZE boundary on both
  sides). Numeric tests assert exact `f64` values computed by hand from the oracle
  formulas (e.g. `pdp_temp = 420 / (10 - 5 - 0) = 84`), not approximations.
- **Mutation-aware tests.** Several tests carry comments naming the mutant they kill
  (e.g. `derive_at_heartbeat_limit_is_known` kills `mrhb < interval` → `<=`;
  `from_bytes_count_check_boundary_is_exact_division_and_strict_inequality` guards the
  strict `>` of the count check). This is exactly the "assert a precise result" spirit
  of STRATEGIE_TESTS.md §4.A.
- **Boundary tables.** `strtod_prefix` is tested over 18 input forms (signs, exponents
  upper/lower case, trailing garbage, whitespace-only); `from_bytes_rejects_truncation_at_every_length`
  tries all 663 prefixes of a real file; `write_image_to_propagates_writer_errors_at_every_boundary`
  injects a failing writer at 6 byte limits.
- **32/64-bit handling.** 32-bit-only paths are `#[cfg(target_pointer_width = "32")]`
  *and* compensated on every host by explicit-size tests (`fits_ulong(v, 4)`,
  `encode_ulong(v, 4)`), so the 32-bit rules are verified even on x86_64 (ADR-013).
- **RAII temp dirs** (`TestDir` in `src/lib.rs`) — no artifact leaks even on panic.

### Per-module review

| Module | Tests | Kills | Verdict |
|---|---:|---:|---|
| `src/format.rs` | 56 | 151 | Round-trips, exact byte layouts, literal 64-bit offsets, overflow rejections, per-count inconsistency, writer-error injection. Excellent. |
| `src/pdp.rs` | 28 | 115 | `strtod_prefix` table, `compute_pdp_new` per type/bounds/heartbeat, `process_pdp_st` pre/post split, `simple_update`. Exact values. |
| `src/update.rs` | 32 | 104 | `plan_update` per scenario, `apply_plan_to_bytes` patch correctness (incl. multi-DS offset guard), e2e through public `update()`, P46 phase injection. |
| `src/rra.rs` | 16 | 82 | `start_pdp_offset`/`rra_step_cnt`, every `update_cdp` branch (xff, NaN u_cnt, NaN pdp_temp, MAX/MIN/LAST, carry-over), bulk values. |
| `src/reader.rs` | 27 | 30 | Field-by-field acceptance, every corruption class, truncation at every length, non-UTF-8 in all four string fields, `resolve_time` e2e. |
| `src/api.rs` | 24 | 29 | Every validation rule + both sides of the MAX_FILE_SIZE boundary + overflow. |
| `src/time_seq.rs` | 20 | 28 | Accept/reject, step boundaries exact/±1, pre/post split, large jump, native range per width, elapsed overflow, zero step, `Now`. |
| `src/unknown.rs` | 30 | 19 | Exhaustive decision table, precedence rules, propagation sequences, and a `classify_pdp` ≡ `compute_pdp_new` consistency property. |
| `src/lib.rs` | 25 | 16 | Skeleton magic/size, `create` happy path + every error path with real dirs, P34 injection. |
| `src/error.rs` | 3 | 3 | `Display` per variant, `source()` chaining. Minimal and sufficient. |

### Findings — unit level

- **F6 (minor duplicates inside/across unit modules):**
  - `api.rs::archive_data_size_must_not_overflow` (second half: `rows = max_rows` → ok)
    is identical to `api.rs::create_spec_accepts_total_size_just_below_max_file_size`.
  - `format.rs::fits_helpers_match_the_requested_native_size` duplicates
    `api.rs::native_long_and_time_t_range_helpers_are_size_checked` assertion for
    assertion.
  - `lib.rs::skeleton_file_has_expected_size` is subsumed by
    `lib.rs::skeleton_file_size_matches_skeleton_len_for_several_row_counts`
    (which includes `row_cnt = 10`).
  - The heartbeat-limit boundary (`interval == heartbeat` → known) is asserted at three
    layers (`pdp.rs::derive_at_heartbeat_limit_is_known`,
    `pdp.rs::process_pdp_st_at_heartbeat_limit_is_known`,
    `unknown.rs::classify_heartbeat_at_limit_is_known`). Defensible as layered coverage
    of three different functions; noted, not a defect.
- **F7 (weak-ish assertions, low priority):** several `api.rs` validation tests assert
  only `is_err()` without matching the error variant (`ds_name_must_be_non_empty_and_short_enough`,
  `ds_heartbeat_must_be_positive`, `rra_xff_must_be_in_zero_one`, `rra_counts_must_be_positive`),
  while sibling tests do match variants (`DuplicateDataSource`, "exceeds the maximum",
  "overflows"). Proposal: match the variant wherever the variant is part of the public
  contract. Not applied.

## Part 2 — Integration tests (134 tests, 16 files)

### What is done well

- **Real oracle comparisons, normalized explicitly.** P50 compares `rrdtool info`
  (normalized: `filename` and `cur_row` stripped — accepted differences ADR-014/ADR-005)
  and `rrdtool fetch` at *each RRA's own resolution*, with NaN equality + epsilon and
  locale normalization (decimal comma). This follows STRATEGIE_TESTS.md §4.C: varying
  outputs are normalized explicitly, never silently ignored.
- **The target reader is exercised for real.** P51 runs the vendored `javascriptrrd`
  under Node over crate-produced files and compares every ring element, by timestamp,
  with `rrdtool fetch` on the same file — the compatibility proof required by P51.
- **Integrity guarantees are tested end-to-end.** P46 verifies byte-identical file
  after rejected/failed updates, no temp leak, recovery, a real read-only-directory
  failure, a root-proof ENAMETOOLONG injection, and rejection parity with the oracle.
- **Error paths leave no trace.** P34/P45/P46 assert the directory holds exactly the
  target file after failures (no temp leak), and that the file is still a valid RRD
  readable by `rrdtool`.
- **cfg-gating is honest.** Oracle/Node tests are skipped on the i686 measurement
  proxy (`not(all(target_pointer_width = "32", target_arch = "x86"))`) with the
  rationale in a comment (ADR-007).

### Per-file review

| File | Tests | Verdict |
|---|---:|---|
| `common.rs` | — | Only `TempDir` is shared; see F1. |
| `smoke.rs` | 1 | Constants contract. Fine. |
| `p02_format_skeleton.rs` | 1 | Oracle acceptance of the skeleton. Unique value. |
| `p12_fixtures.rs` | 2 | Meta-tests guarding the oracle corpus (manifest + non-empty fixtures). Significant for reproducibility (STRATEGIE_TESTS §4.C), not for the crate itself. |
| `p31_write_minimal.rs` | 2 | Skeleton metadata vs oracle `info`/`dump`; truncated file rejected by oracle. Unique. |
| `p32_create_minimal.rs` | 5 | Oracle `info`/`dump` on `create`; `Now`; missing dir / existing file / invalid spec — the last three duplicate `src/lib.rs` unit tests (F2). |
| `p33_create_profiles.rs` | 6 | Full RPi-Monitor profile vs oracle, per-RRA row counts in `dump`, DERIVE profile, no temp leak. The size test uses a loose bound (F8). |
| `p34_create_security.rs` | 10 | Error paths with real FS — largely duplicates of `src/lib.rs` unit tests (F2); adds the temp-name leak check and a non-empty-dir rename failure. |
| `p40_read_validate.rs` | 7 | Field-by-field open validation; truncation test duplicates the `reader.rs` unit one (adds the on-disk variant). Otherwise unique. |
| `p41_time_validation.rs` | 11 | 8 pure-function tests duplicate `time_seq.rs` unit tests nearly 1:1 (F3); the 3 `RrdState::resolve_time` tests add real-file wiring. |
| `p42_pdp.rs` | 14 | 4 `compute_pdp_new` + 3 `process_pdp_st`/`simple_update` via public API (partial dup of `pdp.rs` units); 2 e2e; 5 differential — subsumed by P50 (F4). |
| `p43_unknown.rs` | 11 | `classify_pdp` via public API (partial dup of `unknown.rs`); e2e U propagation; 3 differential incl. the key "U is NaN, never 0" guard. |
| `p44_rra_update.rs` | 19 | 8 pure-function tests duplicate `rra.rs` unit tests (F3); 5 e2e ring tests (some duplicated in P45/`update.rs`, F5); 6 differential — subsumed by P50 (F4). |
| `p45_update_e2e.rs` | 21 | 6 e2e + 5 error tests duplicate `update.rs` unit e2e tests (F5); 10 differential — almost entirely subsumed by P50 (F4). |
| `p46_update_integrity.rs` | 7 | Recovery, real FS failures, stale temp, oracle parity. Unique and significant. |
| `p50_differential.rs` | 14 | The systematic differential suite (ADR-020): profiles, first updates, multi-DS, unknown, heartbeat/min/max/boundaries, non-aligned base (JKammler split), multi-RRA rotation + jump, full profile at each resolution, invalid input parity, existing-file parity. Core value. |
| `p51_javascriptrrd.rs` | 3 | Full read path of the target reader vs oracle, per ring row. Unique and significant. |

### Findings — integration level

- **F1 — helper duplication with drift.** `rrdtool()`, `normalize_fetch()`,
  `parse_fetch()`, `assert_approx_eq()`, `temp_dir()`, and the spec builders are
  copy-pasted, near-identically, in `p42`, `p43`, `p44`, `p45`, `p46`; `p50` and `p51`
  carry evolved copies (multi-DS `parse_fetch`, `normalize_info`, `create_both`,
  `check_file`). `common.rs` exports only `TempDir`. Risk: the copies drift (they
  already have — only P50/P51 handle multi-DS fetch rows). *Proposal:* move the shared
  helpers into `common.rs` and let P50/P51 keep only their scenario-specific parts.
  Not applied.
- **F2 — cross-level duplication of `create` error paths.** The `src/lib.rs` unit tests
  already call the public `create()` with real RAII temp dirs and assert the same
  outcomes (missing dir, existing file, overwrite, invalid spec, overflow, rename
  failure, read-only dir, MAX_FILE_SIZE). `p32` and `p34` re-test these through the
  public API. The unique value of the integration copies is the oracle `info`/`dump`
  comparison (P32/P33) and the temp-*name* leak check (`assert_no_temp_leak`). The pure
  error-path copies add little. *Proposal:* keep the oracle-comparison tests, trim or
  explicitly mark the duplicated error-path tests as public-API-surface tests. Not applied.
- **F3 — pure-function tests duplicated across levels.** P41's 8 `resolve_update_time`
  tests mirror `time_seq.rs` unit tests with the same inputs; P44's 8 tests mirror
  `rra.rs` unit tests; P42's `compute_pdp_new` tests mirror `pdp.rs` unit tests. The
  functions are `pub`, so the integration copies only re-exercise the public re-export.
  *Proposal:* keep the unit copies, keep only the wiring tests (real file via
  `RrdState::open`) at integration level. Not applied.
- **F4 — differential layering.** P42 (5), P44 (6) and P45 (10) each carry differential
  scenarios that P50's systematic 14-scenario suite subsumes (same shapes: sequences,
  unknown, heartbeat, min/max, time jump, wraparound, multi-RRA, non-aligned). They are
  the step-level deliverables of P42–P45 and still pass, but they are redundant with
  P50 today. *Proposal:* either trim them or document them as per-step regression
  tests. Not applied.
- **F5 — e2e scenarios triplicated.** The ring-wraparound scenario exists three times
  (`update.rs::plan_update_ring_wraps_around`, `p44::e2e_ring_wraparound`,
  `p45::e2e_ring_wraparound` — same 5-updates-into-ring-of-3, same expected rows);
  the time-jump scenario three times (`update.rs`, `p44`, `p45`); the pdp_cnt=3
  consolidation three times; the multi-DS/multi-RRA scenario three times. The unit
  versions already run against real files. *Proposal:* keep one e2e copy per scenario
  (integration level, since it is the public contract), drop the unit e2e duplicates or
  vice versa. Not applied.
- **F8 — one loose assertion.** `p33::create_rpi_monitor_profile_file_size_matches_layout`
  asserts only `data_bytes < len < data_bytes + 1 MiB` because `compute_layout` is
  crate-private. But `RrdState::open` exposes `layout.total_len` publicly, and
  `p40::open_validates_a_file_created_by_create` already asserts the exact equality
  `file_len == st.layout.total_len`. *Proposal:* assert the exact size in P33 too via
  `RrdState::open`. Not applied.

## Coverage of the STRATEGIE_TESTS.md §4 families

| Family | Status |
|---|---|
| A. Unit tests per rule | Covered (Part 1). |
| B. Integration with real files | Covered (P32–P46). |
| C. Differential vs RRDtool | Covered systematically (P50) + reader proof (P51). |
| D. Property tests | Only one consistency property today (`unknown.rs::classify_matches_compute_pdp_new_nan`). P70 (Jalon 7) is the planned step — not a gap of this audit. |
| E. Error / fault injection | Covered (P34, P46, unit `FailingWriter`/`InjectSink`). |
| F. Fuzzing | P71 (Jalon 7), not yet due. |

## Verification (baseline of the audited suite)

- `cargo test` → **249 unit tests passed**, **134 integration tests passed**, 0 failed
  (doc-tests: 0).
- `cargo fmt --check` → clean.
- `cargo clippy --all-targets -- -D warnings` → clean.
- Mutation campaign (last run, `reports/mutation/mutants.out/`, ADR-021): 638 mutants,
  577 killed, 13 survivors (all documented as equivalents in ADR-021), 3 caught by
  timeout, 45 unviable. Kills per module: format 151, pdp 115, update 104, rra 82,
  reader 30, api 29, time_seq 28, unknown 19, lib 16, error 3.
- Assert-less scan (brace-depth, all `#[test]` in `src/` and `tests/integration/`):
  zero tests without assertions.

## Limits

- The audit is read-only: the proposals above (F1–F8) are **not applied**; applying
  them is a separate decision and step.
- The mutation numbers are those of the last campaign (P50, ADR-021); no new campaign
  was run for this audit, and no code changed, so the numbers are unchanged.
- "Redundant" here means "same code path, same assertions, same level or across
  levels". Tests that look similar but assert different boundaries (e.g. the three
  heartbeat-limit tests at three layers) were deliberately not flagged as redundant.
