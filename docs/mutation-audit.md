# Mutation-test audit — P62 (Jalon 6)

**Scope:** the mutation-testing campaign and its triage, as required by PLAN.md P62 and
STRATEGIE_TESTS.md §3/§5/§7: verify that no killable mutant survives, and that every
survivor is genuinely equivalent, with proof.

The audit is **read-only**: no source or test file was modified. The only file created
is this report.

**Method:**

1. parse the campaign artifacts (`reports/mutation/mutants.out/`: `outcomes.json`,
   `mutants.json`, `caught.txt`, `missed.txt`, `timeout.txt`, `unviable.txt`, `diff/`,
   `log/`) — cargo-mutants 27.1.0, run 2026-11-09 19:17→19:28 UTC (~11 min);
2. read the production code at each of the 13 survivor sites and confront the code with
   the equivalence proofs of ADR-021 (and ADR-012/016/017/019 for the older ones);
3. independently re-run all 13 survivors through `cargo mutants -F <site>` (fresh
   builds, not the cached campaign) and confirm each reproduces as MISSED while its
   sibling variants at the same site are caught;
4. verify the 3 timeouts are genuine non-terminating loops and categorize the 45
   unviable mutants against their build logs;
5. check for silent exclusions (`#[mutants::skip]`, `mutants.toml`, Cargo.toml config);
6. re-run the baseline gates: `cargo fmt --check`, `cargo clippy --all-targets --
   -D warnings`, `cargo test`.

## Executive summary

The campaign is **healthy and fully triaged**: 638 mutants over all 10 `src/` modules,
577 killed, 3 killed by timeout, 45 unviable (do not compile), and **13 survivors —
each one independently verified as a genuine equivalent**, matching ADR-021 exactly.
Effective mutation score on eligible non-equivalent mutants:
**(577 + 3) / (638 − 45 − 13) = 580 / 580 = 100 %**.

No killable mutant remains. No silent skip exists anywhere in the crate. The baseline
gates are green (`cargo test`: 383 passed; clippy: no issues; fmt: clean).

## 1. Campaign overview

| Metric | Value |
|---|---:|
| Tool | cargo-mutants 27.1.0, toolchain 1.97.1 |
| Total mutants | 638 |
| Killed (tests fail) | 577 |
| Killed by timeout (20 s) | 3 |
| Survivors (missed) | 13 |
| Unviable (do not compile) | 45 |
| Modules instrumented | 10 / 10 (`api` 32, `error` 5, `format` 177, `lib` 22, `pdp` 123, `reader` 35, `rra` 87, `time_seq` 29, `unknown` 20, `update` 108) |
| Silent exclusions | **0** — no `#[mutants::skip]`, no `mutants.toml`, no `mutants` key in `Cargo.toml` |

Kills per module: `format` 151, `pdp` 115, `update` 104, `rra` 82, `reader` 30,
`api` 29, `time_seq` 28, `unknown` 19, `lib` 16, `error` 3 — every module is
exercised by the suite, so no module is "covered by line count but not by behavior".

## 2. The 13 survivors — all verified equivalent

Each row: the mutant, the equivalence proof (re-read in the code during this audit),
and the independent re-run result (`cargo mutants -F`, fresh build).

| # | Mutant | Equivalence proof (verified in code) | Re-run |
|---|---|---|---|
| 1–2 | `src/lib.rs:254` `ds_cnt * rra_cnt` → `+` / `/` in `build_image` | `cdp_cnt` feeds only `Vec::with_capacity` (`lib.rs:265`); the vector length is fixed by the `push` loop, so no observable byte changes. `validate()` (`lib.rs:171`) runs before `build_image` (`lib.rs:181`) and rejects empty DS/RRA lists (`api.rs:279,284`), so `/` cannot divide by zero and `+` cannot overflow. | MISSED ×2, siblings caught |
| 3–4 | `src/format.rs:433` `<<`/`>>` swapped in `read_time_t` | On the mutation target x86_64, `TIME_T_SIZE == 8`, so `shift = 64 − 8·8 = 0` and both shifts are the identity. The 32-bit path (`shift = 32`) is executed by the i686 coverage run (ADR-013) and unit-tested via `decode_time_t` with `len = 4` (`format.rs:1145`); there the mutant would be killed. | MISSED ×2, siblings caught |
| 5 | `src/format.rs:674` `2 * ULONG_SIZE` → `2 + ULONG_SIZE` in `RraDef::ENCODED_LEN` | Absorbed by the enclosing `align_up(.., DOUBLE_ALIGN)`: 64-bit `align_up(10,8)=16=2·8`; 32-bit `align_up(6,4)=8=2·4`. Same constant on both widths. | MISSED, siblings caught |
| 6–9 | `src/rra.rs:84,93,145,152` `>`/`<` → `>=`/`<=` in `initialize_cdp_val` / `calculate_cdp_val` (MAX/MIN arms) | When the two operands are equal, both arms of the ternary return the same value (`cur`/`cum` resp. `pdp_temp`/`cdp_val`), so the comparison is indiscernible at equality. Contrast: the `>=` variants at `rra.rs:189` and `rra.rs:196` are **killed**, because there equality changes the branch taken. | MISSED ×4, siblings caught |
| 10 | `src/rra.rs:220` `elapsed_pdp_st > 2` → `>=` in `set_bulk_values` | At `elapsed_pdp_st == 2` the `else` arm sets `primary = pdp_temp` and (since `== 2`) `secondary = pdp_temp`; the `then` arm sets both to `pdp_temp`. Identical state. | MISSED, siblings caught |
| 11 | `src/update.rs:183` `||` → `&&` in `plan_update` | `interval = resolved.elapsed as f64` (`update.rs:142`) and `resolve_update_time` rejects `at <= last_up` (`time_seq.rs`), so `elapsed > 0` and `interval <= 0.0` is always false. With `&&` the condition is always false; if `pn` is NaN the `else` arm computes `NaN * x / interval = NaN`, identical to the NaN arm. | MISSED, siblings caught |
| 12 | `src/update.rs:311` `live_head_off + TIME_T_SIZE` → `-` in `apply_plan_to_bytes` | `live_head_off = align_up(rra_def_end, ULONG_ALIGN)` and `RraDef::ENCODED_LEN` ends with `PAR_COUNT * DOUBLE_SIZE`, so `live_head_off − TIME_T_SIZE` is exactly the last `par[9]` double of the last `rra_def` (64-bit) or its high 4 bytes (32-bit). `poke_ulong(.., 0)` writes the `+0.0` bit pattern, and `par[9]` is `+0.0` since `create` and is never rewritten by `apply_plan_to_bytes` (it touches only `live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr`, ring rows). Byte-identical output on both widths. | MISSED, siblings caught |
| 13 | `src/update.rs:384` `File::sync_all` body → `Ok(())` | The mutation only suppresses the `fsync` syscall; every observable behavior (return values, bytes written, error propagation, rename) is unchanged in the test environment. Durability against power loss is documented (`docs/update-integrity.md`) but not assertable by a portable automated test (ADR-019). | MISSED, siblings caught |

All 13 were re-run individually during this audit (three `cargo mutants -F` batches,
22 mutants examined): **13 MISSED, and every sibling variant at the same site
caught** — the survivors are precisely the equality/identity-indistinguishable
variants, not harness artifacts.

## 3. The 3 timeouts — genuine infinite loops

`src/pdp.rs:53,61,82`: `i += 1` (resp. `j += 1`) → `i *= 1` in the three scanning loops
of `strtod_prefix`. `i *= 1` leaves the loop index unchanged, so `while i < b.len() &&
…` never terminates (and never panics — no arithmetic overflow), which is exactly
what the 20 s auto-timeout catches. Counted as killed ("caught by timeout"), per
ADR-021.

## 4. The 45 unviable mutants — all genuinely non-compiling

Categories, cross-checked against the build logs in `mutants.out/log/`:

- **39 × `Default::default()` / `Ok(Default::default())`** on types that do not
  implement `Default` (`io::Error`, `DsType`, `ConsolidationFunction`, `Error`,
  `FixedStr<N>`, `PdpPrep`, `CdpPrep`, `RraPtr`, `RrdState`, `UpdatePlan`, … —
  verified: none of the public enums/structs in `api.rs` derive `Default`).
- **4 × `+` → `-` in `const ENCODED_LEN`** (`format.rs:536,591,676,768`): the
  subtraction underflows `usize` in const evaluation → compile error.
- **1 × `>` → `<` after `as u64`** (`api.rs:336`): rustc parses `<` as the start of
  generic arguments ("`<` is interpreted as a start of generic arguments for `u64`",
  confirmed in the build log) → compile error.
- **1 × `Ok(FixedStr::new())`** (`format.rs:470`): `FixedStr::new()` takes an
  argument / returns a non-`Result` → type error, confirmed in the build log.

Per module: `format` 23, `pdp` 5, `reader` 5, `lib` 4, `api` 3, `error` 2, `time_seq` 1,
`unknown` 1, `update` 1. Unviable mutants are counted separately from kills, as
required by STRATEGIE_TESTS.md §3.3.

## 5. Strengths

- **Zero untriaged survivor.** Every one of the 13 survivors has a code-level proof,
  a durable record in ADR-021, and an independent re-run during this audit.
- **No silent exclusions.** No `#[mutants::skip]`, no config file; all 10 production
  modules are instrumented (STRATEGIE_TESTS.md §3.4 satisfied).
- **Kills are distributed, not concentrated**: every module has kills (3 to 151), so
  the suite is behaviorally significant everywhere, not just where lines are easy to
  reach.
- **Timeouts are real kills**: the 3 infinite-loop mutants are caught by the 20 s
  timeout and counted as such, not silently dropped.
- **Unviable mutants are explained by category** with build-log evidence, not just a
  count.
- **Durable record**: the campaign artifacts live in the gitignored `reports/`, and
  the triage decisions are persisted in `decisions.md` (ADR-010/012/016/017/019/021),
  so the rationale survives regeneration of the reports.

## 6. Findings and possible improvements (argued, not applied)

- **F1 — the manual-mutation checklist of STRATEGIE_TESTS.md §5 has no recorded
  artifact.** §5 requires targeted manual mutations (`>`↔`>=` on time boundaries,
  `step`/`heartbeat`/`steps`/`rows` off by one, min/max inverted, `U`→`0`, PDP-known
  condition flipped, wrong CF, ring pointer not rotated, parse branch inverted,
  ignored I/O error, value written without its timestamp) applied one at a time with
  results kept as an artifact. No such artifact exists in `docs/` or `reports/`.
  Mitigation: most of these points are covered *indirectly* — the boundary tests are
  systematic (exact/±1, per the P61 audit) and the P50 differential suite compares
  against the `rrdtool` oracle — but the §5 one-at-a-time experiment is not
  documented. **Improvement:** run the §5 checklist once and store the result table
  (e.g. `docs/manual-mutations.md`); until then, treat §5 as partially satisfied.
- **F2 — the campaign runs on x86_64 only; one equivalence is target-specific.**
  Survivor #3–4 (`format.rs:433`) is equivalent *because* `TIME_T_SIZE == 8` on the
  mutation host. The 32-bit behavior is covered by the i686 coverage run (ADR-013)
  and by `decode_time_t` unit tests with `len = 4`, but a 32-bit mutation campaign
  would kill those mutants directly. **Improvement (optional, costly):** run
  `cargo mutants --target i686-unknown-linux-gnu` in CI under QEMU; otherwise keep
  the documented equivalence, which is sound.
- **F3 — survivor #13 (`sync_all` → `Ok(())`) is undecidable by construction.** No
  portable test can observe a missing `fsync`. The guarantee is documented
  (`docs/update-integrity.md`). **Improvement (optional):** a test-only wrapper could
  count `fsync` calls, but that would require a production hook purely for the
  mutant — judged not worth it; the current classification (equivalent/undecidable,
  ADR-019) is the honest one.
- **F4 — survivor #1–2 relies on an implicit precondition.** The equivalence of
  `cdp_cnt` holds because `validate()` runs before `build_image` and rejects empty
  lists. A `debug_assert!(rra_cnt > 0)` at the top of `build_image` would make the
  precondition explicit and protect against future refactors that call
  `build_image` directly. **Improvement (minor):** add the `debug_assert!`.
- **F5 — 45 unviable (7 %) is mostly structural noise.** 39 of them are
  `Default::default()` replacements that can never compile. Excluding that mutation
  genre via cargo-mutants configuration would shrink the campaign, but
  STRATEGIE_TESTS.md §3.4 forbids silent skips and the current behavior (counted,
  visible, categorized) is compliant and transparent. **No change recommended.**

None of the findings is blocking: F1 is a documentation gap, F2–F4 are optional
hardening, F5 is a deliberate choice.

## 7. Baseline gates re-run during this audit

| Gate | Command | Result |
|---|---|---|
| Format | `cargo fmt --check` | clean |
| Lint | `cargo clippy --all-targets -- -D warnings` | no issues |
| Tests | `cargo test` | **383 passed** (249 unit + 134 integration), 0 failed |

## 8. Conclusion

The mutation campaign meets the STRATEGIE_TESTS.md §3 gates: score 100 % on eligible
non-equivalent mutants (580/580), zero untriaged survivors, all 13 survivors proven
equivalent (code reading + independent re-run), 3 timeouts and 45 unviables counted
separately, no silent skip. The only open item is the missing §5 manual-mutation
artifact (F1), recorded here as a finding for a future step.

**Human decision requested:** accept this audit (VALIDÉ) — no code change is
proposed; the single deliverable is this report.
