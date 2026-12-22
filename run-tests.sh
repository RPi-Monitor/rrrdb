#!/usr/bin/env bash
# run-tests.sh — run all rrrdb tests and print the report to stdout.
#
# Usage:
#   ./run-tests.sh                 # local tests + coverage HTML + multi-arch Docker tests
#   ./run-tests.sh --mutation      # same, plus full mutation campaign report
#   ./run-tests.sh --skip-docker   # local tests only (fast, no reports, no Docker)
#   ./run-tests.sh --help
#
# The report is printed to stdout only; the HTML coverage reports (and the
# mutation report with --mutation) are written to reports/ (directory excluded
# from version control).
#
# Docker cache: the rrrdb-env:{amd64,arm64,armhf} environment images are
# rebuilt only when the Dockerfile changes (hash in
# reports/.docker-env-hash, hidden unversioned file). The source code is
# volume-mounted at docker run time: no rebuild when the code changes.
#
# Exit code: 0 if all steps pass, 1 otherwise.

set -uo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "$SCRIPT_DIR"

SKIP_DOCKER=0
RUN_MUTATION=0
for arg in "$@"; do
    case "$arg" in
        --skip-docker) SKIP_DOCKER=1 ;;
        --mutation) RUN_MUTATION=1 ;;
        --help|-h)
            sed -n '2,19p' "${BASH_SOURCE[0]}"
            exit 0
            ;;
        *)
            echo "Unknown option: $arg (see --help)" >&2
            exit 2
            ;;
    esac
done
if [ "$SKIP_DOCKER" -eq 1 ] && [ "$RUN_MUTATION" -eq 1 ]; then
    echo "--mutation cannot be combined with --skip-docker (reports are skipped)" >&2
    exit 2
fi

REPORT_DIR="reports"
mkdir -p "$REPORT_DIR"
HASH_FILE="$REPORT_DIR/.docker-env-hash"
# Docker platform -> local environment image tag (separate images:
# more robust than a multi-arch manifest with podman/buildah).
PLATFORMS="linux/amd64:amd64 linux/arm64:arm64 linux/arm/v7:armhf"

FAILED=0
declare -a RESULTS=()

# Runs a step and prints its result. The command output is streamed;
# the status is kept for the final summary.
# run_step <title> <command...>
run_step() {
    local title="$1"
    shift
    local start end duration status
    start=$(date +%s)
    echo "==> $title"
    if "$@"; then
        status="OK"
    else
        status="FAILED"
        FAILED=1
    fi
    end=$(date +%s)
    duration=$((end - start))
    RESULTS+=("$title|$status|${duration}s")
    echo "    [$status] (${duration}s)"
    echo
}

# Hash of the Dockerfile: invalidates the environment image cache.
env_hash() {
    sha256sum tests/docker/Dockerfile | cut -d' ' -f1
}

echo "# rrrdb test report"
echo
echo "- Date: $(date '+%Y-%m-%d %H:%M:%S %z')"
echo "- Host: $(uname -sm)"
echo "- Rust: $(cargo --version 2>/dev/null || echo 'cargo not found')"
echo "- rrdtool (oracle): $(rrdtool --version 2>/dev/null | head -1; true)"
echo
echo "## Step details"
echo

run_step "cargo fmt --check" cargo fmt --check
run_step "cargo clippy --all-targets --all-features -- -D warnings" cargo clippy --all-targets --all-features -- -D warnings
run_step "cargo test (local)" cargo test

if [ "$SKIP_DOCKER" -eq 0 ]; then
    if [ "$RUN_MUTATION" -eq 1 ]; then
        run_step "HTML reports (coverage + mutation)" ./scripts/generate-reports.sh --mutation
    else
        run_step "HTML reports (coverage)" ./scripts/generate-reports.sh
    fi
fi

if [ "$SKIP_DOCKER" -eq 0 ] && command -v docker >/dev/null 2>&1; then
    HASH="$(env_hash)"
    CACHED=1
    for pt in $PLATFORMS; do
        docker image inspect "rrrdb-env:${pt#*:}" >/dev/null 2>&1 || CACHED=0
    done
    if [ "$CACHED" -eq 1 ] && [ -f "$HASH_FILE" ] && [ "$(cat "$HASH_FILE")" = "$HASH" ]; then
        CACHED=1
    else
        CACHED=0
    fi
    if [ "$CACHED" -eq 0 ]; then
        # Build the environment images (once per arch as long as the
        # Dockerfile does not change).
        for pt in $PLATFORMS; do
            p="${pt%%:*}"; tag="rrrdb-env:${pt#*:}"
            run_step "docker build env $p -> $tag" \
                docker build --platform "$p" -f tests/docker/Dockerfile -t "$tag" .
        done
        if [ "$FAILED" -eq 0 ]; then
            echo "$HASH" >"$HASH_FILE"
        fi
    fi
    # Tests on the current code, volume-mounted into the environment image.
    # target/ is a separate named volume: no pollution of the host checkout
    # and the build cache is kept between runs.
    for pt in $PLATFORMS; do
        p="${pt%%:*}"; tag="${pt#*:}"
        # RUSTUP_HOME/CARGO_HOME live inside the persistent target volume:
        # the cross toolchain is downloaded once instead of on every run
        # (under QEMU the download alone takes several minutes).
        run_step "docker run tests $p (volume $SCRIPT_DIR, image rrrdb-env:$tag)" \
            docker run --rm --platform "$p" \
            -v "$SCRIPT_DIR:/rrrdb" -v "rrrdb-target-$tag:/rrrdb/target" \
            -e RUSTUP_HOME=/rrrdb/target/rustup-home \
            -e CARGO_HOME=/rrrdb/target/cargo-home \
            -w /rrrdb \
            "rrrdb-env:$tag"
    done
elif [ "$SKIP_DOCKER" -eq 0 ]; then
    echo "==> docker not found: multi-arch step skipped"
    RESULTS+=("docker multi-arch|SKIPPED (docker not found)|-")
fi

echo "## Summary"
echo
echo "| Step | Result | Duration |"
echo "|---|---|---|"
for r in "${RESULTS[@]}"; do
    IFS='|' read -r title status duration <<<"$r"
    echo "| $title | $status | $duration |"
done
echo
if [ "$FAILED" -eq 0 ]; then
    echo "**Overall result: OK**"
else
    echo "**Overall result: FAILED**"
fi

exit "$FAILED"
