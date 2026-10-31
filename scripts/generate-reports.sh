#!/usr/bin/env bash
# generate-reports.sh — generate the HTML coverage and mutation reports.
#
# Usage:
#   ./scripts/generate-reports.sh
#
# Outputs (reports/ is excluded from version control):
#   reports/index.html                  report entry page
#   reports/coverage/html/index.html    code coverage (cargo llvm-cov --html)
#   reports/coverage/lcov.info          lcov coverage (external tools / CI)
#   reports/mutation/index.html         cargo-mutants campaign summary
#   reports/mutation/mutants.out/       raw cargo-mutants output (json, logs, diffs)
#
# Prerequisites: pinned toolchain (rust-toolchain.toml), cargo-llvm-cov,
# cargo-mutants, python3. Exit code: 0 on success, 1 otherwise.

set -euo pipefail
cd "$(dirname "$0")/.."

mkdir -p reports/coverage reports/mutation

echo "==> cargo llvm-cov (HTML + lcov)"
cargo llvm-cov --all-targets --html --output-dir reports/coverage
cargo llvm-cov report --lcov --output-path reports/coverage/lcov.info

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
