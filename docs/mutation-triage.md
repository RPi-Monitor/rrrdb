# Mutation triage registry

Every surviving or timed-out mutant reported by `cargo-mutants` must be killed
by a test or recorded here with an explicit proof. The gate
[`scripts/check-mutant-triage.sh`](../scripts/check-mutant-triage.sh) matches
each `missed.txt` or `timeout.txt` entry in the tables under **Equivalent
mutants** and **Timeouts** against this registry. The policy is defined in
[`testing-strategy.md`](testing-strategy.md) §7.

Matching uses a line-stable key: the file path (from the `###` file heading)
plus the exact `cargo-mutants` mutation description — the part after its
`file:line:col: ` prefix — written in backticks in the `Mutation` column. Line
and column numbers are not part of the key, so shifting source lines without
changing the mutation preserves triage. Matching is exact per file and
description, never a substring or prefix: a key cannot satisfy another
mutation. The `Count` column records how many identical occurrences are
triaged; an extra occurrence is reported as untriaged. A pipe inside a mutation
description is written `\|` in the Markdown table.

## Equivalent mutants

An equivalent mutant changes no observable behaviour of the tested contract.
The proof must cover every supported target width when the mutation is
width-dependent.

### `src/format.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace >> with << in AlignedReader<'a>::read_time_t` | 1 | On the 64-bit mutation target `TIME_T_SIZE == 8`, so `shift = 64 - 8*8 = 0` and both shifts in `((acc << shift) as i64) >> shift` are the identity. The 32-bit path (`shift = 32`) is not equivalent; it is killed directly by the scoped i686 campaign (`scripts/run-mutants-i686.sh`, [`testing-strategy.md`](testing-strategy.md) §6). |
| `replace << with >> in AlignedReader<'a>::read_time_t` | 1 | Same 64-bit `shift = 0` identity as above; the 32-bit path (`shift = 32`) is killed directly by the scoped i686 campaign (`scripts/run-mutants-i686.sh`, [`testing-strategy.md`](testing-strategy.md) §6). |
| `replace * with +` | 1 | In `RraDef::ENCODED_LEN`, `2 * ULONG_SIZE` → `2 + ULONG_SIZE`; the difference is absorbed by the enclosing `align_up(..., DOUBLE_ALIGN)`: 64-bit `align_up(24+16,8) = align_up(24+10,8) = 40`; 32-bit `align_up(20+8,8) = align_up(20+6,8) = 32`. The constant is identical on both widths. |

### `src/lib.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace * with + in build_image` | 1 | In `build_image`, `ds_cnt * rra_cnt` → `ds_cnt + rra_cnt`: the value only feeds `Vec::with_capacity`; the real length is fixed by the following `push` loop. No byte, field or error changes. |
| `replace * with / in build_image` | 1 | In `build_image`, `ds_cnt * rra_cnt` → `ds_cnt / rra_cnt`: the value only feeds `Vec::with_capacity`; the real length is fixed by the following `push` loop. No byte, field or error changes. |

### `src/api.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace DsType::is_supported -> bool with true` | 1 | `DsType` has exactly the seven variants listed in the `matches!` and is not `#[non_exhaustive]`, so the original expression is always `true` and the mutated function has identical behaviour for every possible value. |

### `src/pdp.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace < with <= in oracle_strtod` | 1 | The branch is inside `if n & 1 != 0`, where `n = exponent.unsigned_abs()`. When `exponent == 0`, `n == 0` and the enclosing `while n != 0` loop body never executes, so the `<=` branch is unreachable; for every reachable `exponent` the condition is unchanged. |

### `src/atomic.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace <impl SyncWrite for std::fs::File>::sync_all -> io::Result<()> with Ok(())` | 1 | Only the emission of the `fsync` syscall changes. Return values, written bytes, error propagation and rename behaviour are identical in the test environment, where `sync_all` succeeds. The durability guarantee is documented in [`update-integrity.md`](update-integrity.md) and cannot be asserted by a portable test. |

### `src/rra.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace > with >= in initialize_cdp_val` | 1 | When both operands are equal, both branches of the ternary return the same value, so the resulting state is indistinguishable. |
| `replace < with <= in initialize_cdp_val` | 1 | When both operands are equal, both branches of the ternary return the same value, so the resulting state is indistinguishable. |
| `replace < with <= in calculate_cdp_val` | 1 | When both operands are equal, both branches of the ternary return the same value, so the resulting state is indistinguishable. |
| `replace > with >= in calculate_cdp_val` | 1 | When both operands are equal, both branches of the ternary return the same value, so the resulting state is indistinguishable. |
| `replace > with >= in set_bulk_values` | 1 | At `elapsed_pdp_st == 2`, `reset_cdp` (primary = secondary = `pdp_temp`) and `update_aberrant_cdps` (primary = secondary = `pdp_temp` because elapsed == 2) produce the same state. |

## Timeouts

Timeouts are detected mutants: the test suite fails by exceeding the
20-second `cargo-mutants` timeout, not by an assertion. They are counted in
the mutation score as killed.

### `src/pdp.rs`

| Mutation | Count | Proof |
| :--- | ---: | :--- |
| `replace += with *= in parse_last_ds` | 2 | `i += 1` → `i *= 1` in both loops: the loop never advances, so the parser loops forever. |
| `replace += with *= in oracle_strtod` | 4 | `p += 1` → `p *= 1` in the four scanning loops: `p` stays `0`, so the whitespace/digit/exponent scanning loop never advances and the parser loops forever. |
| `replace != with == in oracle_strtod` | 1 | `n != 0` → `n == 0`: for `exponent == 0` (`n == 0`, e.g. `"42"`), the scaling loop never terminates (`n >>= 1` keeps zero), so the parser loops forever. |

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
(the same 13 equivalents, matched by line-stable keys); its 7 timeouts are
the documented looping mutants. Both 2026-12-25 campaigns reach their
effective-score ceilings with those entries.

Targeted campaigns and the scoped i686 campaign (`src/format.rs`) are reported
in the corresponding ticket. The final full campaign before the reproducible
build refreshes this table; the line-stable registry entries above remain
valid when source line numbers shift.
