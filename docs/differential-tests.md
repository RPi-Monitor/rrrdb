# Differential tests against the RRDtool oracle (P50)

This document describes the systematic differential test suite
(`tests/integration/p50_differential.rs`) and the protocol used to compare
the crate with the reference implementation.

## Oracle

- **RRDtool 1.11.0** (Debian package `librrds-perl`, compiled 2026-08-08),
  driven through its CLI (`rrdtool create` / `update` / `info` / `fetch`).
- The oracle is used **only in tests**, never in production code.
- The suite is skipped on the 32-bit i686 target
  (`#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]`),
  which has no `rrdtool` binary.

## Retained data source types

All seven RRDtool DS types (`GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`,
`COUNTER`, `DCOUNTER`, `COMPUTE`) are retained. For each type the suite covers
create, update, read/re-read and comparison of `rrdtool info` and
`rrdtool fetch`; foreign oracle files for every type (including version `0005`
for `DCOUNTER`/`DDERIVE`) are read and updated in
`foreign_oracle_files_are_read_and_updated_for_all_ds_types`. The target
reader behaviour for all seven types is documented in
[`docs/javascriptrrd-compat.md`](javascriptrrd-compat.md) and
[`docs/ds-types.md`](ds-types.md).

## Protocol

For each scenario, the same operation sequence is applied to two files:

1. `rrdtool create` (oracle file) and `rrrdb::create` (crate file) with
   identical parameters (step, start, DS definitions, RRA definitions);
2. the same `update` sequence on both sides (`rrdtool update ts:v...` vs
   `rrrdb::update(path, Timestamp::At(ts), &[...])`);
3. comparison of the observable results:
   - `rrdtool info` on **both** files, normalized (see below), compared
     line by line — this covers header fields, DS definitions, `last_up`,
     `last_ds`, `value`, `unknown_sec`, RRA definitions and the full
     `cdp_prep` scratch state;
   - `rrdtool fetch` on both files at each RRA's resolution
     (`step * pdp_cnt`), parsed into `(timestamp, values[])` rows and
     compared with NaN and infinity equality and a 1e-9 epsilon;
   - for invalid inputs, rejection parity (both sides must reject).

### Normalization of `rrdtool info`

Two fields are non-deterministic or intentionally different and are
stripped before comparison:

- `filename = ...` (path differs between the two files);
- `rra[N].cur_row = ...` (see accepted differences below);
- for `DCOUNTER` and `DDERIVE` scenarios, `rrd_version = ...` (accepted difference
  #6 below; all other scenarios compare it).

Decimal commas (FR locale) are normalized to dots before comparison.

## Mandatory cases

| Case | Test |
| :--- | :--- |
| Creation of each supported profile | `create_each_rra_family_matches_oracle_info`, `create_full_rpi_monitor_profile_matches_oracle_info`, `create_derive_with_min_matches_oracle_info` |
| First updates | `first_updates_match_oracle`, `first_update_derive_matches_oracle` |
| Multiple data sources | `multi_ds_matches_oracle` (GAUGE + DERIVE, 2 RRAs, multi-column fetch) |
| Unknown values | `unknown_values_match_oracle` |
| Heartbeat, min/max, time boundaries | `heartbeat_min_max_and_boundaries_match_oracle`, `non_aligned_base_matches_oracle` |
| Multiple RRAs and ring rotation | `multi_rra_ring_rotation_and_time_jump_match_oracle`, `full_profile_updates_match_oracle` |
| Invalid inputs and existing file | `invalid_updates_rejected_by_both`, `invalid_create_rejected_by_both`, `create_on_existing_file_parity` |
| `DERIVE` first update, `U`, bounds and heartbeat | `first_update_derive_matches_oracle`, `multi_ds_matches_oracle`, `derive_bounds_and_heartbeat_match_oracle` |
| `DERIVE` partial steps and time jump | `derive_partial_steps_and_time_jump_match_oracle` |
| `COUNTER` first update, `U`, bounds and heartbeat | `counter_first_update_matches_oracle`, `counter_interleaved_unknown_matches_oracle`, `counter_bounds_match_oracle`, `counter_heartbeat_exceeded_match_oracle` |
| `COUNTER` 32/64-bit overflow addends and decrease beyond the additive wrap | `counter_32bit_wrap_matches_oracle`, `counter_64bit_wrap_and_large_decrease_match_oracle` |
| `COUNTER` partial steps and time jump | `counter_partial_steps_and_time_jump_match_oracle` |
| `DCOUNTER` direction reversals, zero crossings, bounds and heartbeat | `dcounter_first_update_and_direction_reversals_match_oracle`, `dcounter_bounds_and_heartbeat_match_oracle`, `dcounter_interleaved_unknown_matches_oracle` |
| `DCOUNTER` partial steps and time jump | `dcounter_partial_steps_and_time_jump_match_oracle` |
| `DCOUNTER` values above 2^53, precision loss and 29-char boundary | `dcounter_above_2_53_and_precision_loss_match_oracle`, `dcounter_29_char_boundary_matches_oracle`, `dcounter_overlong_value_rejected_by_crate`, `dcounter_nonfinite_readings_match_oracle` |
| `DCOUNTER` seeded foreign `last_ds` and error parity | `dcounter_seeded_foreign_last_ds_matches_oracle`, `dcounter_unparseable_foreign_last_ds_rejected_by_both`, `dcounter_unparseable_last_ds_skipped_on_u_and_heartbeat_matches_oracle` |
| `DDERIVE` fractional and negative differences, non-finite readings, `U`, bounds, heartbeat and unreadable baseline | `dderive_fractional_negative_and_unknown_match_oracle`, `dderive_nonfinite_readings_match_oracle`, `dderive_bounds_and_heartbeat_match_oracle` |
| `DDERIVE` partial steps and time jump | `dderive_partial_steps_and_time_jump_match_oracle` |
| `DDERIVE` overlong canonical value rejected by crate | `dderive_overlong_value_rejected_by_crate` |
| `ABSOLUTE` first value, decreasing, `U`, bounds and heartbeat | `absolute_first_decreasing_u_and_values_match_oracle`, `absolute_bounds_and_heartbeat_match_oracle` |
| `ABSOLUTE` partial steps, time jump and non-finite readings | `absolute_partial_steps_and_time_jump_match_oracle`, `absolute_nonfinite_readings_match_oracle` |
| `COMPUTE` operators, unknown propagation and named references | `compute_operators_and_unknown_propagation_match_oracle`, `compute_named_references_follow_data_source_order` |
| `COMPUTE` partial steps, operand heartbeat and time jump | `compute_handles_midstep_updates_and_jkammler_split`, `compute_heartbeat_exceeded_and_time_jump_match_oracle` |

The five RRA families are the RPi-Monitor profiles:
`(pdp_cnt, rows)` = (1, 8640), (6, 2880), (60, 2016), (180, 1488),
(360, 8784), all `AVERAGE` with `xff = 0.5`, `step = 10`, heartbeat 600.

## Accepted differences

Every remaining difference between the crate and the oracle is listed
here; each one is an explicit, documented decision (see [`docs/adr/`](adr/)):

1. **`cur_row` at create time**: the oracle picks a random starting row
   (`rand() % rows`); the crate's `create` does the same since P64 A17
   (ADR-023) — both are random, so no systematic discriminator remains.
   The exact values still differ between the two files of a pair, so the
   `cur_row` lines are stripped from the `info` comparison. This only
   changes which physical row holds the oldest data, not the observable
   time series: `rrdtool fetch` and `rrdtool dump` rotate the ring by
   `cur_row`, so both files present the same chronological data.
2. **`rrdtool create` on an existing file silently overwrites it**; the
   crate returns `Error::FileExists` unless `overwrite = true` (ADR-0005).
   Verified by `create_on_existing_file_parity`.
3. **`Timestamp::Now` uses whole seconds** (`last_up_usec = 0`); the oracle
   CLI also truncates to seconds. Sub-second updates are not part of the
   supported perimeter.
4. **`last_ds` longer than 29 characters**: the oracle CLI accepts a 30+
   character token, stores only its first 29 characters in the fixed `last_ds`
   field, and the next update uses that truncated baseline (silent data
   corruption). The crate rejects such a reading with `Error::InvalidSpec`
   (P102, option A) instead of reproducing the truncation. For `DERIVE` /
   `COUNTER` this applies to non-integer, non-finite and over-long integers;
   for `DCOUNTER` and `DDERIVE` it applies when the canonical decimal form of
   the reading exceeds 29 characters (fractional and non-finite canonical
   forms that fit the field are accepted). Values that fit the field are
   byte- and value-identical to the oracle.
5. **Readings are canonicalized by the typed `f64` API**: a reading is stored
   as its shortest round-trip decimal (`7`, `-7`,
   `10000000000000000000000000000`), while the oracle CLI stores the submitted
   token verbatim (`007`, `-007`, ...). For `DERIVE`/`COUNTER`, rates and
   subsequent differences are identical (`rrd_diff` ignores leading zeros and
   keeps the same sign), but `rrdtool info`/`dump` show a different `last_ds`
   *text* for non-canonical oracle tokens. For `DDERIVE`, fractional and
   negative readings use the oracle's double parser; the typed `f64` API still
   stores the shortest round-trip decimal, so textual spellings such as `10.0`
   become `10`. For `DCOUNTER`, the crate reparses
   its canonical decimal with the oracle's naive `rrd_strtod` parser, so
   canonical tokens match the oracle's precision loss exactly; non-canonical
   oracle tokens (extra trailing zeros, exponent spelling, ...) can also
   round differently under that naive parser. Differential tests therefore
   submit canonical decimal tokens. Exact values not representable as `f64`
   are outside the typed API's domain. This is an API expressiveness limit,
   not a behaviour difference for values the API can represent.
6. **Format version of `DCOUNTER`/`DDERIVE` files**: RRDtool 1.11.0
   `rrd_create.c` stamps files containing `DCOUNTER` or `DDERIVE` as version
   `0005`, while the crate writes version `0003` per ADR-0001 and ADR-0002.
   The binary layout is identical (`rrd_open.c` only branches on versions
   below `0003` and rejects versions above `0005`): RRDtool reads, updates
   and fetches crate `0003` `DCOUNTER` and `DDERIVE` files with identical
   results, and the
   vendored `javascriptrrd` accepts `0003` but rejects `0005`. The crate
   accepts foreign `0003` and `0005` files for reading and updating, keeping
   the original version header on update; the differential `info` comparison
   strips `rrd_version` for `DCOUNTER` and `DDERIVE` scenarios only, and
   `foreign_oracle_files_are_read_and_updated_for_all_ds_types` verifies the
   read/update path on oracle `0005` files. All other header fields and the
   full data match.

Non-positive `start` is **not** an accepted difference anymore: since P64
(action D1 impl., REQ-2, decided 2026-12-05), any non-positive `start`
(`Timestamp::At(t)` with `t <= 0`) behaves as `Timestamp::Now` in `create`,
exactly like the oracle CLI (`--start 0` and `--start -105` both yield
`last_update = now`). Verified by `create_start_zero_matches_oracle_now` and
`create_negative_start_matches_oracle_now` in `tests/integration/p50_differential.rs`.

## Engine semantics verified by the differential suite

The update engine was aligned on the rrdtool 1.11.0 oracle
(`rrd_update.c`): PDP steps aligned to absolute epoch multiples of `step`
(`calculate_elapsed_steps`), the JKammler proportional split of the
leftmost open PDP, `pdp_temp = PDP_val / (elapsed_pdp_st*step - unknown_sec
- pre_unknown)`, RRA-major `cdp_prep` indexing (`cdp_idx = rra_idx*ds_cnt +
ds_idx`), `u_cnt` union members stored as native-ulong bits + zero padding,
create-time initialization (`pdp_unkn_sec = last_up % step`,
`cdp_unkn_pdp_cnt = ((last_up - pdp_unkn_sec) % (step*pdp_cnt)) / step`),
min/max bounds checked on the **rate**, heartbeat forcing `last_ds = "U"`,
and the CDP/ring write semantics (`rra_step_cnt` capped at `row_cnt`,
`cur_row` advanced before the write, first row = `CDP_primary_val`, rest =
`CDP_secondary_val`, `pdp_cnt == 1` handled via `reset_cdp` /
`update_aberrant_cdps`).

The native `unsigned long` arithmetic of `calculate_elapsed_steps` for
pre-epoch `last_up` values is documented in
[`oracle-notes.md`](oracle-notes.md), including the at-style UTC protocol
used to seed foreign files. It is verified by
`pre_epoch_foreign_last_up_matches_oracle`.

The `last_ds` parser mirrors the oracle's `rrd_diff` (`rrd_diff.c`, re-read
in P102); its exact semantics are documented in
[`oracle-notes.md`](oracle-notes.md). Verified by
`derive_negative_value_then_update_matches_oracle`,
`derive_negative_same_sign_matches_oracle`,
`derive_mixed_signs_matches_oracle` and
`derive_seeded_foreign_last_ds_matches_oracle` in
`tests/integration/p50_differential.rs`.

For DERIVE readings, the crate applies the oracle CLI's "simple signed
integer" contract (P102, option A): a finite integer whose signed decimal form
fits the 29-character `last_ds` field. Non-integer, non-finite, and over-long
readings are rejected with `Error::InvalidSpec`; `derive_29_digit_integer_matches_oracle`
covers the accepted boundary and `derive_non_integer_values_rejected_by_both`
the rejection parity.

`DERIVE` mirrors the oracle's `DST_DERIVE` branch: the replicated `rrd_diff`
parser computes integer differences, `U` and heartbeat breaks reset the
baseline, and min/max bounds apply to the rate. The suite covers first
update, `U`, bounds, heartbeat boundaries, partial-step JKammler splits and
multi-step time jumps (`first_update_derive_matches_oracle`,
`multi_ds_matches_oracle`, `derive_bounds_and_heartbeat_match_oracle`,
`derive_partial_steps_and_time_jump_match_oracle`).

`COUNTER` mirrors the oracle's `DST_COUNTER` branch: the overflow catcher
is sequential (`diff = new - last`, `+ (2^32 - 1)` if negative, then
`+ (2^64 - 2^32)` if still negative), with no reset-to-NaN branch. The suite
covers first update, `U`, min/max bounds on the rate, heartbeat boundaries,
32-bit and 64-bit overflow addends, a decrease beyond the additive wrap
(negative rate preserved when bounds allow it and rejected when a min bound
rejects it), and partial-step/time-jump updates
(`counter_first_update_matches_oracle`,
`counter_interleaved_unknown_matches_oracle`, `counter_bounds_match_oracle`,
`counter_heartbeat_exceeded_match_oracle`,
`counter_32bit_wrap_matches_oracle`,
`counter_64bit_wrap_and_large_decrease_match_oracle`,
`counter_partial_steps_and_time_jump_match_oracle`).

`DDERIVE` mirrors the oracle's `DST_DDERIVE` branch: fractional and negative
differences use the replicated `rrd_strtod` parser, `U` and heartbeat breaks
reset the baseline, and min/max bounds apply to the rate. The suite covers
those boundaries as well as partial-step JKammler splits, multi-step time
jumps and an unreadable seeded baseline
(`dderive_fractional_negative_and_unknown_match_oracle`,
`dderive_bounds_and_heartbeat_match_oracle`,
`dderive_partial_steps_and_time_jump_match_oracle`).

`DCOUNTER` mirrors the oracle's `DST_DCOUNTER` branch: direction reversal
resets to unknown while zero crossings remain signed differences; both
readings are parsed with the replicated `rrd_strtod` parser. The suite covers
values above 2^53 and precision-loss canonical tokens
(`dcounter_above_2_53_and_precision_loss_match_oracle`), the 29-character
boundary and rejection of over-long canonical values
(`dcounter_29_char_boundary_matches_oracle`,
`dcounter_overlong_value_rejected_by_crate`), seeded foreign `last_ds` strings
including special tokens and unparseable baselines
(`dcounter_seeded_foreign_last_ds_matches_oracle`,
`dcounter_unparseable_foreign_last_ds_rejected_by_both`,
`dcounter_unparseable_last_ds_skipped_on_u_and_heartbeat_matches_oracle`), and
non-finite canonical readings (`dcounter_nonfinite_readings_match_oracle`),
and partial-step/multi-step time-jump updates
(`dcounter_partial_steps_and_time_jump_match_oracle`).

`COMPUTE` compares the stored COMPUTE program's RPN encoding and
updated/fetched values with RRDtool for `+`, `-`, `*`, `/`, `UN`, `GT` and `IF`. It also checks unknown
propagation, zero/equal comparisons, named references, partial-step JKammler
splits, an operand's heartbeat-forced `U`, and multi-step time jumps
(`compute_operators_and_unknown_propagation_match_oracle`,
`compute_named_references_follow_data_source_order`,
`compute_handles_midstep_updates_and_jkammler_split`,
`compute_heartbeat_exceeded_and_time_jump_match_oracle`). The API rejects
invalid stack programs and forward or self references before writing a file.

`ABSOLUTE` mirrors the oracle's `DST_ABSOLUTE` branch (`rate = v / Δt`,
`pdp_new = v`, no baseline needed so `last_ds` is never read back): the suite
compares both `rrdtool info` (including `rrd_version = "0003"`) and
`rrdtool fetch` across first values, decreasing/negative/zero/fractional
readings and `U` before/after
(`absolute_first_decreasing_u_and_values_match_oracle`), rate-based min/max
bounds and heartbeat boundaries
(`absolute_bounds_and_heartbeat_match_oracle`), partial-step JKammler splits
and multi-step time jumps
(`absolute_partial_steps_and_time_jump_match_oracle`), and canonical non-finite
readings (`absolute_nonfinite_readings_match_oracle`).
