#!/usr/bin/env bash
# fetch-javascriptrrd.sh — re-download the javascriptrrd reader vendored in
# tests/fixtures/javascriptrrd/ from RPi-Monitor tag v2.13 (pinned commit)
# and verify its integrity (SHA-256) before writing.
#
# Usage:
#   ./tests/fixtures/fetch-javascriptrrd.sh --check   # verify only, no write
#   ./tests/fixtures/fetch-javascriptrrd.sh           # download + verify + write
#
# Exit code: 0 if the vendored files match the pinned commit, 1 otherwise.

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
DEST_DIR="$SCRIPT_DIR/javascriptrrd"

REPO="RPi-Monitor/RPi-Monitor"
COMMIT="dc8e5702772016af6d2a900d54781e25964b2159"   # tag v2.13
BASE_PATH="src/usr/share/rpimonitor/web/js/javascriptrrd"

# file -> expected sha256 (see MANIFEST.md)
declare -A EXPECTED=(
    [rrdFile.js]="c9b6c9b2b0ddd94c36460ea6e187aa318281fb7108075f27159c85ed63de3089"
    [binaryXHR.js]="a2651c86311310bf30482bd4aa7bf87089ec801a27b0921887afa5092cb828ff"
)

CHECK_ONLY=0
if [ "${1:-}" = "--check" ]; then
    CHECK_ONLY=1
elif [ $# -gt 0 ]; then
    echo "Unknown option: $1 (usage: $0 [--check])" >&2
    exit 2
fi

fail=0
for f in rrdFile.js binaryXHR.js; do
    url="https://raw.githubusercontent.com/${REPO}/${COMMIT}/${BASE_PATH}/${f}"
    if [ "$CHECK_ONLY" -eq 1 ]; then
        tmp="$(mktemp)"
        if ! curl -fsSL --proto '=https' -o "$tmp" "$url"; then
            echo "FAIL $f: download error" >&2
            fail=1
            rm -f "$tmp"
            continue
        fi
    else
        tmp="$DEST_DIR/$f.new"
        if ! curl -fsSL --proto '=https' -o "$tmp" "$url"; then
            echo "FAIL $f: download error" >&2
            fail=1
            rm -f "$tmp"
            continue
        fi
    fi
    got="$(sha256sum "$tmp" | cut -d' ' -f1)"
    if [ "$got" = "${EXPECTED[$f]}" ]; then
        echo "OK   $f (sha256 $got)"
        if [ "$CHECK_ONLY" -eq 0 ]; then
            mv "$tmp" "$DEST_DIR/$f"
        else
            rm -f "$tmp"
        fi
    else
        echo "FAIL $f: sha256 $got != expected ${EXPECTED[$f]}" >&2
        rm -f "$tmp"
        fail=1
    fi
done

if [ "$fail" -ne 0 ]; then
    echo "javascriptrrd fixture verification FAILED" >&2
    exit 1
fi
echo "javascriptrrd fixture OK (commit $COMMIT)"
