# Audit actions summary — P63 (Jalon 6)

**Purpose:** consolidate every finding of the three Jalon-6 audits into one register,
map each finding to a concrete action, and propose a prioritized remediation strategy
for human decision. This document is the P63 deliverable; **no code or test was
changed to produce it**.

**Sources:**

- `docs/code-audit.md` — P60 code/ADR audit (F1–F9, O1–O2) plus the focused second pass
  appended in the same file (defensive-code and irregular-timing review, F10–F13);
- `docs/test-audit.md` — P61 unit/integration test audit (F1–F8);
- `docs/mutation-audit.md` — P62 mutation-campaign audit (F1–F5);
- cross-checked against `prompt-context/decisions.md` (ADR-001..ADR-021).

Finding IDs below are prefixed by source: `CA-*` (code audit), `TA-*` (test audit),
`MU-*` (mutation audit). "Original ID" refers to the finding number inside its report.

The `Done` column (first column of each table below) tracks remediation progress
during P64: `Done` = action completed and validated, `—` = no action required
(recorded and justified), empty = pending.

## 1. Consolidated findings register

| Done | ID | Orig. | Summary | Priority | Effort | Proposed action |
|---|---|---|---|---|---|---|
|  | CA-1 | F1/F9 | Atomic-write logic duplicated between `create` and `update`; `create` lacks the pre-rename fsync (ADR-018 scopes it to `update`) | P1 | M | A1 — extract one shared atomic-write helper, fsync in both paths; extend ADR-018 |
|  | CA-2 | F2 | Legacy P02 skeleton API (`write_skeleton`/`SkeletonSpec`) still `pub` and stringly typed, contradicting ADR-008 | P2 | S | A2 — `#[doc(hidden)]` + doc note (non-breaking) |
|  | CA-3 | F3 | Public surface wider than the intended contract (engine modules `pub`) | P2 | M | A16 — Wave 2 (breaking allowed pre-delivery, ADR-022) |
|  | CA-4 | F4 | `Error::InvalidSpec` overloaded (caller input vs internal invariants) | P2 | M | A16 — Wave 2 (breaking allowed pre-delivery, ADR-022) |
|  | CA-5 | F5 | UNKNOWN decision table implemented twice (`unknown.rs::classify_pdp` vs `pdp.rs::compute_pdp_new`) | P2 | S | A3 — make `compute_pdp_new` delegate to one shared classification; P50 suite is the safety net |
|  | CA-6 | F6 | Possible oracle divergence on non-finite `last_ds` (`strtod_prefix` lacks `inf`/`nan`/hex) | P1 | S | A4 — probe the oracle once, then extend `strtod_prefix` + differential test |
| — | CA-7 | F7 | Two `#[allow(clippy::too_many_arguments)]` mirroring the oracle 1:1 | — | — | No action (justified, ADR-020) |
| — | CA-8 | F8 | `format.rs` is 2 025 lines (cohesive, readability only) | P3 | L | Park — optional split, low value |
|  | CA-9 | O1 | Four `src/` comments still cite ADR-009 (superseded by ADR-013) | P3 | S | A5 — comment-only fix, batched with src changes |
| — | CA-10 | O2 | Six per-campaign equivalent-mutant ADRs could be consolidated | P3 | S | Park — optional doc consolidation |
|  | CA-11 | 2nd pass F10 | Defensive guards for provably impossible states (7 sites: `time_seq.rs:109`, `time_seq.rs:80`, `lib.rs:178`, `format.rs:786`, `update.rs:183`, `.max(0.0)` clamps ×5, `saturating_mul`) | P2 | S | A6 — decide policy: document as invariants and/or convert to `debug_assert!`; no behavior change |
|  | CA-12 | 2nd pass F11 | Non-positive `start` accepted by `validate` while `docs/differential-tests.md` item 4 claims it is rejected (stale doc, verified against oracle CLI); negative-start path has no oracle counterpart | P1 | S | D1 decision (below) + A7 doc fix |
|  | CA-13 | 2nd pass F12 | No upper bound on `step` beyond native width; `pdp_step as i64` wraps for `step > i64::MAX` (no panic, untested semantics) | P2 | S | A8 — validate `step ≤ i64::MAX as u64` (matches the oracle's signed-long use) |
| — | CA-14 | 2nd pass F13 | Irregular (non-cadenced) frame timing: **no divergence found** — P50 14/14 green + extra ad-hoc differential probe (0 diffs on info and fetch at 4 resolutions) | — | — | No action — evidence recorded in `code-audit.md` |
|  | TA-1 | F1 | Test helpers copy-pasted across 7 integration files, already drifting (multi-DS fetch only in P50/P51) | P2 | M | A9 — move shared helpers into `tests/integration/common.rs` |
|  | TA-2 | F2 | `create` error paths re-tested at integration level though unit tests already cover them with real dirs | P3 | M | A10 — keep oracle-comparison tests; mark or trim pure duplicates |
|  | TA-3 | F3 | Pure-function tests duplicated across levels (P41/P42/P44 vs unit tests) | P3 | M | A10 — keep unit copies + wiring tests only |
|  | TA-4 | F4 | P42/P44/P45 differential scenarios subsumed by the systematic P50 suite | P3 | M | A10 — document as per-step regression tests or trim |
|  | TA-5 | F5 | Same e2e scenarios (ring wrap, time jump, pdp_cnt=3, multi-DS) present at 3 levels | P3 | M | A10 — keep one public-API copy per scenario |
|  | TA-6 | F6 | Three minor unit-test duplicates (api.rs ×2, lib.rs ×1) | P3 | S | A10 — drop the subsumed copies |
|  | TA-7 | F7 | Several `api.rs` validation tests assert only `is_err()`, not the error variant | P2 | S | A11 — match the variant where it is part of the public contract |
|  | TA-8 | F8 | `p33` size test uses a loose `< 1 MiB` bound though exact size is assertable via `RrdState::open(...).layout.total_len` | P2 | S | A12 — assert exact equality |
|  | MU-1 | F1 | STRATEGIE_TESTS.md §5 manual-mutation checklist has no recorded artifact | P2 | M | A13 — run the §5 checklist once, store `docs/manual-mutations.md` |
|  | MU-2 | F2 | Mutation campaign is x86_64-only; 2 equivalents (`read_time_t` shifts) are target-specific; i686 campaign would kill them | P3 | L | A14 — add i686 `cargo mutants` job to CI (with P81) |
| — | MU-3 | F3 | `sync_all` → `Ok(())` survivor is undecidable by construction | — | — | No action (ADR-019, documented in `update-integrity.md`) |
|  | MU-4 | F4 | Equivalence of `ds_cnt*rra_cnt` mutants relies on the implicit precondition `validate()` before `build_image` | P2 | S | A15 — add `debug_assert!` making the precondition explicit |
| — | MU-5 | F5 | 45 unviable mutants (7 %), mostly `Default::default()` noise | — | — | No action (counted, visible, compliant with STRATEGIE_TESTS §3.4) |
|  | REQ-1 | P64 requirement | Byte-level indistinguishability from the oracle required: `cur_row` is drawn at random by the oracle (`rand() % rows`) but fixed to 0 by the crate — the only remaining raw-byte discriminator (verified empirically 2026-12-05: info/dump/fetch identical, bytes differ only in `cur_row` + physical ring rotation) | P1 | M | A17 — inject the `cur_row` source: random in release `create`, explicit via `create_with_cur_row` in tests; new ADR revising ADR-014 item 6 |
|  | REQ-2 | P64 requirement | Full oracle conformance for the `start` parameter, including `0 → now`: the oracle CLI replaces any non-positive `--start` with the current time (`--start 0` and `--start -105` both yield `last_update = now`, CLI-verified in code-audit F11), while the crate currently writes `spec.start` as-is (`last_up = 0` for `start = 0`) | P1 | S | D1 impl. — non-positive `start` behaves as `Timestamp::Now` (decided 2026-12-05, see §3); accepted difference #4 disappears |

No finding is blocking: all three audits conclude the crate is sound (mutation score
580/580 = 100 % on eligible non-equivalent mutants, coverage 100 %, 383 tests green,
differential + `javascriptrrd` proofs green).

## 2. Proposed remediation strategy

Principle: **any edit under `src/` invalidates the coverage and mutation reports**
(line numbers, mutant sites) and requires regenerating them
(`./scripts/generate-reports.sh`) plus re-triage of any new survivors. To avoid
regenerating after every micro-fix, `src/` changes are batched into a single wave.
Doc-only and `tests/`-only changes do not touch the production metrics and can be
applied immediately.

Breaking API changes are allowed throughout: the crate has not been delivered yet
(ADR-022). The boundary is the first delivery/publication; from then on semver applies
and any breaking change needs an explicit decision.

### Wave 1 — now (docs and tests only; reports stay valid)

| Done | Action | Content | Findings |
|---|---|---|---|
| Done | A7 | Fix the stale line in `docs/differential-tests.md` (item 4: oracle does **not** store 0 for `--start 0`; the crate accepts `start = 0` and writes it — accepted difference per ADR-014 item 6) | CA-12 (doc part) |
| Done | A11 | Match error variants in the `api.rs` validation tests | TA-7 |
| Done | A12 | Exact file-size assertion in `p33` via `RrdState::open` | TA-8 |
| Done | A13 | Run the STRATEGIE_TESTS §5 manual-mutation checklist once; store the result table as `docs/manual-mutations.md` (mutations are applied and reverted one at a time — no persistent `src/` change) | MU-1 |

### Wave 2 — Jalon 7 hardening batch (all `src/` changes together, then regenerate reports)

Batch with P70–P73, then re-run `./scripts/generate-reports.sh` (coverage + mutation),
re-triage survivors, and update the affected ADRs in one commit series.

| Done | Action | Content | Findings |
|---|---|---|---|
| Done | A1 | Shared atomic-write helper for `create` + `update`; fsync temp before rename in both; extend ADR-018 | CA-1 |
| Done | A2 | `#[doc(hidden)]` on `write_skeleton`/`SkeletonSpec`/`skeleton_len` | CA-2 |
| Done | A3 | Single UNKNOWN classification shared by `classify_pdp` and `compute_pdp_new` | CA-5 |
| Done | A4 | Oracle probe for non-finite `last_ds`; extend `strtod_prefix` (`inf`/`infinity`/`nan`, hex) if confirmed; add differential test. **Probe outcome (ADR-025):** the C-`strtod` hypothesis is refuted — the oracle reads the first digit run as an unsigned integer and maps leading `-` or digit-less strings (`inf`/`nan`) to NaN; `strtod_prefix` now mirrors the probed parser, differential tests added | CA-6 |
| Done | A5 | Repoint the four ADR-009 comments to ADR-013 | CA-9 |
| Done | A6 | Policy for impossible-state guards: document as invariants, convert to `debug_assert!` where it protects a real invariant (e.g. `pdp_step > 0`, `validate()` precondition — see also A15); keep behavior identical — **done 2026-12-07 (ADR-026)**: `debug_assert!` on `interval > 0` in `plan_update`, 5 redundant `.max(0.0)` clamps removed (`f64 as u64` saturating cast), all other guards kept and documented as invariants; no behavior change | CA-11 |
| Done | A8 | Reject `step > i64::MAX as u64` in `CreateSpec::validate` — **done 2026-12-07**: check added in `CreateSpec::validate` (`InvalidSpec`), boundary unit test on 64-bit (`i64::MAX` accepted, `i64::MAX + 1` rejected), invariant comment at the `pdp_step as i64` cast in `src/time_seq.rs` | CA-13 |
| Done | A15 | `debug_assert!` on the `validate()`-before-`build_image` precondition — done 2026-12-07: three `debug_assert!` at the top of `build_image` (`src/lib.rs`: `step > 0`, non-empty DS/RRA lists) make the `validate()`-before-`build_image` precondition explicit; no behavior change, direct test callers satisfy the invariants; `cargo fmt --check` / `clippy -D warnings` / `cargo test` 375/375 OK | MU-4 |
| Done | D1 impl. | Implement the D1 policy decided 2026-12-05 (§3): any non-positive `start` (`Timestamp::At(t)`, `t <= 0`) behaves as `Timestamp::Now` in `create`, exactly like the oracle CLI; drop the unsigned-wrap negative-`last_up` path (no oracle counterpart); update the unit test asserting `last_up == 0`; update `docs/differential-tests.md` item 4 (accepted difference disappears); add differential parity tests `--start 0` and negative start | CA-12 (code part), REQ-2 |
| Done | A9 | Move shared test helpers into `common.rs` (done 2026-12-07: `temp_dir`/`temp_rrd_path`, `create_det`, `minimal_spec`, `spec_single_ds`, `spec_with_rras`, `ds_spec`/`gauge`/`derive`, `rrdtool`/`rrdtool_status`/`rrdtool_output`, `normalize_locale`/`normalize_info`, `parse_fetch_multi`/`parse_fetch`, `assert_approx_eq`, `BASE`/`RPI_MONITOR_RRAS`; 14 test files updated, no `src/` change) | TA-1 |
| Done | A10 | Trim/mark the cross-level duplicated tests per TA-2..TA-6 — done 2026-12-07: TA-6 unit dups dropped (api.rs half-test, format.rs `fits_helpers_…`, lib.rs `skeleton_file_has_expected_size`); TA-2 p32 pure error tests trimmed + p34 marked (temp-leak assertions unique); TA-3 pure-function tests trimmed from p41/p42/p44 (unit copies + wiring/e2e kept); TA-4 differential sections of p42/p44/p45 marked as P50-subsumed per-step regression; TA-5 one public-API e2e copy kept per scenario (p44 ring, p45 single/sequence/errors); 31 duplicate tests removed, no `src/` production change; `cargo fmt --check` / `clippy -D warnings` / `cargo test` 375/375 OK | TA-2..TA-6 |
| Done | A16 | Shrink the public API (`pub(crate)` engine modules, re-export only the contract — CA-3) and split `Error::InvalidSpec` into caller-input vs internal-invariant variants (CA-4); update the `tests/integration/` imports accordingly. Breaking, allowed pre-delivery (ADR-022). **Done 2026-12-07:** engine modules private, re-exports limited to the contract (`api` types, `Error`, `create`/`create_with_cur_row`/`update`, `RrdState`+info types, `FileLayout`, `ResolvedTime`); new `Error::InternalInvariant` for `build_image` internal paths; 3 commits (`55286fe`, `fde6348`, `1dec68d`); `cargo fmt --check` / `clippy -D warnings` / `cargo test` 370/370 OK | CA-3, CA-4 |
| Done | A17 | Random `cur_row` in release `create` via dependency injection: single shared `create_inner(spec, cur_row)`; public `create(spec)` draws an oracle-conformant random `cur_row`, public `create_with_cur_row(spec, cur_row)` for deterministic tests; new ADR revising ADR-014 item 6; tests: determinism of the injected path, in-bounds random path, P50/P31/P51 stay green (they already normalize `cur_row`) | REQ-1 |

### CI (with P81)

| Done | Action | Content | Findings |
|---|---|---|---|
| Done | A14 | i686 `cargo mutants` campaign kills the two target-specific `read_time_t` equivalents (`src/format.rs:433`) directly on a 32-bit target — done 2026-12-08 (ADR-030): scoped gate run via the new `scripts/run-mutants-i686.sh` (177 mutants in `src/format.rs`, 153 caught **including both `format.rs:433` mutants**, 23 unviable, 1 missed = documented equivalent `format.rs:674`, triage gate green) plus a full `--full` evidence run (594 mutants, 8 min: 512 caught, 48 unviable, 2 timeouts, 32 missed = 11 shared documented equivalents + 21 killed on x86_64 only by the oracle-gated integration tests that are cfg'd out on 32-bit hosts — not equivalences, covered by the reference x86_64 campaign ADR-029); results recorded in `docs/mutation-i686.md`. Only the CI job wiring remains, with P81: it will run `./scripts/run-mutants-i686.sh` (natively on x86_64 runners, under QEMU elsewhere) | MU-2 |

### No action (recorded, justified)

- CA-7 (`too_many_arguments` mirrors the oracle), CA-14 (irregular timing verified
  identical), MU-3 (`sync_all` undecidable, ADR-019), MU-5 (unviables counted and
  categorized), the layered heartbeat-limit tests noted in the P61 audit (different
  functions, deliberate), CA-8/CA-10 (optional, low value).

## 3. Decision points requested from the human

- **D1 — start-timestamp policy (CA-12).** Options: (a) *reject `start < 0`* (the
  oracle CLI silently replaces a negative `--start` with "now", so negatives are
  outside the verified perimeter) and keep `start = 0` accepted as today (documented
  accepted difference, ADR-014); (b) accept negatives and document the unsigned-wrap
  semantics of `pdp_unkn_sec` as out of perimeter. **Recommendation: (a).**
  **Decided 2026-12-05 (user, REQ-2): full oracle conformance** — any non-positive
  `start` (`Timestamp::At(t)` with `t <= 0`) is replaced by *now*, exactly like the
  oracle CLI (`--start 0` and `--start -105` both yield `last_update = now`,
  CLI-verified in `code-audit.md` F11). This supersedes recommendation (a): `start = 0`
  stops being an accepted difference (ADR-014 item 6 revised by the D1 impl. action),
  and the negative-start unsigned-wrap path is removed (no oracle-verified
  counterpart).
- **D2 — timing of Wave 2.** Options: (a) schedule it in Jalon 7 with P70–P73 and a
  single report regeneration; (b) do it immediately after this step. **Recommendation:
  (a)** — Jalon 7 is the planned hardening phase and batching avoids repeated
  11-minute mutation campaigns.
- **D3 — A1 scope.** Confirm that extending the fsync guarantee to `create` (ADR-018
  extension) is desired, or keep `create` without fsync. **Recommendation: extend**
  (uniform durability story, F1 already argues it).

## 4. Impact notes

- Wave 1 touches only `docs/` and `tests/`: production coverage (100 %) and the
  mutation score (580/580) remain valid without regeneration.
- Wave 2 touches `src/`: after it, regenerate `reports/coverage` and
  `reports/mutation` via `./scripts/generate-reports.sh`, re-run the baseline gates
  (`cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test`),
  re-triage any new mutant survivors into `decisions.md`, and record the Wave-2
  decisions as new ADRs.
- Wave 2 includes the breaking API changes (A16: CA-3/CA-4) — permitted because the
  crate is not delivered yet (ADR-022); the `tests/integration/` imports of internal
  re-exports must be updated in the same batch. File-format and reader compatibility
  (ADR-001/002) are unaffected.
- **Done 2026-12-08 (post-vague 2):** regeneration complete — `./scripts/generate-reports.sh`
  exit 0 ; coverage combinée 100 % lignes (1700/1700) et 100 % branches (228/228) de
  production (un seul trou trouvé, `src/rra.rs:96` branche MIN `cur < cum`, couvert par le
  nouveau test `update_cdp_min_takes_pdp_temp_when_lower_than_cdp_val`) ; mutation
  594 mutants, 532 tués + 2 timeouts, 48 non viables, 12 survivants tous équivalents
  re-référencés (ADR-029), score 534/534 = 100 % ; décisions de la vague 2 consignées
  (ADR-027 A16, ADR-028 D1, ADR-029 triage). A14 traité le 2026-12-08 (ADR-030) :
  campagne i686 scopée `src/format.rs` via `scripts/run-mutants-i686.sh`, les deux
  équivalents `src/format.rs:433` sont tués sur cible 32 bits (résultats dans
  `docs/mutation-i686.md`) ; seul le câblage du job CI reste à faire, avec P81.
