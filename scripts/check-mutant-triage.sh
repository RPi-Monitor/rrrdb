#!/usr/bin/env bash
# check-mutant-triage.sh — triage gate shared by the mutants campaigns.
#
# Usage: scripts/check-mutant-triage.sh <mutants.out directory>
#
# Every missed/timeout mutant reported by cargo-mutants must be referenced
# (file:line) in prompt-context/decisions.md — equivalent mutant with proof,
# or killed by timeout (STRATEGIE_TESTS.md §7). Run from the repository root.
# Exit code: 0 when every survivor/timeout is triaged, 1 otherwise.

set -uo pipefail

OUT_DIR="${1:?usage: check-mutant-triage.sh <mutants.out directory>}"
DECISIONS="prompt-context/decisions.md"

UNTRIAGED=0
for f in "$OUT_DIR/missed.txt" "$OUT_DIR/timeout.txt"; do
    [ -f "$f" ] || continue
    while IFS= read -r line; do
        [ -n "$line" ] || continue
        loc="${line%%:*}"
        rest="${line#*:}"
        ref="$loc:${rest%%:*}"
        if ! grep -qF -- "$ref" "$DECISIONS"; then
            echo "  UNTRIAGED mutant (not referenced in $DECISIONS): $line" >&2
            UNTRIAGED=1
        fi
    done <"$f"
done
if [ "$UNTRIAGED" -ne 0 ]; then
    echo "cargo mutants: untriaged survivors/timeouts in $OUT_DIR — triage them in $DECISIONS first" >&2
    exit 1
fi
