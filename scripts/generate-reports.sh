#!/usr/bin/env bash
# generate-reports.sh — generate the HTML coverage and mutation reports.
#
# Usage:
#   ./scripts/generate-reports.sh
#
# Outputs (reports/ is excluded from version control):
#   reports/index.html                        report entry page
#   reports/coverage/html/index.html          code coverage HTML (host run, x86_64)
#   reports/coverage/lcov.x86_64.info         lcov, host run (x86_64)
#   reports/coverage/lcov.i686.info           lcov, 32-bit proxy run (i686)
#   reports/coverage/lcov.info                COMBINED lcov = reference metric (ADR-013)
#   reports/mutation/index.html               cargo-mutants campaign summary
#   reports/mutation/mutants.out/             raw cargo-mutants output (json, logs, diffs)
#
# Prerequisites: pinned toolchain (rust-toolchain.toml), nightly toolchain
# (branch coverage), cargo-llvm-cov, cargo-mutants, python3, and the
# i686-unknown-linux-gnu target installed for both toolchains (added below
# via rustup; i686 is a measurement proxy only, not a supported target —
# ADR-007/ADR-013). Exit code: 0 on success, 1 otherwise.

set -euo pipefail
cd "$(dirname "$0")/.."

mkdir -p reports/coverage reports/mutation

echo "==> cargo llvm-cov (combined multi-width coverage, ADR-013)"
rustup target add i686-unknown-linux-gnu
rustup target add --toolchain nightly i686-unknown-linux-gnu

# Host run (x86_64): HTML report + per-target lcov.
cargo +nightly llvm-cov clean
cargo +nightly llvm-cov --branch --all-targets --html --output-dir reports/coverage/html
cargo +nightly llvm-cov report --branch --lcov --output-path reports/coverage/lcov.x86_64.info

# 32-bit proxy run (i686; covers the same lines as armhf — ADR-013): lcov only.
cargo +nightly llvm-cov clean
cargo +nightly llvm-cov --branch --all-targets --target i686-unknown-linux-gnu \
    --lcov --output-path reports/coverage/lcov.i686.info

# Reference metric: combined lcov (max count per line/branch across widths).
awk -F: -f scripts/merge-lcov.awk \
    reports/coverage/lcov.x86_64.info reports/coverage/lcov.i686.info \
    > reports/coverage/lcov.info

echo "==> cargo mutants"
# cargo-mutants: rc=0 when every mutant is killed, rc=2 when some mutants
# survive or time out (the report is still generated and is authoritative),
# any other rc = fatal error.
rc=0
cargo mutants --output reports/mutation || rc=$?
case "$rc" in
    0) ;;
    2) echo "  some mutants survived or timed out — see reports/mutation/index.html" ;;
    *) echo "cargo mutants failed (rc=$rc)" >&2; exit "$rc" ;;
esac

echo "==> HTML summary pages"
python3 scripts/render_reports_html.py

echo "==> OK"
echo "  Entry     : reports/index.html"
echo "  Coverage  : reports/coverage/html/index.html"
echo "  Mutations : reports/mutation/index.html"
