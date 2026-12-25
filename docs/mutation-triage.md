# Mutation triage registry

Every surviving or timed-out mutant reported by `cargo-mutants` must be killed
by a test or recorded here with an explicit proof. The gate
[`scripts/check-mutant-triage.sh`](../scripts/check-mutant-triage.sh) fails when a
`file:line` reported in `missed.txt` or `timeout.txt` is not referenced in this
file. The policy is defined in
[`testing-strategy.md`](testing-strategy.md) §7.

Coordinates are given as `file:line` (the gate ignores the column). Code moves
shift lines: the full campaign that closes a development wave refreshes every
coordinate below before its report is accepted.

## Equivalent mutants

An equivalent mutant changes no observable behaviour of the tested contract.
The proof must cover every supported target width when the mutation is
width-dependent.

### `src/format.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/format.rs:465` | `AlignedReader::read_time_t`: `<<` → `>>` and `>>` → `<<` in `((acc << shift) as i64) >> shift` | On the 64-bit mutation target `TIME_T_SIZE == 8`, so `shift = 64 - 8*8 = 0` and both shifts are the identity. The 32-bit path (`shift = 32`) is not equivalent; it is killed directly by the scoped i686 campaign (`scripts/run-mutants-i686.sh`, [`testing-strategy.md`](testing-strategy.md) §6). |
| `src/format.rs:765` | `RraDef::ENCODED_LEN`: `2 * ULONG_SIZE` → `2 + ULONG_SIZE` | The difference is absorbed by the enclosing `align_up(..., DOUBLE_ALIGN)`: 64-bit `align_up(24+16,8) = align_up(24+10,8) = 40`; 32-bit `align_up(20+8,8) = align_up(20+6,8) = 32`. The constant is identical on both widths. |

### `src/lib.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/lib.rs:551` | `ds_cnt * rra_cnt` → `ds_cnt + rra_cnt` and → `ds_cnt / rra_cnt` in `build_image` | The value only feeds `Vec::with_capacity`; the real length is fixed by the following `push` loop. No byte, field or error changes. |

### `src/api.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/api.rs:112` | `DsType::is_supported` → `true` | `DsType` has exactly the seven variants listed in the `matches!` and is not `#[non_exhaustive]`, so the original expression is always `true` and the mutated function has identical behaviour for every possible value. |

### `src/pdp.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/pdp.rs:235` | `oracle_strtod`: `exponent < 0` → `exponent <= 0` | The branch is inside `if n & 1 != 0`, where `n = exponent.unsigned_abs()`. When `exponent == 0`, `n == 0` and the enclosing `while n != 0` loop body never executes, so the `<=` branch is unreachable; for every reachable `exponent` the condition is unchanged. |

### `src/atomic.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/atomic.rs:35` | `SyncWrite for File::sync_all` → `Ok(())` | Only the emission of the `fsync` syscall changes. Return values, written bytes, error propagation and rename behaviour are identical in the test environment, where `sync_all` succeeds. The durability guarantee is documented in [`update-integrity.md`](update-integrity.md) and cannot be asserted by a portable test. |

### `src/rra.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/rra.rs:86`, `src/rra.rs:95`, `src/rra.rs:147`, `src/rra.rs:154` | MAX/MIN comparisons `>`/`<` → `>=`/`<=` in `initialize_cdp_val` / `calculate_cdp_val` | When both operands are equal, both branches of the ternary return the same value, so the resulting state is indistinguishable. |
| `src/rra.rs:228` | `elapsed_pdp_st > 2` → `>=` in `set_bulk_values` | At `elapsed_pdp_st == 2`, `reset_cdp` (primary = secondary = `pdp_temp`) and `update_aberrant_cdps` (primary = secondary = `pdp_temp` because elapsed == 2) produce the same state. |

## Timeouts

Timeouts are detected mutants: the test suite fails by exceeding the
20-second `cargo-mutants` timeout, not by an assertion. They are counted in
the mutation score as killed.

| Coordinate | Mutation | Why it times out |
| :--- | :--- | :--- |
| `src/pdp.rs:75`, `src/pdp.rs:83` | `i += 1` → `i *= 1` in `parse_last_ds` | The loop never advances, so the parser loops forever. |
| `src/pdp.rs:161`, `src/pdp.rs:181`, `src/pdp.rs:189`, `src/pdp.rs:218` | `p += 1` → `p *= 1` in `oracle_strtod` | `p` stays `0`, so the whitespace/digit/exponent scanning loop never advances and the parser loops forever. |
| `src/pdp.rs:233` | `n != 0` → `n == 0` in `oracle_strtod` | For `exponent == 0` (`n == 0`, e.g. `"42"`), the scaling loop never terminates (`n >>= 1` keeps zero), so the parser loops forever. |

## Reference campaigns

| Date | Scope | Generated | Killed | Timeout | Unviable | Equivalents | Effective score |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2026-11-05 | Full (P50 engine) | 638 | — | 3 | — | 8 | 100 % |
| 2026-12-08 | Full (post-wave 2) | 594 | 532 | 2 | 48 | 12 | 534/534 |
| 2026-12-10 | Full (P72) | 594 | 531 | 3 | 48 | 12 | 534/534 |
| 2026-12-13 | Full (post-P102) | 635 | 572 | 2 | 49 | 12 | 574/574 |
| 2026-12-13 | Full (post-P103) | 644 | 579 | 2 | 51 | 12 | 581/581 |
| 2026-12-20 | Targeted `src/atomic.rs`, `src/lib.rs`, `src/update.rs` (#3) | 170 | 161 | 0 | 5 | 4 | 165/165 |
| 2026-12-21 | Targeted `src/api.rs`, `src/lib.rs`, `src/pdp.rs`, `src/unknown.rs`, `src/update.rs` (#15) | 462 | 436 | 7 | 15 | 4 | 443/443 |
| 2026-12-21 | Targeted `src/api.rs`, `src/unknown.rs` (#12) | 71 | 65 | 0 | 6 | 0 | 65/65 |
| 2026-12-22 | Focused `DDERIVE` mutations in `src/api.rs`, `src/pdp.rs`, `src/unknown.rs`, `src/update.rs` (#13) | 44 | 41 | 0 | 3 | 0 | 41/41 |
| 2026-12-22 | Focused COMPUTE validation/evaluation mutations in `src/api.rs`, `src/pdp.rs` (#17) | 64 | 62 | 0 | 2 | 0 | 62/62 |
| 2026-12-22 | COMPUTE coverage follow-up mutations in changed lines of `src/api.rs`, `src/lib.rs`, `src/pdp.rs`, `src/reader.rs`, `src/update.rs` (#17) | 32 | 29 | 0 | 3 | 0 | 29/29 |
| 2026-12-22 | Targeted `src/pdp.rs` (#18) | 261 | 247 | 7 | 6 | 1 | 254/254 |
| 2026-12-23 | Full (nightly) | 929 | 856 | 7 | 52 | 14 | 863/863 |
| 2026-12-24 | Full (nightly) | 952 | 875 | 7 | 56 | 13 | 882/883 raw, 883/883 after `d29629f` |
| 2026-12-24 | Scoped i686 `src/format.rs` | 220 | 197 | 0 | 22 | 1 | 197/197 |
| 2026-12-25 | Full (manual, `0fb62d6`) | 952 | 876 | 7 | 56 | 13 | 883/883 |
| 2026-12-25 | Scoped i686 `src/format.rs` (`0fb62d6`) | 220 | 197 | 0 | 22 | 1 | 197/197 |

The 2026-12-24 full campaign had one actionable survivor,
`src/compute.rs:331:44` (`-` → `/` in `ComputeProgram::evaluate`), killed by
the test added in `d29629f` (confirmed by a targeted re-run: 1 caught). The
other 13 missed mutants of that campaign are equivalent and listed above.

The 2026-12-25 full campaign on `0fb62d6` found only equivalent survivors
(the same 13 equivalents, with the shifted coordinates above refreshed); its
7 timeouts are the documented looping mutants. Both 2026-12-25 campaigns
reach their effective-score ceilings once those coordinates are referenced.

Targeted campaigns and the scoped i686 campaign (`src/format.rs`) are reported
in the corresponding ticket. The final full campaign before the reproducible
build refreshes this table and every coordinate above.
