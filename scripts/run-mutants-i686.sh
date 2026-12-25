#!/usr/bin/env bash
# run-mutants-i686.sh — run a cargo-mutants campaign on the 32-bit supported
# target i686-unknown-linux-gnu (audit action A14 / MU-2).
#
# Usage:
#   ./scripts/run-mutants-i686.sh           # scoped to src/format.rs (default, nightly/manual campaign)
#   ./scripts/run-mutants-i686.sh --full    # whole crate (evidence run)
#
# Outputs (reports/ is excluded from version control):
#   reports/mutation-i686/mutants.out/     raw cargo-mutants output (json, logs, diffs)
#   reports/mutation-i686-full/...         same, for --full
#
# Purpose: on the x86_64 mutation host, the two `<<`/`>>` mutants of
# `read_time_t` in `src/format.rs` are equivalent because TIME_T_SIZE == 8
# (shift == 0; docs/mutation-triage.md); on a 32-bit target (shift == 32) they
# are killed directly by the unit tests. The scoped run mutates only
# src/format.rs — the file holding those target-specific equivalents — so its
# only possible survivor is the documented `RraDef::ENCODED_LEN` equivalent
# in docs/mutation-triage.md. A `--full` run additionally shows that
# mutants outside format.rs survive on i686 only because the oracle-gated
# integration tests are cfg'd out on 32-bit hosts
# (#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]); those
# mutants are killed by the reference x86_64 campaign. See docs/mutation-triage.md
# for the recorded full-run results.
#
# i686 is a supported target (ADR-0006/ADR-0007) and the local 32-bit
# measurement target (docs/testing-strategy.md §2).
# On an x86_64 host the i686 test binaries run natively; on any other host use
# QEMU (e.g. qemu-i386-static via binfmt), which is how the CI job can run it.
#
# cargo-mutants 27.1.0 has no --target flag: the target is selected through the
# CARGO_BUILD_TARGET environment variable, which cargo-mutants forwards to its
# cargo invocations (verified: `--target i686-unknown-linux-gnu` appears in the
# per-mutant logs under reports/mutation-i686*/mutants.out/log/).
#
# Prerequisites: pinned toolchain (rust-toolchain.toml), cargo-mutants, and the
# i686-unknown-linux-gnu target installed (added below via rustup).
# Exit code: 0 on success (every mutant killed, or survivors/timeouts all
# triaged in docs/mutation-triage.md), 1 on untriaged survivors/timeouts
# or fatal error — same contract as scripts/generate-reports.sh.

set -euo pipefail
cd "$(dirname "$0")/.."

SCOPE_ARGS=(-f 'src/format.rs')
OUT_DIR=reports/mutation-i686
if [ "${1:-}" = "--full" ]; then
    SCOPE_ARGS=()
    OUT_DIR=reports/mutation-i686-full
elif [ $# -gt 0 ]; then
    echo "Unknown option: $1 (usage: $0 [--full])" >&2
    exit 2
fi

mkdir -p "$OUT_DIR"

rustup target add i686-unknown-linux-gnu

echo "==> cargo mutants (target i686-unknown-linux-gnu, via CARGO_BUILD_TARGET, output $OUT_DIR)"
# cargo-mutants exit codes: rc=0 when every mutant is killed, rc=2 when some
# mutants survived, rc=3 when some timed out (the report is still generated
# and is authoritative), any other rc = fatal error.
rc=0
CARGO_BUILD_TARGET=i686-unknown-linux-gnu cargo mutants "${SCOPE_ARGS[@]}" --output "$OUT_DIR" || rc=$?
case "$rc" in
    0) ;;
    2|3) echo "  some mutants survived or timed out — checking triage in docs/mutation-triage.md" ;;
    *) echo "cargo mutants (i686) failed (rc=$rc)" >&2; exit "$rc" ;;
esac

# Triage gate (shared with scripts/generate-reports.sh): every missed or
# timed-out mutant must have its line-stable key (file + exact mutation
# description) recorded in docs/mutation-triage.md.
bash scripts/check-mutant-triage.sh "$OUT_DIR/mutants.out"

echo "==> OK (i686 campaign)"
echo "  Raw     : $OUT_DIR/mutants.out/"
