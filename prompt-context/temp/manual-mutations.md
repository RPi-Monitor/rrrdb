# Manual mutation checklist — STRATEGIE_TESTS.md §5 run record (MU-1 / P64 action A13)

**Date:** 2026-12-05 (UTC)
**Toolchain:** Rust 1.97.1 (`rust-toolchain.toml`), `cargo test` = 383 tests
(249 unit + 134 integration), all green before and after the campaign.
**Scope:** the ten domain-oriented manual mutations listed in
`prompt-context/STRATEGIE_TESTS.md` §5, each applied **separately**, detected,
then reverted. **No persistent change under `src/`** — `git diff -- src/` was
verified empty after every mutation and at the end of the campaign.

## Why this checklist is manual and not automated

`cargo-mutants` (27.1.0, run by `scripts/generate-reports.sh`) already mutates
expressions automatically — operator flips such as `>` ↔ `>=` on *every* site,
condition inversions, call removals — and reports a global score (currently
580/580 eligible non-equivalent mutants killed). That score does **not**
replace the §5 checklist, for four reasons:

1. **Granularity.** The §5 items are *semantic rules applied to a chosen
   site*, not single-token flips: "replace unknown by zero in the PDP
   classification", "forget to rotate the ring pointer", "write the value
   without its timestamp", "use AVERAGE instead of the expected consolidation
   function". These are multi-line or cross-call changes that no
   expression-level mutator generates.
2. **The required evidence is a 1→1 mapping, not a score.** §5 asks: mutation
   of rule X → *a named test of contract X* fails, and the table is kept as an
   artifact (CI/release evidence, §5 last paragraph). A global mutation score
   cannot say which test guards which domain rule.
3. **Human triage is mandatory** (§7): when a mutation fails, one must verify
   that the *pertinent* test is the one failing (not a neighbour by chance), or
   document the equivalence. That is judgement, not execution.
4. **Low automation ROI.** Per MU-1 this checklist is run **once** and stored;
   automating ten one-shot executions adds nothing — the deliverable is the
   recorded table, not re-execution.

What *was* scripted ad-hoc (throwaway shell commands, nothing committed): the
mechanics of backup → apply mutation → run the full `cargo test` → record
failures → restore the original file. Only the verdicts and this table are
manual.

## Method

For each mutation M1–M10:

1. back up the original source file outside the repo;
2. apply exactly one mutation with a minimal edit;
3. run the **full** `cargo test` (383 tests, ~1.5 s) and record every failing
   test;
4. restore the original file and verify `git diff -- src/` is empty.

A mutation is **killed** when at least one test fails — ideally the test that
names the violated contract. No mutation survived and none was equivalent.

## Results

| # | §5 checklist item | Mutation applied (site) | Killing test(s) (`cargo test` failures) | Verdict |
|---|---|---|---|---|
| M1 | `>` vs `>=` on temporal boundaries | `src/time_seq.rs`: `if at <= last_up` → `if at < last_up` (an update at exactly `last_up` is accepted) | `time_seq::tests::at_equal_to_last_up_is_rejected`, `update::tests::update_rejects_timestamp_not_after_last_up`, `reader::tests::resolve_time_accepts_a_time_after_last_up` (3) | killed |
| M2 | shift `step`/`heartbeat`/`steps`/`rows` by one unit | `src/rra.rs::rra_step_cnt`: `… / pdp_cnt + 1` → `+ 2` (one extra ring row written per update) | `rra::tests::rra_step_cnt_counts_rows_capped_at_row_cnt` + 10 plan/e2e tests (11) | killed |
| M3 | invert a min/max check | `src/unknown.rs::classify_pdp`: `rate < min` → `rate > min` | `unknown::tests::classify_below_min_is_out_of_bounds`, `classify_gauge_within_bounds_is_none`, `classify_at_max_boundary_is_known`, `classify_below_min_only_min_defined`, `classify_derive_rate_within_bounds_distinguishes_operators`, `classify_matches_compute_pdp_new_nan` (6) | killed |
| M4 | replace an unknown value by zero | `src/unknown.rs::is_unknown`: `v.is_nan()` → `v == 0.0` (`U` becomes 0, 0 becomes `U`) | `unknown::tests::is_unknown_true_for_nan`, `unknown::tests::is_unknown_false_for_any_real_number` (2) | killed |
| M5 | change the condition deciding whether a PDP is known | `src/pdp.rs::compute_pdp_new`: `if mrhb >= interval` → `if mrhb < interval` (known values only computed when the heartbeat is exceeded) | `pdp::tests::gauge_pdp_new_is_value_times_interval`, `heartbeat_at_limit_is_known`, `derive_pdp_new_is_raw_diff`, … + 16 plan/e2e tests (20) | killed |
| M6 | use AVERAGE instead of the expected consolidation function | `src/rra.rs::calculate_cdp_val`: the `Maximum` arm replaced by the `Average` formula | `rra::tests::update_cdp_no_write_max_min_last` (1 — exactly the pertinent test) | killed |
| M7 | forget to rotate a circular pointer | `src/update.rs::push_pdp_batch`: `cur = (cur + 1) % rra.row_cnt` → `cur = cur % rra.row_cnt` (ring never advances) | `update::tests::plan_update_single_step_writes_one_cdp_and_advances_row`, `plan_update_ring_wraps_around`, … + 8 more (10) | killed |
| M8 | invert a parsing branch | `src/pdp.rs::strtod_prefix`: `if digits == 0 { return 0.0; }` → `if digits != 0 { … }` (valid numeric prefixes parse as 0.0) | `pdp::tests::strtod_prefix_parses_plain_and_exponent_forms` + 5 DERIVE tests (6) | killed |
| M9 | ignore an I/O error | `src/update.rs::write_bytes_atomic_with`: `file.sync_all()?` → `let _ = file.sync_all();` (fsync failure silently ignored) | `update::tests::write_failure_at_sync_phase_leaves_file_untouched` (P46 fault injection), `failed_atomic_write_then_real_update_recovers` (2) | killed |
| M10 | write a value without updating its timestamp | `src/update.rs::apply_plan_to_bytes`: removed `poke_time_t(buf, layout.live_head_off, plan.last_up)` (ring rows written, `last_up` left stale) | `update::tests::apply_plan_patches_all_sections` (asserts `last_up == 1010`), `update_with_time_jump_writes_unknown_intermediate_cdps`, `update_end_to_end_single_value`, … (5) | killed |

## Summary

- **10/10 manual mutations killed**, 0 survivors, 0 equivalent: every §5
  domain rule is guarded by at least one named test, and the most targeted
  mutations (M6) are caught by exactly the test that names the contract.
- The whole campaign is reproducible: re-apply each row's edit, run
  `cargo test`, expect the listed failures, revert.
- Final state after the campaign: `git diff -- src/` empty, `cargo test`
  383/383 green — production coverage (100 %) and the mutation score
  (580/580) remain valid, since no `src/` change persists.
