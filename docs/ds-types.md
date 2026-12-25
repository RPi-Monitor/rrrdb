# Data source type semantics (RRDtool 1.11.0 oracle)

This document is the frozen reference for the PDP semantics, on-disk storage,
crate API limits and target reader behaviour of all seven RRDtool data source
types (`GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`, `COUNTER`, `DCOUNTER`,
`COMPUTE`), probed against the RRDtool 1.11.0 oracle (Debian `librrds-perl`
build). The `DsType` API contract in `src/api.rs` carries a frozen PDP
semantics table consistent with this document. Every retained type can be
created, read, updated and re-read with differential proof against `rrdtool`.

All probes use `--step 10` and epoch timestamps around `1700000000`.

## PDP semantics summary

| Type | PDP formula | First value | Decreasing value | Wrap-around | `U` handling |
|---|---|---|---|---|---|
| `GAUGE` | `v` (raw value) | PDP = v | PDP = v (no special case) | n/a | `U` → PDP = U |
| `DERIVE` | `(v − v_prev) / Δt` | PDP = U (no baseline) | negative rate allowed | n/a | `U` breaks baseline chain |
| `ABSOLUTE` | `v / Δt` | PDP = v / Δt | PDP = v / Δt (no special case) | n/a | `U` → PDP = U |
| `DDERIVE` | `(v − v_prev) / Δt` (double) | PDP = U (no baseline) | negative rate allowed | n/a | `U` breaks baseline chain |
| `COUNTER` | `(v − v_prev) / Δt` | PDP = U (no baseline) | additive 32/64-bit overflow adjustment | yes, 32/64-bit | `U` breaks baseline chain |
| `DCOUNTER` | `(v − v_prev) / Δt` (double) | PDP = U (no baseline) | direction reversal → PDP = U (no overflow adjustment) | no | `U` breaks baseline chain |
| `COMPUTE` | COMPUTE program over other DS PDPs | computed from other DS | n/a (derived) | n/a | operator-specific program semantics |

## Crate API contract and limits

All seven types are exposed through [`DsType`](../src/api.rs). Common
input-DS rules:

- DS names are 1..=19 bytes from `[A-Za-z0-9_-]` and unique within the file;
- `heartbeat > 0` and fits the target's native `unsigned long`;
- `min`/`max` are optional and non-NaN; when both are set `min < max`; bounds
  are checked on the computed rate (the raw value for `GAUGE`);
- `update` takes the timestamp strictly after `last_up` and exactly one
  `UpdateValue` per non-`COMPUTE` DS, in file order.

Per-type limits:

| Type | Typed API construction | Update value limits |
|---|---|---|
| `GAUGE` | `DataSourceSpec::input` | any `f64` (`UpdateValue::Value`) |
| `DERIVE` | `DataSourceSpec::input` | finite integer; signed decimal form fits in 29 characters |
| `ABSOLUTE` | `DataSourceSpec::input` | any `f64` |
| `DDERIVE` | `DataSourceSpec::input` | fractional and non-finite allowed; canonical decimal form fits in 29 characters |
| `COUNTER` | `DataSourceSpec::input` | finite integer; signed decimal form fits in 29 characters |
| `DCOUNTER` | `DataSourceSpec::input` | fractional and non-finite allowed; canonical decimal form fits in 29 characters |
| `COMPUTE` | `DataSourceSpec::compute` | no update value |

A `DataSourceSpec::Input` carrying `DsType::Compute` is rejected with
`Error::UnsupportedDsType`. COMPUTE programs contain 1..=19 typed
instructions, use `i16` constants, reference only earlier data sources (whose
on-disk index fits `i16::MAX`), and must leave exactly one value on the program
stack. Holt-Winters CFs are out of scope (see below).

## Per-type details

### `GAUGE`

- **PDP**: the raw value `v` itself. No rate computation.
- **First value**: PDP = v immediately.
- **Decreasing**: no special handling; the value is stored as-is.
- **Min/max bounds**: apply to the raw value `v`.
- **Storage**: `dst[20]` = `"GAUGE"`. `par[0]` = heartbeat (native `unsigned long`),
  `par[2]`/`par[3]` = min/max (doubles).

### `DERIVE`

- **PDP**: `(v − v_prev) / Δt`, where `v_prev` is the previous non-`U` reading.
- **First value**: PDP = U (no previous value to difference against).
  The reading is stored in `last_ds` as a baseline.
- **Decreasing**: allowed; produces a negative rate. The oracle's `rrd_diff`
  parser handles signs (see `docs/oracle-notes.md`).
- **Min/max bounds**: apply to the computed rate `(v − v_prev) / Δt`.
- **`U` handling**: a `U` update sets `last_ds = "U"` and `value = NaN`,
  breaking the baseline chain. The next known value starts a new baseline
  (its PDP is U).
- **Storage**: `dst[20]` = `"DERIVE"`. `last_ds` (30 chars) stores the
  previous reading as a decimal string.

### `ABSOLUTE`

- **PDP**: `v / Δt` — the absolute value divided by the elapsed time.
  **Not** `(v − v_prev) / Δt`.
- **First value**: PDP = v / Δt immediately (no baseline needed).
- **Decreasing**: no special handling; PDP = v / Δt regardless.
- **Min/max bounds**: apply to the computed rate `v / Δt`, not the raw value.
  A raw value of 80 with Δt=10 gives rate 8.0; with max=5 on the rate,
  the PDP is U.
- **`U` handling**: `U` update → PDP = U. The next known value computes
  normally (no baseline chain to break).
- **Storage**: `dst[20]` = `"ABSOLUTE"`. `par[0]` = heartbeat,
  `par[2]`/`par[3]` = min/max.

### `DDERIVE`

- **PDP**: `(v − v_prev) / Δt` in double precision (same formula as `DERIVE`
  but with floating-point readings).
- **First value**: PDP = U (no baseline).
- **Decreasing**: allowed; produces a negative rate.
- **Min/max bounds**: apply to the computed rate.
- **`U` handling**: same as `DERIVE` — breaks the baseline chain.
- **Storage**: `dst[20]` = `"DDERIVE"`. `last_ds` stores the previous
  reading as a decimal string (can contain a decimal point).
- **Parser**: readings and stored baselines use RRDtool's double parser.
  A stored `U` baseline yields an unknown PDP. An unreadable non-`U`
  baseline rejects the update, matching RRDtool.

### `COUNTER`

- **PDP**: `(v − v_prev) / Δt` with the oracle's sequential 32/64-bit
  overflow addends.
- **First value**: PDP = U (no baseline).
- **Decreasing (overflow adjustment)**: RRDtool computes `diff = v − v_prev`
  in `f64`, then if `diff < 0` adds `2^32 − 1`, and if it is still negative
  adds `2^64 − 2^32` (a total adjustment of `2^64 − 1`). Example:
  `v_prev = 4294967200`, `v = 100` (step 10) → rate ≈ 19.5. A decrease larger
  than that total keeps its negative remainder as the difference; it is
  not forced to `U`, and becomes unknown only when min/max bounds reject
  the resulting negative rate.
- **Min/max bounds**: apply to the computed rate.
- **`U` handling**: same as `DERIVE` — breaks the baseline chain.
- **Storage**: `dst[20]` = `"COUNTER"`. `last_ds` stores the previous
  reading as a decimal string.

### `DCOUNTER`

- **PDP**: `(v − v_prev) / Δt` in double precision, **without** overflow
  addends. A signed counter can count up (positive readings increasing) or
  down (negative readings decreasing), but changing direction is a reset.
- **First value**: PDP = U (no baseline).
- **Direction reversal**: if the new reading is positive and below the old
  one (`new > 0 && old > new`), or negative and above the old one
  (`new < 0 && new > old`), the PDP is U. This differs from both `COUNTER`
  (overflow addends) and `DDERIVE` (negative rate allowed). Crossing zero and
  reaching zero are **not** resets: `10 → 0`, `0 → -10`, `-5 → 5` and
  `-10 → 0` all yield the signed difference (and therefore a negative or
  positive rate when bounds allow it).
- **Parser**: both readings go through the oracle's `rrd_strtod` /
  `rrd_strtodbl` double parser, not `rrd_diff` (see `docs/oracle-notes.md`).
  Fractional values, decimal exponents, leading whitespace and the special
  tokens `nan` / `-nan` / `inf` / `-inf` (case-insensitive prefix) are
  accepted; trailing bytes after a numeric conversion are rejected. A stored
  `last_ds` starting with `U` skips parsing and yields PDP = U; any other
  unparseable stored `last_ds` aborts the update, except when the heartbeat is
  exceeded (the oracle forces the baseline to `U` before parsing). The oracle
  parser accumulates digits naively in `f64`, so some canonical decimal tokens
  round differently from Rust's parser (for example `123456789.12345679` and
  large integers above 2^53); the crate reproduces that parser exactly.
- **Min/max bounds**: apply to the computed rate.
- **`U` handling**: same as `DERIVE` — breaks the baseline chain.
- **Storage**: `dst[20]` = `"DCOUNTER"`. `last_ds` stores the previous
  reading as a decimal string (can contain a decimal point). Files containing
  `DCOUNTER` or `DDERIVE` are stamped version `0005` by RRDtool 1.11.0 and by
  the crate (ADR-0001, ADR-0002); the binary layout is identical to version
  `0003`. The vendored `javascriptrrd` accepts `0003` but rejects `0005`.
  Read and update accept both `0003` and `0005` files (including legacy
  `0003` files containing these types), preserving the version header.

### `COMPUTE`

- **PDP**: computed by evaluating the COMPUTE program over the PDPs of other
  data sources in the same file at each step. The COMPUTE DS does not
  receive a value on `update`; its PDPs are derived.
- **Syntax**: `DS:name:COMPUTE:<program>`, where RRDtool parses the program
  using RPN syntax — note: **no** `heartbeat:min:max` fields (unlike other
  types).
- **First value**: computed from the other DS PDPs at each step.
- **Program restrictions**: the typed API supports data-source references,
  integer constants, `+`, `-`, `*`, `/`, `UN`, `GT` and `IF`. `COUNT`,
  `PREV`, `TIME` and `LTIME` are not supported. The COMPUTE program may only
  reference DS defined **before** the COMPUTE DS in the create command.
  Programs contain 1..=19 instructions and must leave exactly one value on
  the program stack. Self references and forward references are rejected.
- **Min/max bounds**: not applicable (no `min:max` fields in the syntax).
  Bounds would apply to the computed PDP if they were set, but the CLI
  syntax does not allow it.
- **`U` handling**: arithmetic and `GT` propagate unknown operands as U;
  `UN` returns 1 for U and 0 otherwise. `IF` treats a U or zero condition as
  false and selects the false branch.
- **Storage**: `dst[20]` = `"COMPUTE"`. The COMPUTE program is encoded as
  RPN nodes in the `par` union of the DS definition (overlapping with the
  heartbeat/min/max fields used by other types). It is exposed by
  `rrdtool info` as `ds[N].cdef = "..."` and by `rrdtool dump` as
  `<cdef>...</cdef>`.
- **Update**: `rrdtool update` accepts values only for non-COMPUTE DS;
  providing a value for a COMPUTE DS is an error ("found extra data").

## On-disk storage

All DS types share the same `ds_def` layout:

```
ds_nam[20]  — data source name
dst[20]     — type name (NUL-padded): "GAUGE", "DERIVE", "ABSOLUTE",
              "DDERIVE", "COUNTER", "DCOUNTER", "COMPUTE"
par[10]     — unival union (80 bytes on 64-bit, 40 on 32-bit)
```

Format version: RRDtool 1.11.0 and the crate stamp a file as `0005` when it
contains at least one `DCOUNTER` or `DDERIVE` data source, and as `0003`
otherwise. Both versions share the layout below. Read and update accept
either version and preserve the existing header.

For non-COMPUTE types, `par` holds:
- `par[0]` (as `unsigned long`): heartbeat
- `par[2]`, `par[3]` (as doubles): min, max

For `COMPUTE`, `par` holds up to 20 compact RPN nodes: each node consists of
an opcode byte, one padding byte, and a little-endian `i16` operand. Nineteen
instruction nodes are followed by `OP_END` (opcode 32); the remaining bytes in
the 80-byte union are zero. The program is retrievable via `rrdtool info`
(`ds[N].cdef`). This representation fits the existing DS definition and adds
no header bytes.

The `pdp_prep` section per DS holds:
- `last_ds[30]` — previous reading as a decimal string (for DERIVE-family
  types); `"U"` after a `U` update or at create.
- `scratch[0]` (as integer): `unknown_sec`
- `scratch[1]` (as double): partial PDP value accumulator

## `javascriptrrd` reader behaviour

The vendored `javascriptrrd` (`tests/fixtures/javascriptrrd/rrdFile.js`):

- **DS type**: `RRDDS.prototype.getType()` returns the `dst[20]` string
  as-is. It does **not** validate, filter, or reject any DS type. P51 runs
  the full reader path over crate-produced `0003` files for `GAUGE`,
  `DERIVE`, `ABSOLUTE`, `COUNTER` and `COMPUTE`, with each ring element
  matching `rrdtool fetch`, and asserts explicit rejection of `0005` files
  containing `DCOUNTER` or `DDERIVE` (`docs/javascriptrrd-compat.md`).
- **COMPUTE min/max**: `getMin()`/`getMax()` read `par[1]`/`par[2]` at fixed
  offsets (`ds_def + 48`/`+ 56`). For `COMPUTE` those bytes hold RPN nodes,
  so the reader returns their double reinterpretation (zero-exponent bytes
  become `0.0`) instead of `NaN`. The RPi-Monitor perimeter never uses
  `COMPUTE`.
- **CF names**: the header comment states *"Only AVERAGE,MAXIMUM,MINIMUM
  and LAST consolidation functions are supported. For all others, the
  behaviour is at the moment undefined."* Holt-Winters CFs
  (`HWPREDICT`, `SEASONAL`, `DEVPREDICT`, `FAILURES`, etc.) fall into
  this undefined category.
- **Implication**: for `0003` files `javascriptrrd` exposes any DS type
  string and the stored CDP values; files containing `DCOUNTER` or `DDERIVE`
  are stamped `0005` and rejected by its version check. The RPi-Monitor
  templates only use `GAUGE` and `DERIVE`, which remain on `0003`.

## Holt-Winters CFs — out of scope

The following consolidation functions are supported by RRDtool 1.11.0
but are **explicitly out of scope** for `rrrdb`:

- `HWPREDICT`, `MHWPREDICT` — Holt-Winters prediction
- `SEASONAL`, `DEVSEASONAL` — seasonal coefficients
- `DEVPREDICT` — predicted deviations
- `FAILURES` — aberrant behaviour indicators

Rationale: the target reader (`javascriptrrd`) does not support these
CFs (its header comment declares behaviour "undefined" for anything
other than AVERAGE/MAX/MIN/LAST), and the RPi-Monitor profile uses
only the four standard CFs. `rrrdb` rejects these CF names with
`Error::InvalidSpec` (the `ConsolidationFunction::from_str` parser
already does so).

## Probed edge cases

| Scenario | `GAUGE` | `DERIVE` | `ABSOLUTE` | `DDERIVE` | `COUNTER` | `DCOUNTER` | `COMPUTE` |
|---|---|---|---|---|---|---|---|
| First value | PDP = v | PDP = U, baseline set | PDP = v/Δt | PDP = U, baseline set | PDP = U, baseline set | PDP = U, baseline set | computed |
| Decreasing / reversal | PDP = v | negative rate | PDP = v/Δt | negative rate | sequential 32/64-bit overflow addends (negative remainder beyond 2^64) | direction reversal → PDP = U | n/a |
| Zero crossing | normal | mixed signs → U | normal | signed diff | overflow addends apply | allowed (signed diff) | computed |
| `U` then value | normal | new baseline (PDP=U) | normal | new baseline (PDP=U) | new baseline (PDP=U) | new baseline (PDP=U) | U if operand U |
| Heartbeat exceeded | PDP = U | PDP = U (submitted value stored) | PDP = U | PDP = U (submitted value stored) | PDP = U (submitted value stored) | PDP = U (submitted value stored) | U if operand U |
| Min/max on rate | bounds on v | bounds on rate | bounds on v/Δt | bounds on rate | bounds on rate | bounds on rate | n/a (no min/max) |
| 32-bit overflow adjustment | n/a | n/a | n/a | n/a | applied | not applied | n/a |
| Partial step (mid-step update) | JKammler split | JKammler split | rate = v/Δt_actual, split | JKammler split | JKammler split | JKammler split | computed per PDP |
| Time jump (> heartbeat) | PDP = U for gap | PDP = U for gap, baseline reset | rate = v/Δt_actual spread over gap | PDP = U for gap | PDP = U for gap | PDP = U for gap | U if operand U |

### Partial steps and time jumps

Partial steps (updates at non-step-aligned timestamps) and time jumps
(gaps larger than one step) are handled by the **update engine**
(JKammler proportional split, `calculate_elapsed_steps`), not by the DS
type. The DS-type-specific formula is applied to each individual PDP
after the split:

- **`ABSOLUTE`** with a time jump: the rate is `v / Δt_actual` where
  `Δt_actual` is the full elapsed time between updates (e.g. 90 s), and
  this constant rate is spread across each intervening PDP step. Probe:
  update at `BASE+10` (v=100) then `BASE+100` (v=200) → rate = 200/90 ≈
  2.222 for each step in `[BASE+10, BASE+100]`.
- **`DERIVE`/`DDERIVE`/`COUNTER`/`DCOUNTER`** with a time jump: if the
  gap exceeds the heartbeat, the intervening PDPs are U and the baseline
  is reset (next known value starts a new baseline with PDP = U).
- **`COMPUTE`**: computed per-PDP from the (possibly U) PDPs of the
  operand DS.
