# Oracle compatibility notes

RRDtool 1.11.0 (Debian `librrds-perl` build, compiled 2026-08-08) is the test
oracle. This file records behaviours verified against it that are not
architectural decisions; the decisions live in [`docs/adr/`](adr/) and the
differential protocol in [`docs/differential-tests.md`](differential-tests.md).

## Data source type semantics

The verified PDP semantics, on-disk storage and reader behaviour for all
seven RRDtool data source types (`GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`,
`COUNTER`, `DCOUNTER`, `COMPUTE`) are documented in
[`docs/ds-types.md`](ds-types.md). That document and the frozen `DsType`
semantics table in `src/api.rs` are the reference contract.

## `COUNTER` overflow catcher

RRDtool 1.11.0 `update_pdp_prep` (`rrd_update.c`) computes the difference with
`rrd_diff`; if it is negative, it adds `4294967295.0` (`2^32 - 1`); if it is
still negative, it adds `18446744069414584320.0` (`2^64 - 2^32`) — a total
adjustment of `2^64 - 1`. All operations are `f64` in that exact order. There
is no reset-to-NaN branch: a decrease larger than both adjustments leaves a
negative difference, which is accepted unless min/max bounds reject the
negative rate. Verified against the oracle by
`counter_32bit_wrap_matches_oracle`,
`counter_64bit_wrap_and_large_decrease_match_oracle`, and
`counter_bounds_match_oracle` in `tests/integration/p50_differential.rs`.

## Binary layout

For `COMPUTE`, RRDtool stores RPN nodes in the existing `ds_def.par` union:
one opcode byte, a padding byte, and a little-endian `short` operand per node.
The fixed area holds 19 instruction nodes and an `OP_END` node (opcode 32),
with no change to the DS definition or header size. Verified operator codes
used by this crate are `NUMBER=0`, `VARIABLE=1`, `ADD=8`, `SUB=10`, `MUL=11`,
`DIV=12`, `GT=22`, `IF=25`, `UN=31`, `END=32`. RRDtool resolves source
references by DS index and only accepts references to earlier data sources.
`IF` selects its false branch for zero or unknown conditions; `UN` returns 1
for an unknown value and 0 otherwise. Arithmetic and comparison propagate
unknown values. `PREV`, `TIME` and `LTIME` are not accepted in COMPUTE
programs.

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
non-finite, non-integer or 29+-character DERIVE and COUNTER readings at
`update` time instead of reproducing the oracle CLI's silent 29-character
truncation. `DCOUNTER` and `DDERIVE` accept fractional and non-finite readings
but reject a canonical decimal form longer than 29 characters; see ADR-032 and
the accepted difference documented in `docs/differential-tests.md`.

## Double-reading parser and format version `0005`

`DCOUNTER` and `DDERIVE` do **not** use `rrd_diff`; RRDtool uses its double
parser. An unreadable non-`U` stored `last_ds` makes RRDtool reject the update
for either type; the crate matches this. The verified `rrd_strtod` /
`rrd_strtodbl` behaviour (`rrd_strtod.c`) is:

- leading ASCII whitespace (`space`, `\t`, `\n`, `\v`, `\f`, `\r`) and an
  optional `+`/`-` sign are skipped;
- digits are accumulated in `f64` (`number = number * 10 + digit`), the
  fractional part extends the digit run and subtracts its digit count from
  the decimal exponent, and `e`/`E` exponents scale by repeated squaring
  (`10`, `100`, `10000`, ...); an exponent outside `[-1021, 1024]` returns
  early without setting `endptr`, so `rrd_strtodbl` reports failure;
- a token with no digits is retried as a special prefix: `-nan` (negative
  quiet NaN), `nan` (positive NaN), `inf` (`+∞`) and `-inf` (`-∞`), matched
  case-insensitively at the start of the string (`nanfoo` and `Infinity` are
  accepted); `+inf` is rejected;
- a numeric conversion must consume the whole token (trailing whitespace or
  bytes are rejected), and a token starting with `U` is handled as unknown
  before parsing.

The naive digit accumulation differs from a correctly rounded parser for
several canonical decimal tokens, e.g. `123456789.12345679`,
`1152921504606846000`, `18014398509481996` and
`0.00000000000000000001`. The crate reproduces the oracle parser
(`oracle_strtod` / `parse_special` / `parse_oracle_double`) and reparses the
canonical decimal token of each typed `f64` reading, so the stored `last_ds`
and PDP values match the oracle for these precision-loss boundaries.
`DCOUNTER` resets on direction reversal (`(new > 0 && old > new) ||
(new < 0 && new > old)` → unknown), while crossing or reaching zero is a
normal signed difference. `DDERIVE` always uses the signed double difference
`new - old`, so fractional and negative rates are preserved.

RRDtool 1.11.0 `rrd_create.c` stamps any file containing `DCOUNTER` or
`DDERIVE` as format version `0005` (`RRD_VERSION5`); the on-disk layout is
identical to version `0003` (`rrd_open.c` only branches on versions below
`0003` and rejects versions above `0005`). The crate's `create` writes `0005`
when at least one DS is `DCOUNTER` or `DDERIVE`, and `0003` otherwise,
matching the oracle (ADR-0001, ADR-0002). The vendored `javascriptrrd`
accepts `0003` but rejects `0005`, so `DCOUNTER`/`DDERIVE` files are outside
its compatibility perimeter. Read and update accept both `0003` and `0005`
files (including legacy/foreign `0003` files containing `DCOUNTER` or
`DDERIVE`), and `update` preserves the version header, matching the oracle.
Differential tests compare `rrd_version` exactly for all scenarios.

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
reinterpretation. Differential tests seed foreign files with
`last_up = -15` and update at `-5` and `+5`; absolute pre-epoch CLI updates
use at-style calendar expressions (`00:00 01.01.70-5s@42`) with `TZ=UTC`
because numeric negative CLI timestamps are relative to `now`.
