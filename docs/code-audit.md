# Code audit — P60 (Jalon 6)

**Scope:** the whole production code of the crate (`src/`, 10 modules, ~8 700 lines),
`Cargo.toml`, and the public contracts exercised by `tests/integration/`. The audit is
read-only: no source file was modified. Referenced ADRs (`prompt-context/decisions.md`,
ADR-001..ADR-021) are audited as requested: is the decision justified, is it good, would a
different decision have been better, and is it still the best choice given how the code
evolved.

**Method:** full read of every module, cross-checked against the ADRs, the differential
oracle results (P50) and the `javascriptrrd` proof (P51); mechanical checks (`unsafe`,
`unwrap`/`expect` outside `#[cfg(test)]`, `allow(dead_code)`) verified by grep with
line-level confirmation.

## Executive summary

The architecture is sound and the code is disciplined: **zero dependencies**, **zero
`unsafe`**, **zero `unwrap()`/`expect()` in production code** (all occurrences are inside
`#[cfg(test)]` modules; the only production call is an `unwrap_or_else` with a fallback,
`src/format.rs:786`), a dedicated error enum separating validation from I/O, checked
arithmetic everywhere the file layout is computed, explicit 32/64-bit and endianness
handling, and an atomic write path for both `create` and `update`. The module layering is
acyclic and each module has a single responsibility.

No blocking architecture error was found. Nine findings are listed below; none is
urgent. The most substantive are the **duplication of the atomic-write logic** between
`create` and `update` (F1), the **legacy stringly-typed skeleton API** still public
alongside the typed API (F2), the **public surface wider than the intended contract** (F3),
and a **possible oracle divergence on non-finite `last_ds` values** (F6) that deserves a
differential test.

## What is well done

- **Dependency-free, memory-safe core.** `Cargo.toml` has an empty `[dependencies]`;
  `grep -rn unsafe src/` returns nothing; big-endian hosts are rejected at compile time
  (`src/lib.rs:12-16`), so a wrong-endian file can never be written silently (ADR-006/007).
- **Error model.** `src/error.rs` defines one public `Error` enum with `Display`,
  `source()` and `From<io::Error>`; validation errors (`InvalidSpec`, `DuplicateDataSource`,
  `UnsupportedDsType`, `InvalidTimestamp`) are distinct from I/O (`Io`) and from file-state
  errors (`FileExists`, `CorruptFile`) — callers can react per category (ADR-005).
- **Checked arithmetic and explicit size limits.** `compute_layout` (`src/format.rs:940-990`)
  does all offset/size math in `u64` with `checked_*` and converts to `usize` only at the
  end; `CreateSpec::validate` (`src/api.rs:280-340`) rejects overflowing sizes and anything
  above `MAX_FILE_SIZE` (1 GiB, ADR-015) before any filesystem access.
- **Robust parsing of untrusted files.** `RrdState::from_bytes` (`src/reader.rs:118-310`)
  rejects bad magic/version/cookie, zero counts, counts exceeding the file size *before*
  allocating, layout overflow, length mismatch, out-of-range `cur_row`, duplicate DS names,
  non-UTF-8 fields, zero heartbeat, inverted bounds, unknown CF — every rejection is a
  structured `CorruptFile`/`UnsupportedDsType`, never a panic.
- **Integrity of writes.** Both `create` (`src/lib.rs:289-315`) and `update`
  (`src/update.rs:400-446`) write a temp file in the target directory and `rename` it over
  the target; on any error the temp file is removed and the original is untouched. `update`
  additionally fsyncs the temp before the rename and makes the writer injectable per phase
  for fault-injection tests (ADR-018, P46).
- **Oracle fidelity.** The update engine mirrors rrdtool 1.11.0 branch by branch
  (`src/pdp.rs`, `src/rra.rs`, `src/update.rs`, ADR-020) and is validated by the systematic
  differential suite (P50) and by the real `javascriptrrd` reader (P51).
- **Explicit portability handling.** `ULONG_SIZE`/`TIME_T_SIZE` are `cfg`-selected
  (`src/format.rs:31-48`), the `u_cnt` union encoding pads to 8 bytes on 32-bit
  (`src/format.rs:330-360`), and the combined multi-width coverage metric reaches 100 %
  without exclusions (ADR-013).
- **Extensibility contract.** `DsType` documents the V1 rejection of COUNTER/ABSOLUTE/
  COMPUTE/DCOUNTER/DDERIVE and the exact extension procedure (P22, `src/api.rs:36-58`).
- **Tests.** Unit tests colocated in every module, one integration suite per phase
  (`tests/integration/`), differential tests against the oracle, and a Node harness running
  the vendored `javascriptrrd` unchanged.

## Module-by-module review

| Module | Role | Verdict |
|---|---|---|
| `src/lib.rs` (833 L) | crate entry, `create`, legacy `write_skeleton`, atomic write | Good; see F1, F2 |
| `src/api.rs` (661 L) | typed specs + validation | Good; thorough validation, documented divergences (NaN `xff`) |
| `src/error.rs` (104 L) | public `Error` | Good; see F4 |
| `src/format.rs` (2 025 L) | binary model: encode/decode, layout, file image | Good; large but cohesive, see F8 |
| `src/reader.rs` (873 L) | parse + validate a file into `RrdState` | Good; strong pre-allocation guards |
| `src/time_seq.rs` (356 L) | timestamp resolution + step alignment | Good; overflow-guarded, oracle-aligned |
| `src/pdp.rs` (629 L) | PDP computation (`compute_pdp_new`, `process_pdp_st`, `simple_update`) | Good; see F5, F6 |
| `src/rra.rs` (523 L) | CDP consolidation + ring writes | Good; oracle-mirroring, `too_many_arguments` allowed (F7) |
| `src/unknown.rs` (530 L) | UNKNOWN decision table | Good; see F5 |
| `src/update.rs` (1 165 L) | orchestration + in-memory patch + atomic write | Good; see F1 |

Layering is acyclic: `api`/`error` ← `format` ← `reader` ← {`time_seq`, `pdp`, `rra`,
`unknown`} ← `update` ← `lib`. No module reaches into another's private state; the only
shared mutable pattern is the `[f64; 10]` scratch array, whose indices are named constants
in `format.rs` (`PDP_UNKN_SEC_CNT`, `CDP_VAL`, …), which keeps the union-member semantics
explicit.

## Findings and possible improvements

None of these is a defect that breaks the current contract; each is argued with cost and
benefit. Priorities: F1/F6 medium, the rest low or informational.

### F1 — Duplicated atomic-write logic between `create` and `update` (medium)

`src/lib.rs:289-315` (`write_image_atomic`, with its own inline temp-name logic and a
`static COUNTER`) and `src/update.rs:376-446` (`temp_path_for` + `write_bytes_atomic_with`,
with its own `static COUNTER` and an injectable opener) implement the same
temp-file-in-same-dir + `rename` + cleanup-on-error pattern twice. Consequences: the two
paths can drift (they already differ: `update` fsyncs before the rename per ADR-018,
`create` does not), and `create` cannot be fault-injected per phase the way `update` is.

*Improvement:* extract one shared `atomic` helper (temp path + injectable opener + write +
optional fsync + rename + cleanup) used by both `create` and `update`, and fsync in
`create` too for a uniform durability story. *Cost:* small, mechanical refactor; both paths
already have unit tests that would keep guarding behavior. *Benefit:* a single integrity
guarantee, one temp-naming scheme, no drift.

### F2 — Legacy P02 skeleton API still public and stringly typed (low)

`SkeletonSpec` / `write_skeleton` / `skeleton_len` (`src/lib.rs:63-160`) are `pub` and take
`ds_type: &'static str` / `rra_cf: &'static str`. This is the P02 prototype surface; the
production API is `create(&CreateSpec)` (ADR-008, "API 100 % typée"). The stringly-typed
fields contradict the crate's own ADR-008 principle, and the function duplicates `create`.
Integration tests still use `write_skeleton`/`skeleton_len` (p02, p40), so it cannot simply
be deleted.

*Improvement:* mark the trio `#[doc(hidden)]` (or move them behind a `testing` feature) and
document them as the legacy low-level writer; long term, route tests through `create`.
*Cost:* none functionally. *Benefit:* the public contract matches ADR-008 exactly.

### F3 — Public surface wider than the intended contract (low)

`src/lib.rs:20-45` exposes the engine modules (`pub mod pdp/rra/time_seq/unknown/reader/
update`) and re-exports their internals (`compute_pdp_new`, `process_pdp_st`, `update_cdp`,
`classify_pdp`, `FileLayout`, `RRD_MAGIC`, …). The integration tests only need
`create`, `update`, `write_skeleton`, `skeleton_len`, `RrdState`, `resolve_update_time`,
the spec types, `Error`, `UpdateValue`, `MAX_FILE_SIZE` (verified by grepping
`tests/integration/`). Everything else widens the semver surface without a consumer.

*Improvement:* make the engine modules `pub(crate)` and re-export only the intended
contract. *Cost:* breaking API change (V2), plus moving the few items the integration tests
use. *Benefit:* a small, stable public API, matching ADR-008's intent.

### F4 — `Error::InvalidSpec` is overloaded (low)

`InvalidSpec` is returned for spec validation (`src/api.rs`), but also for a wrong update
value count (`src/update.rs:147`), an unusable target path (`src/lib.rs:296`,
`src/update.rs:383`), and internal "does not fit in a native ulong/time_t" invariants
(`src/update.rs:262-285`, `poke_ulong`/`poke_time_t`). The last group is not a caller-spec
problem at all.

*Improvement:* split into `InvalidInput` (caller input) and an internal/invariant variant.
*Cost:* breaking change; defer to V2. *Benefit:* callers can distinguish "your spec is wrong"
from "internal invariant".

### F5 — UNKNOWN decision logic implemented twice (low)

`src/unknown.rs:66-110` (`classify_pdp`) claims to be "the single source of truth" for the
UNKNOWN decision table, but `src/pdp.rs:96-145` (`compute_pdp_new`) re-implements the same
branches to produce the value. Two implementations of one decision table can drift (the
NaN-rate handling already differs structurally: `classify_pdp` maps a NaN rate to
`OutOfBounds`, `compute_pdp_new` skips the bounds check when the rate is NaN — same
outcome today, different shape).

*Improvement:* make `compute_pdp_new` delegate the classification to `classify_pdp` (or
share one helper). *Cost:* touching oracle-mirroring code; the P50 differential suite is the
safety net. *Benefit:* one decision table, no drift.

### F6 — Possible oracle divergence on non-finite `last_ds` values (medium, needs a test)

`strtod_prefix` (`src/pdp.rs:53-90`) parses only decimal notation. C `strtod` — which the
oracle uses on `last_ds` — also accepts `inf`, `infinity`, `nan(...)` and hex floats. Our
`format_last_ds` (`src/pdp.rs:44-49`) stores Rust's `Display` form, which prints `inf`/`NaN`
for non-finite values. So a DERIVE update following a submitted `Value(f64::INFINITY)` (or
`NaN`) would parse `last_ds` as `0.0` here but as `inf`/`NaN` in the oracle, producing a
different `pdp_new`. The P50 corpus does not appear to cover non-finite submissions.

*Improvement:* extend `strtod_prefix` with `inf`/`infinity`/`nan` (and hex) handling, and
add a differential test with non-finite submitted values. *Cost:* small. *Benefit:* closes a
real, if narrow, divergence with the oracle. (If the oracle's own `last_ds` formatting
never produces those strings, the risk is theoretical — worth verifying with one
`rrdtool update` probe.)

### F7 — Two `#[allow(clippy::too_many_arguments)]` (informational)

`src/pdp.rs:154` (`process_pdp_st`, 9 args) and `src/rra.rs:177` (`update_cdp`, 8 args).
Justified: the signatures mirror the oracle's functions one-to-one, which is what makes the
branch-by-branch alignment (ADR-020) auditable. A params struct would hide the mapping.
Acceptable as-is.

### F8 — `format.rs` is large (informational)

2 025 lines mixing low-level encode/decode, layout computation and whole-file assembly.
Cohesive (everything is the binary format), so this is a readability note, not a defect. An
optional split (`layout` / `structures` / `image`) could help navigation; low priority.

### F9 — `create` does not fsync before rename (informational, folded into F1)

ADR-018 scopes the fsync guarantee to `update`. `create` swaps atomically but without the
pre-rename fsync (`src/lib.rs:289-315`). Same fix as F1.

## ADR audit

Verdicts on each ADR referenced by the code. "Still best?" is judged against the code as it
stands today (post-P51).

| ADR | Subject | Justified? | Better alternative? | Still best today? |
|---|---|---|---|---|
| ADR-001 | Standard RRD format, `rrdtool` as test-only oracle | Yes — `javascriptrrd` reads raw files; proven by P50/P51 | No: a private format is excluded by the consumer requirement | Yes |
| ADR-002 | Format `0003`, javascriptrrd 2.13, pinned oracle | Yes — versions frozen with the P51 vendored reader | No | Yes |
| ADR-003 | V1 DS types: GAUGE/DERIVE only | Yes — INVENTAIRE_P00 shows only these in RPi-Monitor profiles; extension contract ready (P22) | Supporting COUNTER now would add wrap-around semantics + differential cost with no consumer need | Yes |
| ADR-004 | Disk files only, no `rrdcached` | Yes for V1 | No consumer need | Yes |
| ADR-005 | `FileExists` by default, opt-in overwrite, `CorruptFile` on read | Yes — safe default, explicit replacement; consistently applied (`src/lib.rs:184-186`, `src/reader.rs`) | No | Yes |
| ADR-006 | Linux little-endian only, `compile_error!` on big-endian | Yes — enforced at compile time (`src/lib.rs:12-16`) | No | Yes |
| ADR-007 | armhf/arm64/x86_64, native `long` layout | Yes — handled explicitly via `cfg` (`src/format.rs:31-48`); i686 used only as a measurement proxy (ADR-013) | No | Yes |
| ADR-008 | Pure library, 100 % typed API | Yes — and it is what the integration tests consume | Residual inconsistency: the legacy `write_skeleton`/`SkeletonSpec` surface is stringly typed (F2) | Yes, with F2 as cleanup |
| ADR-009 | Branch coverage on nightly; 32-bit exclusions | Superseded by ADR-013, correctly marked caduque; the nightly-branch rule survives inside ADR-013 | — | Superseded |
| ADR-010 | 2 equivalent mutants (P31 campaign) | Yes — each has a concrete proof | No | Yes |
| ADR-011 | Temporary `allow(dead_code)` on `mod format` | Was justified for P30..P39; **verified removed** (no `allow(dead_code)` remains in `src/`) | — | Retired as planned |
| ADR-012 | 3 equivalent mutants + 32-bit exclusion extension (P30) | Yes — proofs concrete; exclusion part superseded by ADR-013 | — | Yes (mutant proofs) |
| ADR-013 | Combined multi-width coverage metric (x86_64 + i686 proxy) | Yes — reaches 100 % lines/branches with no exclusion | No | Yes |
| ADR-014 | Oracle create-time facts (NaN pattern, heartbeat as ulong, data not double-aligned on armhf, deterministic `cur_row`/`last_up`) | Yes — files byte-identical to the oracle except the two documented deterministic choices | No | Yes |
| ADR-015 | `MAX_FILE_SIZE` = 1 GiB | Yes — largest real profile ~70 KiB; guard rejects absurd specs before I/O (`src/api.rs:330-338`) | A per-call limit could be tighter, but 1 GiB is a sane guard rail | Yes |
| ADR-016 | Equivalent mutant: deleted `"U"` arm in `compute_pdp` | Yes — proof via `"U".parse::<f64>()` → `Err` → NaN | No | Yes |
| ADR-017 | Equivalent mutant: `+`→`-` on `live_head_off + TIME_T_SIZE` | Yes — proof that the overwritten bytes are already zero | No | Yes |
| ADR-018 | `update` integrity: atomic swap, fsync temp, no dir fsync, no lock | Yes — limits documented in `docs/update-integrity.md`; fault-injection tests per phase | Extending the fsync to `create` (F1/F9) would make it uniform | Yes; extend to `create` (F1) |
| ADR-019 | Equivalent mutant: `sync_all` → `Ok(())` (indécidable) | Yes — correctly declared undecidable, durability documented not testable | No | Yes |
| ADR-020 | Align the update engine on oracle rrdtool 1.11.0 | Yes — P50 found real divergences; engine rewritten branch-by-branch; differential suite green | No — this is what makes P50/P51 pass | Yes |
| ADR-021 | P50 campaign: 8 equivalent mutants + 3 timeouts | Yes — each equivalent has a proof; timeouts counted as caught | No | Yes |

No ADR was found unjustified or obsolete-without-successor. The only actionable ADR-level
follow-up is extending ADR-018's fsync to the `create` path (F1/F9).

Mechanical cross-checks on the register itself: ADR-001..ADR-021 are all present in
`prompt-context/decisions.md`, and every `ADR-xxx` referenced in `src/`, `docs/` or
`prompt-context/` resolves to an existing entry — no orphan ADR, no dangling reference.
ADR-009 is correctly marked « Remplacé par ADR-013 » (the nightly-branch rule survives
inside ADR-013), and ADR-011 is retired as planned and verified: `grep -rn
'allow(dead_code)' src/` → no matches. The six mutant-equivalence ADRs
(ADR-010/012/016/017/019/021) each record a distinct proof tied to its campaign — they are
complementary, not redundant.

Two informational observations, no action required:

- **O1:** four comments in `src/` (`src/api.rs:574`, `src/api.rs:600`, `src/format.rs:958`,
  `src/format.rs:1246`) still cite ADR-009 for 32-bit coverage; ADR-009 is superseded, the
  live reference is ADR-013. Cosmetic (code comments only); fix opportunistically if those
  lines are touched.
- **O2:** the six per-campaign equivalent-mutant ADRs could eventually be consolidated into a
  single "equivalent mutants register"; they are kept separate today because each entry is
  tied to a specific campaign report.

## Verification performed for this audit

- Full read of `src/{lib,api,error,format,reader,time_seq,pdp,rra,unknown,update}.rs`,
  `Cargo.toml`, `tests/integration/main.rs` and the integration-test imports.
- `grep -rn unsafe src/` → no matches.
- `unwrap()`/`expect()` line-level check against each file's `#[cfg(test)]` boundary → zero
  in production code (only `unwrap_or_else` with fallback at `src/format.rs:786`).
- `grep -rn 'allow(dead_code)' src/` → no matches (ADR-011 retired as planned); only two
  `#[allow(clippy::too_many_arguments)]` (F7).
- `git status` clean before and after the audit: no source file modified.
- Post-audit gates re-run: `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
  `cargo test` — all green (the audit changed no code, so this confirms no accidental edit).

## Second pass — focused re-audit (defensive code & irregular frame timing)

Scope: re-read of the create/update path (`src/time_seq.rs`, `src/pdp.rs`, `src/rra.rs`,
`src/unknown.rs`, `src/update.rs`, `src/reader.rs`, `src/lib.rs`, `src/api.rs`,
`src/format.rs`) with two targets: (1) defensive code for states that cannot occur,
(2) correctness of `create`/`update` when update timestamps are **not cadenced** on the
base step. Evidence beyond code reading: the P50 differential suite re-run
(`cargo test --test integration p50_differential` → 14/14 ok) and one extra ad-hoc
differential probe against the `rrdtool` 1.11.0 oracle (see F13). Still read-only on
`src/` and `tests/`; only this report was extended.

### F10 — Defensive guards for impossible states (low)

Several sites guard conditions that are provably impossible in production. None is a
bug and each is cheap, but they are dead defensive branches; the project rules (no dead
paths, 100 % mutation discipline) prefer these expressed as documented invariants or
`debug_assert!`:

- `src/time_seq.rs:105-118` — the `pdp_step == 0` guard is commented "guaranteed by
  RrdState validation (P40) … we guard anyway"; unreachable in production
  (`RrdState::from_bytes` rejects `pdp_step == 0` at `src/reader.rs:134`), reachable only
  from the unit test that calls `resolve_update_time` directly with `0`.
- `src/time_seq.rs:66-81` — `Timestamp::Now` pre-epoch clock fallback `.unwrap_or(0)`
  ("never happens in practice").
- `src/lib.rs:173-179` — `create`'s `Timestamp::Now`: `map_or(0, …)` plus
  `i64::try_from(d.as_secs()).unwrap_or(i64::MAX)` (overflow needs ~292 billion years).
- `src/format.rs:784-786` — `FixedStr::new("U").unwrap_or_else(|_| …)`: the constant
  `"U"` cannot fail to fit in `last_ds[30]`; this is the only `unwrap_or_else` in
  production code.
- `src/update.rs:183` — `interval <= 0.0` in the JKammler split: `interval` is
  `resolved.elapsed as f64` with `elapsed > 0` enforced in `resolve_update_time`, and
  `sec_open_pdp = pre_int % step ≤ pre_int ≤ elapsed`, so `interval` stays > 0 after the
  split. Impossible.
- `src/pdp.rs:180,211,215` and `src/rra.rs:71,173` — `.max(0.0)` clamps on `u_cnt` scratch
  values: read from disk as unsigned longs (≥ 0) and only ever assigned non-negative
  values (`post_int.floor()`, `saturating_add`, `0.0`), so the clamp never fires.
- `src/pdp.rs:182` — `saturating_mul(elapsed_pdp_st, pdp_step)` cannot saturate for
  `step ≤ i64::MAX` (`diff_pdp_st ≤ elapsed + step ≤ 2·i64::MAX < u64::MAX`).

Not in this category: `src/reader.rs:147-148`
`usize::try_from(..).unwrap_or(usize::MAX)` — on 32-bit targets that conversion can
genuinely fail, so the fallback is reachable there.

### F11 — Create boundary: non-positive `start` is accepted, and the docs say otherwise (low)

`CreateSpec::validate` (`src/api.rs:272-277`) only checks `fits_time_t`, so on 64-bit
`Timestamp::At(0)` and negative starts pass (a unit test asserts `last_up == 0` is
written, `src/lib.rs:510`). But `docs/differential-tests.md` "Accepted differences"
item 4 (line 78) claims "the oracle stores 0; the crate rejects a non-positive start" —
stale on both clauses: ADR-014 item 6 documents (and we re-verified with
`rrdtool create --start 0` → `last_update = 1796425200`, `--start -105` → silently
replaced by now) that the oracle CLI uses *now* even with `--start 0`, and the crate
writes `spec.start` as-is. For a negative `start`, `build_image` (`src/lib.rs:261`)
computes `pdp_unkn_sec = (last_up as u64) % step` (unsigned wrap); the oracle CLI can
never produce a negative `last_up`, so that path has no oracle-verified counterpart.
Suggested: either reject `start <= 0` (matching the documented intent) or declare
negative starts out of the verified perimeter — and fix the stale line in
`docs/differential-tests.md` either way.

### F12 — No upper sanity bound on `step` beyond the native width (informational)

On 64-bit, `fits_ulong(step, 8)` accepts up to `u64::MAX`, and `resolve_update_time`
casts `pdp_step as i64` (`src/time_seq.rs:121`), which wraps for `step > i64::MAX`. No
panic occurs (`step == 0` is the only division hazard and is guarded), but results for
such absurd steps are wrap-defined and have no oracle parity coverage. Bounding `step`
to `i64::MAX as u64` (the oracle's update math uses `pdp_step` as a signed long) would
close it.

### F13 — Irregular (non-cadenced) frame timing: no divergence found

Beyond code reading, two pieces of execution evidence:

- P50 differential suite re-run green: `cargo test --test integration p50_differential`
  → 14/14 ok (covers non-aligned base, sub-step updates, multi-step time jumps, ring
  wrap-around, `U`, heartbeat and min/max boundaries).
- Extra ad-hoc differential probe run for this pass: base `1_699_999_987` (not a
  multiple of step 10), 2 DS (`GAUGE` + `DERIVE` with `min=0`), 4 RRAs (`AVERAGE`
  pdp_cnt 1 and 3, `MAX` 6, `LAST` 2), irregular update sequence `+3, +9, +11(U), +26,
  +27, +58, +100, +101(U), +250, +900` (the last one beyond the 600 s heartbeat).
  Result: `rrdtool info` identical (after the documented filename/`cur_row`
  normalization) and `rrdtool fetch` identical at resolutions 10/20/30/60 s — 0 diffs
  over 101/101/34/17 rows.

The JKammler proportional split of the leftmost open PDP, the `pre_int`/`post_int`
decomposition, `simple_update` accumulation within a step, and the ring writes all
behave oracle-identically when frames do not arrive on step boundaries.

