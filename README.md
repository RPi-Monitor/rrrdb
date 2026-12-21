# Rust Round Robin DataBase - rrrdb

Native Rust library that creates and updates RRD files in the standard `0003`
format. On the supported perimeter, a file produced by `rrrdb` cannot be
distinguished from one produced by RRDtool 1.11.0 by the same operations;
accepted differences are documented in [`docs/differential-tests.md`](docs/differential-tests.md).
The crate currently supports the `GAUGE` and `DERIVE` data source types used by
RPi-Monitor; the other RRDtool types are added progressively (ADR-0003).

It is the foundation for a separate Rust port of RPi-Monitor, and its files are
read by the `javascriptrrd` reader embedded in RPi-Monitor 2.13. The crate is a
pure library: std-only, no FFI, no runtime dependency, and no `rrdtool` call at
runtime (the `rrdtool` oracle is only used in tests).

## Development

Coding rules are in [`CODING_STANDARDS.md`](CODING_STANDARDS.md); test and
mutation goals are in [`docs/testing-strategy.md`](docs/testing-strategy.md);
architecture decisions are in [`docs/adr/`](docs/adr/). Validation commands:

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
./scripts/generate-reports.sh   # HTML reports in reports/
```

The toolchain is pinned in `rust-toolchain.toml`. The same commands run in
CI (`.github/workflows/ci.yml`, pinned environment) on every push and pull
request; see `docs/run-tests.md`.

## HTML reports

`./scripts/generate-reports.sh` (also run by `./run-tests.sh` in full mode) generates in
`reports/` (excluded from version control):

- `reports/index.html` — entry page;
- `reports/coverage/html/index.html` — code coverage (cargo-llvm-cov);
- `reports/coverage/lcov.info` — lcov coverage for external tools;
- `reports/mutation/index.html` — mutation campaign (cargo-mutants).

## License

Licensed under the [MIT License](LICENSE).

The vendored `javascriptrrd` test fixtures under
`tests/fixtures/javascriptrrd/` retain their original MIT license headers
and copyright notices (see `tests/fixtures/javascriptrrd/MANIFEST.md`).
