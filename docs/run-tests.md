# Running the rrrdb tests

## Prerequisites

### System packages (Debian/Ubuntu)

```sh
sudo apt-get install -y rrdtool python3 libc6-dev-i386 lib32gcc-15-dev
```

| Package | Why |
|---|---|
| `rrdtool` | Test oracle only, used in integration tests — never a runtime dependency of the crate (ADR-0001) |
| `python3` | Renders the HTML report pages (`scripts/render_reports_html.py`) and runs the coverage gate (`scripts/check_coverage_gate.py`, both in `scripts/generate-reports.sh` and in the coverage-gate integration tests) |
| `libc6-dev-i386` | 32-bit C startup files (`Scrt1.o`, `crti.o`, `crtn.o`) and 32-bit `libc`/`libm`/`libpthread`/`libdl`/`librt`/`libutil` link scripts in `/usr/lib32/`, required to link the `i686-unknown-linux-gnu` coverage run on the host (`cc -m32`) |
| `lib32gcc-15-dev` | 32-bit `libgcc_s.so` (under `/usr/lib/gcc/x86_64-linux-gnu/<ver>/32/`), required by the `-lgcc_s` link flag of the i686 coverage run |

> Do **not** install the `gcc-multilib` meta-package on a machine that also has
> a GCC cross-compiler (e.g. `gcc-15-aarch64-linux-gnu`): `gcc-15-multilib`
> declares `Conflicts: gcc-15-aarch64-linux-gnu` and apt cannot resolve the two.
> `libc6-dev-i386` + `lib32gcc-15-dev` provide the same 32-bit files without the
> conflict. Without them, the i686 coverage run fails at link time with
> `rust-lld: error: cannot open Scrt1.o` / `unable to find library -lc`.

### Rust toolchains and cargo subcommands

- The pinned toolchain from `rust-toolchain.toml` (rustup installs it
  automatically on first use inside the repo).
- A nightly toolchain with the `llvm-tools` component, for branch coverage
  (`--branch` is nightly-only):

  ```sh
  rustup toolchain install nightly --component llvm-tools-preview
  ```

- The cargo subcommands used by `scripts/generate-reports.sh`:

  ```sh
  cargo install cargo-llvm-cov --locked                  # 0.9.1
  cargo install cargo-mutants --version 27.1.0 --locked  # 27.1.0, only for --mutation
  ```

  `cargo-mutants` is only needed for the explicit `--mutation` mode and the
  nightly/manual mutation campaigns; the default report path is coverage only.

  Keep `cargo-llvm-cov` recent enough for the installed nightly: releases
  <= 0.8.x fail with `failed to collect object files` because recent cargo
  places test binaries under `target/llvm-cov-target/debug/build/<pkg>/<hash>/out/`,
  a layout those old releases do not scan.

- The `i686-unknown-linux-gnu` target for both toolchains (also added
  automatically by `scripts/generate-reports.sh`):

  ```sh
  rustup target add i686-unknown-linux-gnu
  rustup target add --toolchain nightly i686-unknown-linux-gnu
  ```

### Docker

- Docker (or podman with a `docker` shim) with BuildKit for the
  multi-architecture tests.

## All tests in one command

```sh
./run-tests.sh                # local tests + coverage HTML + multi-arch Docker tests
./run-tests.sh --mutation     # same, plus the full mutation campaign report
./run-tests.sh --skip-docker  # local tests only (fast, no reports, no Docker)
```

The script runs `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`,
`cargo test` (unit, integration and rustdoc examples), then the HTML
coverage reports and the multi-architecture Docker tests (amd64, arm64,
arm/v7); `--skip-docker` skips both the expensive reports and Docker.
`--mutation` adds the full `cargo-mutants` campaign to the report step and
cannot be combined with `--skip-docker`. By default no mutation testing runs.
It **prints the report to stdout only** (no `.md` file is saved in `reports/`;
the HTML coverage reports — and the mutation report with `--mutation` — are
written there instead). Exit code: 0 if everything passes, 1 otherwise.

**Docker cache:** the `rrrdb-env:*` environment images are rebuilt only when
`tests/docker/Dockerfile` changes (hash in `reports/.docker-env-hash`).
Since the source code is volume-mounted, **no rebuild is needed when the
code changes**.

## HTML reports (coverage & mutation)

`./run-tests.sh` (full mode, without `--skip-docker`) generates the HTML
coverage reports in `reports/` (git-ignored); adding `--mutation` also generates
the mutation report:

- `reports/index.html` — entry page;
- `reports/coverage/html/index.html` — code coverage (cargo-llvm-cov);
- `reports/coverage/lcov.info` — lcov coverage for external tools / CI;
- `reports/mutation/index.html` — mutation campaign (cargo-mutants, `--mutation` only).

Locally only: `./scripts/generate-reports.sh` — coverage by default; add
`--mutation` for the full mutation campaign. See
[Prerequisites](#prerequisites) for the required system packages and cargo
subcommands (including the 32-bit link files needed by the i686 coverage run).
Reports are generated locally only, not inside the multi-arch Docker
containers.

## CI

GitHub Actions (`.github/workflows/ci.yml`) runs on a pinned environment
(`ubuntu-24.04`, actions pinned by SHA) inside a prebuilt CI image
(`ghcr.io/rpi-monitor/rrrdb/ci:latest`). The image is defined in
`docker/ci/Dockerfile` and contains `rrdtool`, `nodejs`, `python3`, the
32-bit link files, both pinned Rust toolchains, `cargo-llvm-cov` and
`cargo-mutants`.
`.github/workflows/ci-image.yml` builds it on pull requests that touch
`docker/**` (without pushing) and publishes `:latest` plus a `sha-*` tag to
the GitHub Container Registry on pushes to `main` that touch `docker/**` (or
on manual dispatch). Source code is not baked into the image.

On every push to `main` and every pull request:

- **quality** job: `cargo fmt --check`,
  `cargo clippy --all-targets --all-features -- -D warnings` and `cargo test`;
- **coverage** job: dated nightly (`nightly-2026-10-29`, passed to the script
  as `RRRDB_NIGHTLY`), `cargo-llvm-cov 0.9.1`, then
  `./scripts/generate-reports.sh --coverage-only` — the combined x86_64 +
  i686 coverage (100 % lines/branches gate).

No mutation campaign runs on push or pull request. Mutation testing is
restricted to the nightly and manual campaign:

- **mutants-full** job: runs nightly (cron, 03:23 UTC) and on manual
  `workflow_dispatch`, executing `./scripts/generate-reports.sh --mutation`
  (combined coverage + full `cargo-mutants` campaign with the triage gate);
- **mutants-i686** job: runs in the same nightly/manual campaign, executing
  `./scripts/run-mutants-i686.sh` — the scoped i686 campaign on
  `src/format.rs` with the same triage gate.

Any failure in the nightly/manual campaign fails the workflow and triggers
GitHub's native Actions notification email (no custom SMTP step). The
notification recipient is the user who created the workflow or last modified
its cron syntax, provided Actions email notifications are enabled on that
account.

The multi-architecture Docker tests (`./run-tests.sh`) remain local for now.
The Docker test image itself is pinned: `debian:bookworm` by digest and the
1.97.1 toolchain (see `tests/docker/Dockerfile`).

## Documentation metrics

Documentation does not hard-code volatile test, coverage or mutation counts
(number of tests, production lines/branches, campaign scores). The source of
truth is the generated reports and test output:

- `cargo test` — current test results;
- `./scripts/generate-reports.sh --coverage-only` — combined x86_64 + i686
  coverage gate and `reports/coverage/lcov.info`;
- `./scripts/generate-reports.sh --mutation` — coverage plus the full
  mutation campaign and `reports/mutation/`.

Historical mutation campaigns are recorded in
[mutation-triage.md](mutation-triage.md).

## Local tests (x86_64) by hand

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo test
cargo test --doc  # rustdoc examples only; temporary directories, no rrdtool
```

`cargo test` runs:

- the unit tests of `src/lib.rs`;
- the integration tests of `tests/integration/` (entry point
  `tests/integration/main.rs`), including the check of the generated file by
  the `rrdtool info` oracle;
- the runnable examples in the public rustdoc. They create and clean up
  standard temporary directories under `std::env::temp_dir()` and do not need
  `rrdtool`; `cargo test --doc` runs just this family.

## Multi-architecture tests (x86_64, arm64, armhf)

The RRD format reuses the native C layout (`long` size, alignment,
endianness — ADR-007). Each architecture therefore produces a different
binary layout, which must be validated separately.

`./run-tests.sh` handles this automatically:

1. **Environment image** (`rrrdb-env:amd64|arm64|armhf`): built once per
   architecture from `tests/docker/Dockerfile` (Debian + `rrdtool` +
   `python3` + Rust),
   and only when the `Dockerfile` changes. The source code is **not** copied
   into the image.
2. **Tests**: `docker run --platform <p> -v "$PWD:/rrrdb" rrrdb-env:<tag>` mounts
   the current checkout and runs `cargo fmt --check`, `cargo clippy
   --all-targets --all-features -- -D warnings` and `cargo test` in the target architecture.
   `target/` is a separate named volume (no pollution of the host checkout,
   build cache kept).

Under `linux/arm64` and `linux/arm/v7`, execution goes through QEMU (binfmt):
compilation and tests run in the emulated architecture, with the `rrdtool`
of the same architecture as oracle.

> Note: ARM builds via QEMU are slow (a few minutes). In CI, prefer a native
> `arm64` runner and QEMU only for `armhf`.
