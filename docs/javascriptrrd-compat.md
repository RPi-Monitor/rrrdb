# Compatibility with `javascriptrrd` (P51)

Proof that files written by the crate are read, **unmodified**, by the target
consumer: the `javascriptrrd` reader embedded in **RPi-Monitor 2.13**
(`web/js/javascriptrrd/rrdFile.js`), which reads the raw `.rrd` files served
by the RPi-Monitor web server.

## Target reader, pinned

| Field | Value |
|---|---|
| Repository | `RPi-Monitor/RPi-Monitor` |
| Tag / commit | `v2.13` / `dc8e5702772016af6d2a900d54781e25964b2159` |
| Vendored at | `tests/fixtures/javascriptrrd/` (`rrdFile.js`, `binaryXHR.js`) |
| Integrity | git blob SHA-1 + SHA-256 in `tests/fixtures/javascriptrrd/MANIFEST.md` |
| Regeneration | `tests/fixtures/fetch-javascriptrrd.sh [--check]` |

The vendored files are byte-exact copies (verified against the git blob
SHA-1 reported by the GitHub API). License: MIT (headers preserved).

## Method

1. A file is produced **only by the crate** (`rrrdb::create` + `rrrdb::update`)
   for each scenario of the retained perimeter.
2. The unmodified vendored reader is executed under Node by
   `tests/harness/read-rrd.js`, which walks the full read path of
   `RRDFile`: magic, version, `magic_float` (endianness + native integer
   width detection), `min_step`, `last_update`, DS definitions
   (name/type/min/max), RRA definitions (cf/rows/pdp_per_row/step), `cur_row`,
   and every ring element via `RRDRRA.getEl(row, ds)`.
3. Every ring element is compared, **by timestamp**, with `rrdtool fetch`
   (oracle) on the same file. Ring row `r` (0 = oldest) has timestamp
   `floor(last_up / rra_step) * rra_step - (rows - 1 - r) * rra_step`.

Tests: `tests/integration/p51_javascriptrrd.rs` (`cargo test --test integration p51`).

## Scenarios (RPi-Monitor 2.13 perimeter and all DS types)

| Scenario | Content |
|---|---|
| `p51_rpi_monitor_profile_gauge` | step 10, 1 `GAUGE` DS (heartbeat 600, min/max `U`), the five RPi-Monitor `AVERAGE` RRA families `(1,8640) (6,2880) (60,2016) (180,1488) (360,8784)`, 40 updates with known and unknown values |
| `p51_derive_multi_ds` | 2 DS (`DERIVE` with min bound, `GAUGE` with min/max), 2 RRAs, 30 updates, mixed known/unknown |
| `p51_unknown_and_ring_rotation` | short heartbeat (30 s) + gaps + `U`: unknown propagation and ring rotation (25 updates over rings of 10 and 6 rows) |
| `p51_absolute_ds` | 1 `ABSOLUTE` DS (heartbeat 600, min `0`), 2 RRAs `(1,20) (3,10)`, 30 updates with known/unknown values |
| `p51_dderive_rejected_as_version_0005` | 1 `DDERIVE` DS (fractional readings with signed differences), 2 RRAs `(1,20) (2,12)`, 30 updates; crate stamps `0005` and the reader must reject it with `Unsupported RRD version 0005.` |
| `p51_counter_ds` | 1 `COUNTER` DS (min `0`, 32-bit wrap-around), 2 RRAs `(1,20) (4,8)`, 30 updates with known/unknown values |
| `p51_dcounter_rejected_as_version_0005` | 1 `DCOUNTER` DS (fractional signed readings, direction reversal), 2 RRAs `(1,20) (3,10)`, 30 updates; crate stamps `0005` and the reader must reject it with `Unsupported RRD version 0005.` |
| `p51_compute_ds` | 2 input `GAUGE` DS + 2 `COMPUTE` DS (`sum = a + b`, `flag = a > b`), 2 RRAs `(1,20) (3,10)`, 30 updates on the input DS with unknown propagation |

## Results

- The reader **accepts all six `0003` scenarios** covering `GAUGE`,
  `DERIVE`, `ABSOLUTE`, `COUNTER` and `COMPUTE`: no `InvalidRRD` exception;
  magic `RRD`, version `0003`, `magic_float` detected at the expected offset
  (`float_align = 8`, `int_width` = native `unsigned long` of the target: 8
  on x86_64/arm64, 4 on armhf/i686 — the reader's 32-bit path is exercised
  by the armhf Docker run).
- The two **`0005` scenarios** (`DCOUNTER` and `DDERIVE`) are explicitly
  rejected by the reader with `Unsupported RRD version 0005.` The crate
  stamps these files `0005` like RRDtool 1.11.0 (ADR-0001, ADR-0002); the
  vendored `javascriptrrd` only accepts versions `0001`/`0003`/`0004`.
- In the six accepted scenarios, all metadata read by `javascriptrrd`
  matches the `CreateSpec` used: `min_step`, `last_update`, DS names/types,
  and for input DS min/max (`U` read as NaN), RRA cf/rows/pdp_per_row/step,
  `cur_row` within bounds. For `COMPUTE`, `getType()` returns `COMPUTE`
  verbatim; `getMin()`/`getMax()` return the RPN bytes reinterpreted as
  doubles (see the accepted difference below), not bounds.
- In the six accepted scenarios, all ring elements read by `javascriptrrd`
  match `rrdtool fetch` on the same file, timestamp by timestamp: NaN ↔ NaN,
  otherwise within a relative epsilon of 1e-9 (the reader reconstructs doubles
  from bytes, which may differ by one ulp).

### Accepted difference — `0003` files with DS types outside the RPi-Monitor perimeter

The vendored reader does not validate or interpret `dst` for versions it
accepts: `RRDDS.getType()` returns the raw `dst[20]` string, and `0003`
files containing `GAUGE`, `DERIVE`, `ABSOLUTE`, `COUNTER` or `COMPUTE` are
accepted by the full read path. Files containing `DCOUNTER` or `DDERIVE` are
stamped `0005` and rejected by the reader's version check, so they are
outside the `javascriptrrd` perimeter (this is accepted because RPi-Monitor
2.13 uses only `GAUGE` and `DERIVE`, both `0003`).

One reader artefact follows from that: for `COMPUTE`, the `par` union holds
the COMPUTE program's RPN nodes instead of heartbeat/min/max.
`RRDDS.getMin()` and `getMax()` still read the doubles at fixed offsets
`ds_def + 48` and `ds_def + 56` (`par[1]`/`par[2]`), which overlap the RPN node
bytes. The reader therefore returns the double reinterpretation of those
bytes rather than `NaN` (for the short COMPUTE programs in `p51_compute_ds`,
its `getDoubleAt` sees a zero exponent and returns `0.0`). The crate's file is correct
(`rrdtool fetch` matches every ring element); only these two metadata
accessors expose that non-bound value.

The P51 suite runs with `cargo test --test integration p51`. Current test and
coverage figures are produced by `./scripts/generate-reports.sh`
([run-tests.md](run-tests.md)); they are not duplicated in this document.

## Notes and limits

- `node` and `rrdtool` are **test-only** tools (the Docker test image installs
  `nodejs`); the crate has no runtime dependency on them.
- Like the P50 differential suite, the P51 suite shells out to host tools and
  is skipped on the 32-bit i686 target
  (`#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]`),
  which has no `rrdtool` binary.
- `BinaryFile.getDoubleAt` maps both NaN and Inf (exponent `0x7ff`) to
  `undefined`; the harness prints both as `NaN`. Unknown RRD data is NaN, so
  this is exact for the retained perimeter. `getFastDoubleAt` (20-bit
  mantissa) is not used by the harness.
- The reader supports format versions `0001`/`0003`/`0004` and CF
  AVERAGE/MAXIMUM/MINIMUM/LAST; the crate writes `0003` for files without
  `DCOUNTER`/`DDERIVE` (inside the accepted set) and `0005` for files with
  either of those DS types (rejected by the reader, like RRDtool's own
  `0005` files).
- `rrdtool fetch` selects the RRA that fully covers the requested window, so
  the test requests exactly the ring window (`rows * rra_step`).
