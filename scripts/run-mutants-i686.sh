#!/usr/bin/env bash
# run-mutants-i686.sh — run a cargo-mutants campaign on the 32-bit proxy
# target i686-unknown-linux-gnu (audit action A14 / MU-2).
#
# Usage:
#   ./scripts/run-mutants-i686.sh           # scoped to src/format.rs (default, CI gate)
#   ./scripts/run-mutants-i686.sh --full    # whole crate (evidence run)
#
# Outputs (reports/ is excluded from version control):
#   reports/mutation-i686/index.html       campaign summary (HTML, scoped run)
#   reports/mutation-i686/mutants.out/     raw cargo-mutants output (json, logs, diffs)
#   reports/mutation-i686-full/...         same, for --full
#
# Purpose: on the x86_64 mutation host, the two `<<`/`>>` mutants of
# `read_time_t` (src/format.rs:433) are equivalent because TIME_T_SIZE == 8
# (shift == 0; ADR-021 n°2, ADR-029); on a 32-bit target (shift == 32) they
# are killed directly by the unit tests. The scoped run mutates only
# src/format.rs — the file holding those target-specific equivalents — so its
# only possible survivor is the already-documented equivalent
# src/format.rs:674 (ADR-021 n°3). A `--full` run additionally shows that
# mutants outside format.rs survive on i686 only because the oracle-gated
# integration tests are cfg'd out on 32-bit hosts
# (#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]); those
# mutants are killed by the reference x86_64 campaign (ADR-029). See
# prompt-context/temp/mutation-i686.md for the recorded full-run results.
#
# i686 is a measurement proxy only, not a supported target (ADR-007/ADR-013).
# On an x86_64 host the i686 test binaries run natively; on any other host use
# QEMU (e.g. qemu-i386-static via binfmt), which is how the CI job for P81
# will run it.
#
# cargo-mutants 27.1.0 has no --target flag: the target is selected through the
# CARGO_BUILD_TARGET environment variable, which cargo-mutants forwards to its
# cargo invocations (verified: `--target i686-unknown-linux-gnu` appears in the
# per-mutant logs under reports/mutation-i686*/mutants.out/log/).
#
# Prerequisites: pinned toolchain (rust-toolchain.toml), cargo-mutants, and the
# i686-unknown-linux-gnu target installed (added below via rustup).
# Exit code: 0 on success (every mutant killed, or survivors/timeouts all
# triaged in prompt-context/decisions.md), 1 on untriaged survivors/timeouts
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
    2|3) echo "  some mutants survived or timed out — checking triage in decisions.md" ;;
    *) echo "cargo mutants (i686) failed (rc=$rc)" >&2; exit "$rc" ;;
esac

# Triage gate: the file:line of every missed/timed-out mutant must be
# referenced in prompt-context/decisions.md (ADR-030 style), as in
# scripts/generate-reports.sh.
UNTRIAGED=0
for f in "$OUT_DIR/mutants.out/missed.txt" "$OUT_DIR/mutants.out/timeout.txt"; do
    [ -f "$f" ] || continue
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        loc="${line%%:*}"
        rest="${line#*:}"
        ref="$loc:${rest%%:*}"
        if ! grep -qF -- "$ref" prompt-context/decisions.md; then
            echo "  UNTRIAGED mutant (not referenced in prompt-context/decisions.md): $line" >&2
            UNTRIAGED=1
        fi
    done <"$f"
done
if [ "$UNTRIAGED" -ne 0 ]; then
    echo "cargo mutants (i686): untriaged survivors/timeouts — triage them in prompt-context/decisions.md first (rc=$rc)" >&2
    exit 1
fi

echo "==> OK (i686 campaign)"
echo "  Summary : $OUT_DIR/index.html"
echo "  Raw     : $OUT_DIR/mutants.out/"
