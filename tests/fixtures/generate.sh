#!/usr/bin/env bash
# generate.sh — regenerate the rrdtool reference fixtures in tests/fixtures/.
#
# The system rrdtool is used as an oracle (test-only, never a runtime
# dependency of the crate, ADR-001). All timestamps are fixed so the
# generated text fixtures are deterministic across regenerations.
#
# Usage: ./tests/fixtures/generate.sh
#
# Outputs:
#   tests/fixtures/cases/*.{info.txt,dump.xml,fetch.txt,errors.txt}  (versioned)
#   tests/fixtures/rrd/*.rrd                                          (git-ignored binaries)
#   tests/fixtures/MANIFEST.md                                        (versioned)

set -euo pipefail
cd "$(dirname "$0")"

RRD_DIR="rrd"
CASES_DIR="cases"
mkdir -p "$RRD_DIR" "$CASES_DIR"
rm -f "$RRD_DIR"/*.rrd "$CASES_DIR"/*

START=1700000000
STEP=10
T() { echo $((START + $1)); }

info_dump_fetch() { # <case>
    local case="$1"
    # cur_row is initialized from the wall clock at create time: normalize it
    # so the fixture is deterministic across regenerations.
    rrdtool info "$RRD_DIR/$case.rrd" | sed -E 's/(cur_row = )[0-9]+/\1<init>/' \
        >"$CASES_DIR/$case.info.txt"
    rrdtool dump "$RRD_DIR/$case.rrd" >"$CASES_DIR/$case.dump.xml"
    rrdtool fetch "$RRD_DIR/$case.rrd" AVERAGE --start "$START" --end $((START + 200)) \
        >"$CASES_DIR/$case.fetch.txt"
}

# --- case: minimal (1 GAUGE DS, 1 AVERAGE RRA, one U update) ---
rrdtool create "$RRD_DIR/minimal.rrd" --start "$START" --step "$STEP" \
    DS:value:GAUGE:600:U:U RRA:AVERAGE:0.5:1:10
rrdtool update "$RRD_DIR/minimal.rrd" "$(T 10):1.5" "$(T 20):2.5" "$(T 30):U" "$(T 40):4.0"
info_dump_fetch minimal

# --- case: multi_ds (GAUGE + DERIVE in one file) ---
rrdtool create "$RRD_DIR/multi_ds.rrd" --start "$START" --step "$STEP" \
    DS:load:GAUGE:600:U:U DS:net:DERIVE:600:0:U RRA:AVERAGE:0.5:1:10
rrdtool update "$RRD_DIR/multi_ds.rrd" "$(T 10):3.0:100" "$(T 20):5.0:250" "$(T 30):U:400"
info_dump_fetch multi_ds

# --- case: unknown (only U updates; fetch must show NaN, never 0) ---
rrdtool create "$RRD_DIR/unknown.rrd" --start "$START" --step "$STEP" \
    DS:value:GAUGE:600:U:U RRA:AVERAGE:0.5:1:10
rrdtool update "$RRD_DIR/unknown.rrd" "$(T 10):U" "$(T 20):U"
info_dump_fetch unknown

# --- case: numeric (min/max bounds; out-of-range values become U) ---
rrdtool create "$RRD_DIR/numeric.rrd" --start "$START" --step "$STEP" \
    DS:temp:GAUGE:600:-50:100 RRA:AVERAGE:0.5:1:20
rrdtool update "$RRD_DIR/numeric.rrd" \
    "$(T 10):20.5" "$(T 20):-10.0" "$(T 30):200" "$(T 40):-60" "$(T 50):42.0"
info_dump_fetch numeric

# --- case: time_boundaries (same/past timestamp rejected, step boundary ok) ---
rrdtool create "$RRD_DIR/time_boundaries.rrd" --start "$START" --step "$STEP" \
    DS:value:GAUGE:600:U:U RRA:AVERAGE:0.5:1:10
rrdtool update "$RRD_DIR/time_boundaries.rrd" "$(T 10):1.0"
{
    echo "# rrdtool update errors (expected), case time_boundaries"
    echo
    echo "\$ rrdtool update time_boundaries.rrd $(T 10):2.0   # same timestamp as last update"
    rrdtool update "$RRD_DIR/time_boundaries.rrd" "$(T 10):2.0" 2>&1 || echo "exit code: $?"
    echo
    echo "\$ rrdtool update time_boundaries.rrd $START:5.0   # earlier than last update"
    rrdtool update "$RRD_DIR/time_boundaries.rrd" "$START:5.0" 2>&1 || echo "exit code: $?"
} >"$CASES_DIR/time_boundaries.errors.txt"
rrdtool update "$RRD_DIR/time_boundaries.rrd" "$(T 20):3.0" # exact step boundary: ok
info_dump_fetch time_boundaries

# --- case: multi_rra (AVERAGE steps 1 and 6, MAXIMUM steps 1) ---
rrdtool create "$RRD_DIR/multi_rra.rrd" --start "$START" --step "$STEP" \
    DS:value:GAUGE:600:U:U \
    RRA:AVERAGE:0.5:1:10 RRA:AVERAGE:0.5:6:5 RRA:MAX:0.5:1:10
rrdtool update "$RRD_DIR/multi_rra.rrd" \
    "$(T 10):1" "$(T 20):2" "$(T 30):3" "$(T 40):4" "$(T 50):5" "$(T 60):6" \
    "$(T 70):7" "$(T 80):8" "$(T 90):9" "$(T 100):10" "$(T 110):11" "$(T 120):12"
info_dump_fetch multi_rra
rrdtool fetch "$RRD_DIR/multi_rra.rrd" AVERAGE --resolution 60 \
    --start "$START" --end $((START + 200)) >"$CASES_DIR/multi_rra.fetch_r60.txt"

# --- manifest ---
{
    echo "# rrdtool reference fixtures"
    echo
    echo "- Oracle: \`$(rrdtool --version | head -1)\`"
    echo "- Generated: $(date -u '+%Y-%m-%d %H:%M UTC')"
    echo "- Regenerate with: \`./tests/fixtures/generate.sh\`"
    echo
    echo "All timestamps are fixed (start=$START, step=$STEP seconds), so the text"
    echo "fixtures are deterministic across regenerations. Binary .rrd files are"
    echo "written to \`rrd/\` (git-ignored) and are not golden files."
    echo
    echo "## Cases"
    for f in "$CASES_DIR"/*.info.txt; do
        name="$(basename "$f" .info.txt)"
        extras=""
        [ -f "$CASES_DIR/$name.errors.txt" ] && extras=", \`$name.errors.txt\`"
        [ -f "$CASES_DIR/$name.fetch_r60.txt" ] && extras="$extras, \`$name.fetch_r60.txt\`"
        echo "- \`$name\` — \`$name.info.txt\`, \`$name.dump.xml\`, \`$name.fetch.txt\`$extras"
    done
} >MANIFEST.md

echo "Fixtures regenerated in $CASES_DIR (oracle: $(rrdtool --version | head -1))"
