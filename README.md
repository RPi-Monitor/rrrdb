# Rust Round Robin DataBase - rrrdb

Native Rust library that creates and updates RRD files in the standard
`0003` format (or `0005` when a file contains `DCOUNTER` or `DDERIVE`,
matching RRDtool 1.11.0). On the supported perimeter, a file produced by
`rrrdb` cannot be distinguished from one produced by RRDtool 1.11.0 by the
same operations; accepted differences are documented in
[`docs/differential-tests.md`](docs/differential-tests.md).
The crate supports the `GAUGE`, `DERIVE`, `ABSOLUTE`, `COUNTER`, `DCOUNTER`,
`DDERIVE` and `COMPUTE` data source types (ADR-0003).

It is the foundation for a separate Rust port of RPi-Monitor, and its files are
read by the `javascriptrrd` reader embedded in RPi-Monitor 2.13. The crate is a
pure library: std-only, no FFI, no runtime dependency, no `rrdtool` call and no
`unsafe` (the test oracle is only used in tests).

## Quick start

```rust
use std::path::PathBuf;
use rrrdb::{
    create, update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    RrdState, Timestamp, UpdateValue,
};

fn main() -> Result<(), rrrdb::Error> {
    let path = PathBuf::from("temperature.rrd");
    let spec = CreateSpec {
        path: path.clone(),
        start: Timestamp::At(1_700_000_000),
        step: 10,
        data_sources: vec![DataSourceSpec::input(
            "temperature", DsType::Gauge, 600, None, None,
        )],
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 8640,
        }],
        overwrite: false,
    };

    create(&spec)?;
    update(
        &path,
        Timestamp::At(1_700_000_010),
        &[UpdateValue::Value(21.5)],
    )?;
    let state = RrdState::open(&path)?;
    assert_eq!(state.ds_defs[0].name, "temperature");
    assert_eq!(state.last_up, 1_700_000_010);
    Ok(())
}
```

The same example and all public entry points are documented with runnable
rustdoc examples (`cargo doc --open`, checked by `cargo test --doc`).

## Supported perimeter

- **Format**: writes standard RRD binary version `0003`, or `0005` when at
  least one DS is `DCOUNTER` or `DDERIVE` (identical layout, matching RRDtool
  1.11.0). Files are readable by RRDtool 1.11.0; `0003` files are also
  readable by the `javascriptrrd` reader of RPi-Monitor 2.13 (ADR-0001/0002).
  The vendored `javascriptrrd` rejects `0005`, so `DCOUNTER`/`DDERIVE` are
  outside its compatibility perimeter. Foreign `0003` and `0005` files are
  accepted for reading and updating; the version header is preserved by
  `update`.
- **Data source types**: all seven RRDtool types (`GAUGE`, `DERIVE`,
  `ABSOLUTE`, `DDERIVE`, `COUNTER`, `DCOUNTER`, `COMPUTE`) are supported for
  create, read, update and re-read, with oracle-verified semantics and
  differential proof against RRDtool 1.11.0 (ADR-0003,
  [`docs/ds-types.md`](docs/ds-types.md)). `COMPUTE` uses a typed COMPUTE program
  over earlier DS PDPs.
- **Consolidation functions**: `AVERAGE`, `MIN`, `MAX` and `LAST`.
- **Platforms**: Linux little-endian x86_64, i686, arm64 and armhf (ADR-0006/
  0007); the layout follows the native `unsigned long` / `time_t` widths.
  Big-endian targets are rejected at compile time.
- **Files**: regular files on disk only (no daemon/`rrdcached`). `create` and
  `update` publish a complete temporary file in the target directory with an
  atomic `rename`/`link`; existing targets need `overwrite = true`, and
  replacement does not preserve permissions, ownership, symlinks or hard links
  (ADR-0005/0018, [`docs/update-integrity.md`](docs/update-integrity.md)).
- **Limits**: at least one DS and one RRA; DS names 1..=19 bytes from
  `[A-Za-z0-9_-]`, unique; `heartbeat > 0` (within the native
  `unsigned long` range), non-NaN bounds with `min < max`; `0 <= xff < 1`,
  `pdp_per_cdp > 0`, `rows > 0`; `step > 0`; native `unsigned long` / `time_t`
  ranges; total file size at most `MAX_FILE_SIZE` = 1 GiB (ADR-0015). Bounds
  apply to the computed rate (`GAUGE` excepted: raw value). `update` requires
  one value per non-`COMPUTE` DS and a timestamp strictly after `last_up`;
  `GAUGE`/`ABSOLUTE` readings are unrestricted `f64`, `DERIVE`/`COUNTER`
  values must be finite integers whose signed decimal form fits in 29
  characters, and `DCOUNTER`/`DDERIVE` values may be fractional or non-finite
  with a canonical decimal form fitting in 29 characters. `COMPUTE` is built
  with `DataSourceSpec::compute`: a COMPUTE program of 1..=19 typed
  instructions, `i16` constants, references only to earlier DS (index <=
  `i16::MAX`), leaving exactly one value on the program stack; it takes no
  update value and has no heartbeat or bounds. An `Input` DS with `DsType::Compute` is rejected.
- **Errors**: the public API returns the typed `rrrdb::Error` enum
  (`InvalidSpec`, `DuplicateDataSource`, `UnsupportedDsType` for unknown type
  names or `COMPUTE` as an input DS, `FileExists`, `CorruptFile`,
  `InvalidTimestamp`, `Io`, and internal invariant errors). A failed
  `create`/`update` leaves the target untouched and removes its temporary file.

## Documentation

- Rust API reference and runnable examples: `cargo doc --open` (or
  `cargo doc --no-deps`).
- Differential protocol and accepted differences:
  [`docs/differential-tests.md`](docs/differential-tests.md); oracle facts:
  [`docs/oracle-notes.md`](docs/oracle-notes.md).
- Integrity, concurrency and failure guarantees:
  [`docs/update-integrity.md`](docs/update-integrity.md).
- Portability, permissions, paths and resource bounds:
  [`docs/portability-resources.md`](docs/portability-resources.md).
- Resource/performance notes and measured baseline:
  [`docs/implementation-notes.md`](docs/implementation-notes.md).
- `javascriptrrd` compatibility:
  [`docs/javascriptrrd-compat.md`](docs/javascriptrrd-compat.md).
- Test strategy and reproduction procedure:
  [`docs/testing-strategy.md`](docs/testing-strategy.md) and
  [`docs/run-tests.md`](docs/run-tests.md).
- Architecture decisions: [`docs/adr/`](docs/adr/).
- v0.1 final human review package:
  [`docs/v0.1-review.md`](docs/v0.1-review.md).

## Development

Coding rules are in [`CODING_STANDARDS.md`](CODING_STANDARDS.md); test and
mutation goals are in [`docs/testing-strategy.md`](docs/testing-strategy.md).
The full test reproduction procedure (including prerequisites such as the
test-only `rrdtool` oracle and the multi-architecture runner) is in
[`docs/run-tests.md`](docs/run-tests.md). Validation commands:

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo test --doc                 # rustdoc examples only, no rrdtool needed
./scripts/generate-reports.sh   # coverage HTML reports in reports/
```

Mutation testing is not part of day-to-day development. The full x86_64 and
scoped i686 campaigns run nightly in CI (and on manual `workflow_dispatch`);
for an explicit local run, use `./scripts/generate-reports.sh --mutation` or
`./run-tests.sh --mutation`.

The toolchain is pinned in `rust-toolchain.toml`. The same commands run in
CI (`.github/workflows/ci.yml`, pinned environment and prebuilt image defined
in `docker/ci/Dockerfile`) on every push to `main` and every pull request; see
`docs/run-tests.md`.

## HTML reports

`./scripts/generate-reports.sh` (also run by `./run-tests.sh` in full mode)
generates coverage reports in `reports/` (excluded from version control); add
`--mutation` to also generate the mutation report:

- `reports/index.html` — entry page;
- `reports/coverage/html/index.html` — code coverage (cargo-llvm-cov);
- `reports/coverage/lcov.info` — lcov coverage for external tools / CI;
- `reports/mutation/index.html` — mutation campaign (cargo-mutants, `--mutation` only).

## License

Licensed under the [MIT License](LICENSE).

The vendored `javascriptrrd` test fixtures under
`tests/fixtures/javascriptrrd/` retain their original MIT license headers
and copyright notices (see `tests/fixtures/javascriptrrd/MANIFEST.md`).
