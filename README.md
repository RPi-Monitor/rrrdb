# Rust Round Robin DataBase - rrrdb

Native Rust crate that writes RRD files in the standard `0003` format, readable by
`javascriptrrd` (RPi-Monitor 2.13) and inspectable with `rrdtool`. Pure library:
no runtime dependency, no FFI to `librrd`, and no `rrdtool` binary call at runtime
(the `rrdtool` oracle is only used in tests).

## Development

Validation commands (reference: `prompt-context/RULES.md` §4):

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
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
