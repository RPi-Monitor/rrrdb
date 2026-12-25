#!/usr/bin/env bash
# check-mutant-triage.sh — triage gate shared by the mutants campaigns.
#
# Usage: scripts/check-mutant-triage.sh <mutants.out directory>
#
# Every missed/timeout mutant reported by cargo-mutants must be recorded in
# docs/mutation-triage.md under "Equivalent mutants" or "Timeouts" with the
# same line-stable key: file path plus the exact cargo-mutants mutation
# description (the part after `file:line:col: `). Coordinates are ignored, so
# source line shifts preserve entries; matching is exact, not substring-based.
# Run from the repository root.
# Exit code: 0 when every survivor/timeout is triaged, 1 otherwise, 2 on a
# missing or invalid registry.

set -uo pipefail

OUT_DIR="${1:?usage: check-mutant-triage.sh <mutants.out directory>}"
DECISIONS="docs/mutation-triage.md"

python3 - "$OUT_DIR" "$DECISIONS" <<'PY'
import re
import sys
from collections import Counter
from pathlib import Path

OUT_DIR = Path(sys.argv[1])
DECISIONS = Path(sys.argv[2])

MUTANT_RE = re.compile(r"^(?P<file>[^:]+):(?P<line>\d+):(?P<col>\d+): (?P<desc>.+)$")
FILE_HEADING_RE = re.compile(r"^###\s+`([^`]+)`\s*$")
CODE_SPAN_RE = re.compile(r"`([^`]+)`")
SECTION_TITLES = {"## Equivalent mutants", "## Timeouts"}


def split_table_row(line):
    """Splits a Markdown table row on unescaped pipes and unescapes `\\|`."""
    cells = []
    current = []
    i = 1 if line.startswith("|") else 0
    end = len(line)
    while i < end:
        char = line[i]
        if char == "\\" and i + 1 < end and line[i + 1] == "|":
            current.append("|")
            i += 2
            continue
        if char == "|":
            cells.append("".join(current).strip())
            current = []
            i += 1
            continue
        current.append(char)
        i += 1
    if "".join(current).strip():
        cells.append("".join(current).strip())
    return cells


def parse_table(file, rows, counts):
    if len(rows) < 2:
        raise ValueError(f"incomplete triage table for {file}")
    header = split_table_row(rows[0])
    try:
        mutation_col = header.index("Mutation")
        count_col = header.index("Count")
    except ValueError as exc:
        raise ValueError(
            f"triage table for {file} must have Mutation and Count columns"
        ) from exc
    for row in rows[2:]:
        cells = split_table_row(row)
        if len(cells) <= max(mutation_col, count_col):
            raise ValueError(f"malformed triage row for {file}: {row}")
        keys = CODE_SPAN_RE.findall(cells[mutation_col])
        if len(keys) != 1:
            raise ValueError(
                f"mutation cell for {file} must contain exactly one code span: {row}"
            )
        count_text = cells[count_col]
        if not count_text.isdigit() or int(count_text) < 1:
            raise ValueError(f"invalid Count for {file}: {count_text!r}")
        counts[(file, keys[0])] += int(count_text)


def parse_registry(text):
    counts = Counter()
    active = False
    current_file = None
    table_rows = []

    def flush_table():
        if table_rows:
            if active and current_file is not None:
                parse_table(current_file, table_rows, counts)
            table_rows.clear()

    for line in text.splitlines():
        stripped = line.strip()
        if stripped.startswith("## "):
            flush_table()
            active = stripped in SECTION_TITLES
            current_file = None
            continue
        if active and stripped.startswith("### "):
            flush_table()
            match = FILE_HEADING_RE.match(stripped)
            current_file = match.group(1) if match else None
            continue
        if active and current_file is not None and stripped.startswith("|"):
            table_rows.append(stripped)
            continue
        flush_table()
    flush_table()
    return counts


def main():
    if not DECISIONS.is_file():
        print(f"check-mutant-triage.sh: missing registry {DECISIONS}", file=sys.stderr)
        return 2
    try:
        budget = parse_registry(DECISIONS.read_text(encoding="utf-8"))
    except ValueError as exc:
        print(f"check-mutant-triage.sh: invalid registry {DECISIONS}: {exc}", file=sys.stderr)
        return 2

    untriaged = False
    for name in ("missed.txt", "timeout.txt"):
        listing = OUT_DIR / name
        if not listing.is_file():
            continue
        for raw in listing.read_text(encoding="utf-8").splitlines():
            if not raw.strip():
                continue
            match = MUTANT_RE.match(raw)
            key = (match.group("file"), match.group("desc")) if match else None
            if key is not None and budget[key] > 0:
                budget[key] -= 1
                continue
            print(
                f"  UNTRIAGED mutant (not referenced in {DECISIONS}): {raw}",
                file=sys.stderr,
            )
            untriaged = True

    if untriaged:
        print(
            f"cargo mutants: untriaged survivors/timeouts in {OUT_DIR} — "
            f"triage them in {DECISIONS} first",
            file=sys.stderr,
        )
        return 1
    return 0


sys.exit(main())
PY
