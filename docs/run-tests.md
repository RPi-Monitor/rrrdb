# Running the rrrdb tests

## Prerequisites

- Rust stable (`rustup`, default toolchain)
- `rrdtool` installed on the test machine — used **only as an oracle**
  in integration tests, never as a runtime dependency of the crate
  (ADR-001)
- Docker with BuildKit for the multi-architecture tests

## All tests in one command

```sh
./run-tests.sh                # local tests + multi-arch Docker tests
./run-tests.sh --skip-docker  # local tests only (fast)
```

The script runs `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings`,
`cargo test`, then the multi-architecture Docker tests (amd64, arm64, arm/v7),
and **prints the report to stdout only** (no `.md` file is saved in `reports/`;
the HTML coverage/mutation reports are written there instead). Exit code: 0 if
everything passes, 1 otherwise.

**Docker cache:** the `rrrdb-env:*` environment images are rebuilt only when
`tests/docker/Dockerfile` changes (hash in `reports/.docker-env-hash`).
Since the source code is volume-mounted, **no rebuild is needed when the
code changes**.

## HTML reports (coverage & mutation)

`./run-tests.sh` also generates the HTML reports in `reports/` (git-ignored):

- `reports/index.html` — entry page;
- `reports/coverage/html/index.html` — code coverage (cargo-llvm-cov);
- `reports/coverage/lcov.info` — lcov coverage for external tools / CI;
- `reports/mutation/index.html` — mutation campaign (cargo-mutants).

Locally only: `./scripts/generate-reports.sh`. Prerequisites: `cargo-llvm-cov`,
`cargo-mutants`, `python3`. Reports are generated locally only, not inside the
multi-arch Docker containers.

## Local tests (x86_64) by hand

```sh
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo test
```

`cargo test` runs:

- the unit tests of `src/lib.rs`;
- the integration tests of `tests/integration/` (entry point
  `tests/integration/main.rs`), including the check of the generated file by
  the `rrdtool info` oracle.

## Multi-architecture tests (x86_64, arm64, armhf)

The RRD format reuses the native C layout (`long` size, alignment,
endianness — ADR-007). Each architecture therefore produces a different
binary layout, which must be validated separately.

`./run-tests.sh` handles this automatically:

1. **Environment image** (`rrrdb-env:amd64|arm64|armhf`): built once per
   architecture from `tests/docker/Dockerfile` (Debian + `rrdtool` + Rust),
   and only when the `Dockerfile` changes. The source code is **not** copied
   into the image.
2. **Tests**: `docker run --platform <p> -v "$PWD:/rrrdb" rrrdb-env:<tag>` mounts
   the current checkout and runs `cargo fmt --check`, `cargo clippy
   --all-targets -- -D warnings` and `cargo test` in the target architecture.
   `target/` is a separate named volume (no pollution of the host checkout,
   build cache kept).

Under `linux/arm64` and `linux/arm/v7`, execution goes through QEMU (binfmt):
compilation and tests run in the emulated architecture, with the `rrdtool`
of the same architecture as oracle.

> Note: ARM builds via QEMU are slow (a few minutes). In CI, prefer a native
> `arm64` runner and QEMU only for `armhf`.
