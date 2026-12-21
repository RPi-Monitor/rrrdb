# Oracle compatibility notes

RRDtool 1.11.0 (Debian `librrds-perl` build, compiled 2026-08-08) is the test
oracle. This file records behaviours verified against it that are not
architectural decisions; the decisions live in [`docs/adr/`](adr/) and the
differential protocol in [`docs/differential-tests.md`](differential-tests.md).

## Data source type semantics

The verified PDP semantics, on-disk storage and reader behaviour for all
seven RRDtool data source types (`GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`,
`COUNTER`, `DCOUNTER`, `COMPUTE`) are documented in
[`docs/ds-types.md`](ds-types.md). That document supersedes the indicative
table previously present in `src/api.rs` (P22), which contained an
inaccuracy on `ABSOLUTE` (it is `v / Δt`, not `(v − v_prev) / Δt`).

## Binary layout

Verified by byte-for-byte comparison with
`rrdtool create --step 10 --start 0 DS:value:GAUGE:600:U:U RRA:AVERAGE:0.5:1:10`
on x86_64 and armhf:

- `ds_def.par[0]` (heartbeat) is a native `unsigned long`, not a double. The
  `unival` union occupies 8 bytes even when the `ulong` is 4 bytes wide, with
  explicit padding after the heartbeat.
- Unknown values use the negative quiet NaN bit pattern
  `0xFFF8_0000_0000_0000`, not `f64::NAN` (`0x7FF8_...`). This applies to
  min/max bounds, `pdp_prep.value`, `cdp_prep.value` and the data section.
- `pdp_prep.scratch[0]` is `unknown_sec` (an integer), `scratch[1]` is the
  value (a double). At create: `last_ds = "U"`, `scratch[0] = 0`,
  `scratch[1] = NaN`.
- `cdp_prep.scratch[0]` (value) is NaN at create.
- The data section is **not** double-aligned on 32-bit targets
  (`header_size = 556`, `556 % 8 == 4`): doubles are written back to back with
  `ulong` alignment only. On 64-bit targets every offset is already a multiple
  of 8.
- The oracle draws `rra_ptr.cur_row` randomly per RRA (`rand() % rows`) and
  stores `last_up = now` even for `--start 0`. The crate randomizes `cur_row`
  too (ADR-023) and matches the non-positive-start rule below.

## `last_ds` parser (`rrd_diff.c`)

The oracle reads `last_ds` as the first contiguous run of ASCII digits with a
sign flag, not with `strtod`:

- `x42` → 42, `.5` → 5, `1.5` → 1, `0x1p3` → 0, `x-3` → -3;
- a string without digits (`inf`, `nan`, `U`, empty) → NaN;
- `-42` is parsed as -42; two negative readings keep a negative difference
  (`-42` then `-10` → 32);
- mixed signs (`a_neg + b_neg == 1`) → NaN;
- `-0` is preserved.

The crate reproduces this parser (`parse_last_ds` / `derive_diff`) and rejects
non-finite, non-integer or 29+-character DERIVE readings at `update` time
instead of reproducing the oracle CLI's silent 29-character truncation
(ADR-032; accepted difference documented in `docs/differential-tests.md`).

## Non-positive `start`

The oracle CLI replaces any non-positive `--start` with "now": `--start 0` and
`--start -105` both produce `last_update = now`. The crate matches this in
`create`: `Timestamp::At(t)` with `t <= 0` behaves as `Timestamp::Now`.
This is not an accepted difference.

## Pre-epoch timestamps

A foreign RRD file may have a negative `last_up`. `calculate_elapsed_steps`
uses native C unsigned arithmetic: `last_up % pdp_step`, the boundary
subtraction and the step index wrap modulo 2^N, then the result is
reinterpreted as a native signed `long` for `pre_int`. The crate reproduces
this with native-width `usize` arithmetic, `wrapping_sub` and signed
reinterpretation (ADR-0020). Differential tests seed foreign files with
`last_up = -15` and update at `-5` and `+5`; absolute pre-epoch CLI updates
use at-style calendar expressions (`00:00 01.01.70-5s@42`) with `TZ=UTC`
because numeric negative CLI timestamps are relative to `now`.
