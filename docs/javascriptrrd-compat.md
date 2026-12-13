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

## Scenarios (RPi-Monitor 2.13 compatibility perimeter)

| Scenario | Content |
|---|---|
| `p51_rpi_monitor_profile_gauge` | step 10, 1 `GAUGE` DS (heartbeat 600, min/max `U`), the five RPi-Monitor `AVERAGE` RRA families `(1,8640) (6,2880) (60,2016) (180,1488) (360,8784)`, 40 updates with known and unknown values |
| `p51_derive_multi_ds` | 2 DS (`DERIVE` with min bound, `GAUGE` with min/max), 2 RRAs, 30 updates, mixed known/unknown |
| `p51_unknown_and_ring_rotation` | short heartbeat (30 s) + gaps + `U`: unknown propagation and ring rotation (25 updates over rings of 10 and 6 rows) |

## Results

- The reader **accepts every file**: no `InvalidRRD` exception; magic `RRD`,
  version `0003`, `magic_float` detected at the expected offset
  (`float_align = 8`, `int_width` = native `unsigned long` of the target:
  8 on x86_64/arm64, 4 on armhf/i686 — the reader's 32-bit path is exercised
  by the armhf Docker run).
- All metadata read by `javascriptrrd` matches the `CreateSpec` used:
  `min_step`, `last_update`, DS names/types/min/max (`U` read as NaN),
  RRA cf/rows/pdp_per_row/step, `cur_row` within bounds.
- All ring elements read by `javascriptrrd` match `rrdtool fetch` on the same
  file, timestamp by timestamp: NaN ↔ NaN, otherwise within a relative
  epsilon of 1e-9 (the reader reconstructs doubles from bytes, which may
  differ by one ulp).

Latest local run: 3/3 P51 tests pass; full suite 249 unit + 134 integration
tests pass; `cargo fmt --check` and `cargo clippy --all-targets -- -D warnings`
clean.

## Notes and limits

- `node` and `rrdtool` are **test-only** tools (the Docker test image installs
  `nodejs`); the crate has no runtime dependency on them.
- Like the P50 differential suite, the P51 suite shells out to host tools and
  is skipped on the i686 measurement proxy
  (`#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]`),
  which has no `rrdtool` binary.
- `BinaryFile.getDoubleAt` maps both NaN and Inf (exponent `0x7ff`) to
  `undefined`; the harness prints both as `NaN`. Unknown RRD data is NaN, so
  this is exact for the retained perimeter. `getFastDoubleAt` (20-bit
  mantissa) is not used by the harness.
- The reader supports format versions `0001`/`0003`/`0004` and CF
  AVERAGE/MAXIMUM/MINIMUM/LAST; the crate writes version `0003` with AVERAGE
  (V1 scope), which is inside the accepted set.
- `rrdtool fetch` selects the RRA that fully covers the requested window, so
  the test requests exactly the ring window (`rows * rra_step`).
