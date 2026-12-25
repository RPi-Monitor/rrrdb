#!/usr/bin/env bash
# generate-reports.sh — generate the HTML coverage and mutation reports.
#
# Usage:
#   ./scripts/generate-reports.sh               coverage + HTML (no mutation)
#   ./scripts/generate-reports.sh --mutation    coverage + full mutants + HTML
#   ./scripts/generate-reports.sh --coverage-only  explicit coverage-only alias
#       (CI push/PR gate; mutation runs nightly/manual only — see
#       docs/testing-strategy.md §6)
#
# Outputs (reports/ is excluded from version control):
#   reports/index.html                        report entry page
#   reports/coverage/html/index.html          code coverage HTML (host run, x86_64)
#   reports/coverage/lcov.x86_64.info         lcov, host run (x86_64)
#   reports/coverage/lcov.i686.info           lcov, 32-bit proxy run (i686)
#   reports/coverage/lcov.info                COMBINED lcov = reference metric (docs/testing-strategy.md)
#   reports/mutation/index.html               cargo-mutants campaign summary (--mutation only)
#   reports/mutation/mutants.out/             raw cargo-mutants output (--mutation only)
#
# The combined coverage gate (P123, scripts/check_coverage_gate.py) fails the
# script when production src/ coverage is below 100% lines/branches.
#
# Prerequisites: pinned toolchain (rust-toolchain.toml), nightly toolchain
# (branch coverage), cargo-llvm-cov, python3, and the i686-unknown-linux-gnu
# target installed for both toolchains (added below via rustup; i686 is a
# measurement proxy only, not a supported target — ADR-007;
# docs/testing-strategy.md §2). cargo-mutants is only needed with --mutation.
# Exit code: 0 on success, 1 otherwise.

set -euo pipefail
cd "$(dirname "$0")/.."

# Nightly used for branch coverage: floating "nightly" locally, pinned to a
# dated nightly in CI (RRRDB_NIGHTLY=nightly-YYYY-MM-DD) for reproducibility.
NIGHTLY="${RRRDB_NIGHTLY:-nightly}"

COVERAGE_ONLY=1
if [ "${1:-}" = "--coverage-only" ]; then
    COVERAGE_ONLY=1
elif [ "${1:-}" = "--mutation" ]; then
    COVERAGE_ONLY=0
elif [ $# -gt 0 ]; then
    echo "Unknown option: $1 (usage: $0 [--coverage-only|--mutation])" >&2
    exit 2
fi

mkdir -p reports/coverage
if [ "$COVERAGE_ONLY" -eq 0 ]; then
    mkdir -p reports/mutation
fi

echo "==> cargo llvm-cov (combined multi-width coverage, docs/testing-strategy.md)"
rustup target add i686-unknown-linux-gnu
rustup target add --toolchain "$NIGHTLY" i686-unknown-linux-gnu

# Host run (x86_64): HTML report + per-target lcov.
cargo +"$NIGHTLY" llvm-cov clean
cargo +"$NIGHTLY" llvm-cov --branch --all-targets --html --output-dir reports/coverage
cargo +"$NIGHTLY" llvm-cov report --branch --lcov --output-path reports/coverage/lcov.x86_64.info

# i686 32-bit target run (covers the same lines as armhf — docs/testing-strategy.md): lcov only.
cargo +"$NIGHTLY" llvm-cov clean
cargo +"$NIGHTLY" llvm-cov --branch --all-targets --target i686-unknown-linux-gnu \
    --lcov --output-path reports/coverage/lcov.i686.info

# Reference metric: combined lcov (max count per line/branch across widths).
awk -F: -f scripts/merge-lcov.awk \
    reports/coverage/lcov.x86_64.info reports/coverage/lcov.i686.info \
    > reports/coverage/lcov.info

# Coverage gate (P123): the combined reference metric must be 100% on
# production src/ lines/branches, #[cfg(test)] code excluded
# (docs/testing-strategy.md §2). Any gap fails both modes — including the CI
# "combined coverage (100% gate)" job, which previously only ran the script.
python3 scripts/check_coverage_gate.py reports/coverage/lcov.info

if [ "$COVERAGE_ONLY" -eq 1 ]; then
    echo "==> OK (coverage only; pass --mutation to run cargo mutants)"
    echo "  Coverage  : reports/coverage/html/index.html"
    echo "  Combined  : reports/coverage/lcov.info"
    exit 0
fi

echo "==> cargo mutants"
# cargo-mutants exit codes: rc=0 when every mutant is killed, rc=2 when some
# mutants survived, rc=3 when some timed out (the report is still generated
# and is authoritative), any other rc = fatal error. Survivors and timeouts
# are acceptable only when each one is triaged in docs/mutation-triage.md
# (equivalent mutant with proof, or killed by the test timeout) — the gate
# below enforces it (docs/testing-strategy.md §7).
rc=0
cargo mutants --output reports/mutation || rc=$?
case "$rc" in
    0) ;;
    2|3) echo "  some mutants survived or timed out — checking triage in docs/mutation-triage.md" ;;
    *) echo "cargo mutants failed (rc=$rc)" >&2; exit "$rc" ;;
esac

# Triage gate (shared with scripts/run-mutants-i686.sh): every missed or
# timed-out mutant must have its line-stable key (file + exact mutation
# description) recorded in docs/mutation-triage.md.
bash scripts/check-mutant-triage.sh reports/mutation/mutants.out

echo "==> HTML summary pages"
python3 scripts/render_reports_html.py

echo "==> OK"
echo "  Entry     : reports/index.html"
echo "  Coverage  : reports/coverage/html/index.html"
echo "  Mutations : reports/mutation/index.html"
