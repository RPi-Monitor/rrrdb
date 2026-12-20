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
| `src/format.rs:446` | `AlignedReader::read_time_t`: `<<` → `>>` and `>>` → `<<` in `((acc << shift) as i64) >> shift` | On the 64-bit mutation target `TIME_T_SIZE == 8`, so `shift = 64 - 8*8 = 0` and both shifts are the identity. The 32-bit path (`shift = 32`) is not equivalent; it is killed directly by the scoped i686 campaign (`scripts/run-mutants-i686.sh`, ADR-030). |
| `src/format.rs:687` | `RraDef::ENCODED_LEN`: `2 * ULONG_SIZE` → `2 + ULONG_SIZE` | The difference is absorbed by the enclosing `align_up(..., DOUBLE_ALIGN)`: 64-bit `align_up(24+16,8) = align_up(24+10,8) = 40`; 32-bit `align_up(20+8,8) = align_up(20+6,8) = 32`. The constant is identical on both widths. |

### `src/lib.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/lib.rs:263` | `ds_cnt * rra_cnt` → `ds_cnt + rra_cnt` and → `ds_cnt / rra_cnt` in `build_image` | The value only feeds `Vec::with_capacity`; the real length is fixed by the following `push` loop. No byte, field or error changes. |

### `src/atomic.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/atomic.rs:40` | `SyncWrite for File::sync_all` → `Ok(())` | Only the emission of the `fsync` syscall changes. Return values, written bytes, error propagation and rename behaviour are identical in the test environment, where `sync_all` succeeds. The durability guarantee is documented in [`update-integrity.md`](update-integrity.md) and cannot be asserted by a portable test. |

Retired: the former `src/atomic.rs:151` mutant (`LOCK_EX | LOCK_NB` → `^`)
disappeared when the direct `flock(2)` FFI was replaced by
`std::fs::File::try_lock` (ADR-040).

### `src/update.rs`

| Coordinate | Mutation | Proof |
| :--- | :--- | :--- |
| `src/update.rs:364` | `live_head_off + TIME_T_SIZE` → `live_head_off - TIME_T_SIZE` in `apply_plan_to_bytes` | The minus target is the last `par[9]` of the last `rra_def` (8 bytes before `live_head` on 64-bit, 4 bytes on 32-bit), already `0.0` at create and never modified by an update. Writing zeroes there leaves the bytes unchanged and `last_up_usec` stays `0`. |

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
| `src/pdp.rs:74`, `src/pdp.rs:82` | `i += 1` → `i *= 1` in `parse_last_ds` | The loop never advances, so the parser loops forever. |
| `src/api.rs:282` | `CreateSpec::validate` → `Ok(())` | Invalid specs (`step = 0`, `rows = u64::MAX`, absurd heartbeat) reach `create` / `build_image`; layout computation and allocation become pathologically slow, so the affected tests hit the timeout. There is no portable test that makes this mutant fail quickly without slowing the normal suite. |

## Reference campaigns

| Date | Scope | Generated | Killed | Timeout | Unviable | Equivalents | Effective score |
| :--- | :--- | ---: | ---: | ---: | ---: | ---: | ---: |
| 2026-11-05 | Full (P50 engine) | 638 | — | 3 | — | 8 | 100 % |
| 2026-12-08 | Full (post-wave 2) | 594 | 532 | 2 | 48 | 12 | 534/534 |
| 2026-12-10 | Full (P72) | 594 | 531 | 3 | 48 | 12 | 534/534 |
| 2026-12-13 | Full (post-P102) | 635 | 572 | 2 | 49 | 12 | 574/574 |
| 2026-12-13 | Full (post-P103) | 644 | 579 | 2 | 51 | 12 | 581/581 |

Targeted campaigns and the scoped i686 campaign (`src/format.rs`) are reported
in the corresponding ticket. The final full campaign before the reproducible
build refreshes this table and every coordinate above.
