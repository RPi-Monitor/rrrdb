# Differential tests against the RRDtool oracle (P50)

This document describes the systematic differential test suite
(`tests/integration/p50_differential.rs`) and the protocol used to compare
the crate with the reference implementation.

## Oracle

- **RRDtool 1.11.0** (Debian package `librrds-perl`, compiled 2026-08-08),
  driven through its CLI (`rrdtool create` / `update` / `info` / `fetch`).
- The oracle is used **only in tests**, never in production code.
- The suite is skipped on the i686 measurement proxy
  (`#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]`),
  which has no `rrdtool` binary.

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
     compared with NaN equality and a 1e-9 epsilon;
   - for invalid inputs, rejection parity (both sides must reject).

### Normalization of `rrdtool info`

Two fields are non-deterministic or intentionally different and are
stripped before comparison:

- `filename = ...` (path differs between the two files);
- `rra[N].cur_row = ...` (see accepted differences below).

Decimal commas (FR locale) are normalized to dots before comparison.

## Mandatory cases (PLAN.md P50)

| Case | Test |
| :--- | :--- |
| Creation of each supported profile | `create_each_rra_family_matches_oracle_info`, `create_full_rpi_monitor_profile_matches_oracle_info`, `create_derive_with_min_matches_oracle_info` |
| First updates | `first_updates_match_oracle`, `first_update_derive_matches_oracle` |
| Multiple data sources | `multi_ds_matches_oracle` (GAUGE + DERIVE, 2 RRAs, multi-column fetch) |
| Unknown values | `unknown_values_match_oracle` |
| Heartbeat, min/max, time boundaries | `heartbeat_min_max_and_boundaries_match_oracle`, `non_aligned_base_matches_oracle` |
| Multiple RRAs and ring rotation | `multi_rra_ring_rotation_and_time_jump_match_oracle`, `full_profile_updates_match_oracle` |
| Invalid inputs and existing file | `invalid_updates_rejected_by_both`, `invalid_create_rejected_by_both`, `create_on_existing_file_parity` |

The five RRA families are the RPi-Monitor profiles:
`(pdp_cnt, rows)` = (1, 8640), (6, 2880), (60, 2016), (180, 1488),
(360, 8784), all `AVERAGE` with `xff = 0.5`, `step = 10`, heartbeat 600.

## Accepted differences

Every remaining difference between the crate and the oracle is listed
here; each one is an explicit, documented decision (see
`prompt-context/decisions.md`):

1. **`cur_row` at create time**: the oracle picks a random starting row
   (`rand() % rows`); the crate's `create` does the same since P64 A17
   (ADR-023) — both are random, so no systematic discriminator remains.
   The exact values still differ between the two files of a pair, so the
   `cur_row` lines are stripped from the `info` comparison. This only
   changes which physical row holds the oldest data, not the observable
   time series: `rrdtool fetch` and `rrdtool dump` rotate the ring by
   `cur_row`, so both files present the same chronological data.
2. **`rrdtool create` on an existing file silently overwrites it**; the
   crate returns `Error::FileExists` unless `overwrite = true` (ADR-005).
   Verified by `create_on_existing_file_parity`.
3. **`Timestamp::Now` uses whole seconds** (`last_up_usec = 0`); the oracle
   CLI also truncates to seconds. Sub-second updates are not part of the
   supported perimeter.
4. **DERIVE `last_ds` longer than 29 characters**: the oracle CLI accepts a
   30+ digit integer, stores only its first 29 characters in the fixed
   `last_ds` field, and the next difference is computed from that truncated
   baseline (silent data corruption). The crate rejects such a reading with
   `Error::InvalidSpec` (P102, option A) instead of reproducing the
   truncation. Values that fit the field are byte- and value-identical to the
   oracle.
5. **DERIVE readings are canonicalized by the typed `f64` API**: a reading is
   stored as its shortest round-trip decimal (`7`, `-7`,
   `10000000000000000000000000000`), while the oracle CLI stores the submitted
   token verbatim (`007`, `-007`, ...). Rates and subsequent differences are
   identical (`rrd_diff` ignores leading zeros and keeps the same sign), but
   `rrdtool info`/`dump` show a different `last_ds` *text* for non-canonical
   oracle tokens. Exact integers above 2^53 are not representable as `f64`
   and are likewise outside the typed API's domain. This is an API
   expressiveness limit, not a behaviour difference for values the API can
   represent.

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

`calculate_elapsed_steps` uses native `unsigned long` arithmetic (C usual
conversions): `last_up % pdp_step`, the boundary subtraction and the step
index therefore wrap modulo 2^N for pre-epoch (negative) `last_up` values,
while `(long) occu_pdp_st - last_up` is evaluated as signed native `long`.
The crate reproduces these semantics on both 64-bit and 32-bit targets,
verified by `pre_epoch_foreign_last_up_matches_oracle` on seeded foreign
files (`last_up = -15`, updates at `-5` and `+5`). In the test protocol,
absolute pre-epoch CLI updates use at-style calendar expressions
(`00:00 01.01.70-5s@42` / `00:00 01.01.70+5s@42`) with `TZ=UTC`, because
numeric negative CLI timestamps are relative to `now` and calendar parsing
depends on the local timezone.

The `last_ds` parser mirrors the oracle's `rrd_diff` (`rrd_diff.c`, re-read
in P102): it reads the first contiguous digit run as a signed integer (`x42`
→ 42, `.5` → 5, `1.5` → 1, `0x1p3` → 0, `x-3` → -3) and maps a digit-less
string (`inf`, `nan`, `U`, garbage) to NaN. Two negative readings keep their
sign (`-42` then `-10` → 32); readings of different signs yield NaN, exactly
like `a_neg + b_neg == 1` in `rrd_diff`. Verified by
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
