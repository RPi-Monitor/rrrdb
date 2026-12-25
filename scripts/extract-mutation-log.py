#!/usr/bin/env python3
"""Extract normalized mutation-campaign entries from a failed job log.

Usage:
  gh run view <run-id> --job <job-id> --log-failed \
    | python3 scripts/extract-mutation-log.py [--ref <headSha> | --registry PATH]

The helper reads the failed job log from stdin only. It strips both real ANSI
ESC sequences and the literal `^[[...m` caret form emitted by gh, then prints
one canonical line per entry:

  MISSED    src/lib.rs:360:26: replace * with + in build_image
  TIMEOUT   src/pdp.rs:66:11: replace += with *= in strtod_prefix
  UNTRIAGED src/api.rs:275:22: replace > with == in CreateSpec::validate

With --ref or --registry it also compares every extracted mutant with the
line-stable keys (file path + exact mutation description) in
docs/mutation-triage.md, using the same registry rule as
scripts/check-mutant-triage.sh, and emits UNTRIAGED for any unregistered or
over-count occurrence even when the log has no gate line. --ref reads the
registry through `git show` (local commit) or a read-only `gh api` (otherwise);
it never checks out, fetches, or writes files.

Exit codes: 0 on success (including when untriaged entries are printed),
2 on a missing/invalid registry or command error.
"""

import argparse
import re
import subprocess
import sys
from collections import Counter
from pathlib import Path

MUTANT_RE = re.compile(
    r"(?<![A-Za-z0-9_])(?P<kind>MISSED|TIMEOUT)\s+"
    r"(?P<file>[^\s:]+):(?P<line>\d+):(?P<col>\d+):\s+(?P<desc>.+?)\s*$"
)
TIMING_SUFFIX_RE = re.compile(
    r"\s+in\s+\d+(?:\.\d+)?s\s+build\s+\+\s+\d+(?:\.\d+)?s\s+test\s*$"
)
UNTRIAGED_RE = re.compile(
    r"UNTRIAGED mutant \(not referenced in [^)]*\):\s*"
    r"(?P<file>[^\s:]+):(?P<line>\d+):(?P<col>\d+):\s+(?P<desc>.+?)\s*$"
)

ANSI_ESCAPE_RE = re.compile(
    r"\x1b(?:\[[0-?]*[ -/]*[@-~]|\][^\x07]*(?:\x07|\x1b\\))"
)
CARET_ESCAPE_RE = re.compile(r"\^\[\[[0-?]*[ -/]*[@-~]")

FILE_HEADING_RE = re.compile(r"^###\s+`([^`]+)`\s*$")
CODE_SPAN_RE = re.compile(r"`([^`]+)`")
SECTION_TITLES = {"## Equivalent mutants", "## Timeouts"}


class RegistryError(Exception):
    """The triage registry is missing, unreadable, or malformed."""


def strip_escapes(line):
    """Remove ANSI CSI/OSC sequences and literal caret-form CSI sequences."""
    line = ANSI_ESCAPE_RE.sub("", line)
    return CARET_ESCAPE_RE.sub("", line)


def normalize_description(description):
    description = TIMING_SUFFIX_RE.sub("", description).strip()
    return description


def parse_log(text):
    """Return canonical entries and unique mutant coordinates in log order."""
    entries = []
    seen_entries = set()
    mutants = []
    seen_mutants = set()

    def add_entry(kind, file, line, col, desc):
        entry = (kind, file, line, col, desc)
        if entry in seen_entries:
            return
        seen_entries.add(entry)
        entries.append(entry)
        mutant = (file, line, col, desc)
        if mutant not in seen_mutants:
            seen_mutants.add(mutant)
            mutants.append(mutant)

    for raw_line in text.splitlines():
        line = strip_escapes(raw_line).rstrip("\r")
        if not line.strip():
            continue

        match = UNTRIAGED_RE.search(line)
        if match:
            add_entry(
                "UNTRIAGED",
                match.group("file"),
                match.group("line"),
                match.group("col"),
                normalize_description(match.group("desc")),
            )
            continue

        match = MUTANT_RE.search(line)
        if match:
            add_entry(
                match.group("kind"),
                match.group("file"),
                match.group("line"),
                match.group("col"),
                normalize_description(match.group("desc")),
            )

    return entries, mutants


def split_table_row(line):
    """Split a Markdown table row on unescaped pipes and unescape `\\|`."""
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
        raise RegistryError(f"incomplete triage table for {file}")
    header = split_table_row(rows[0])
    try:
        mutation_col = header.index("Mutation")
        count_col = header.index("Count")
    except ValueError as exc:
        raise RegistryError(
            f"triage table for {file} must have Mutation and Count columns"
        ) from exc
    for row in rows[2:]:
        cells = split_table_row(row)
        if len(cells) <= max(mutation_col, count_col):
            raise RegistryError(f"malformed triage row for {file}: {row}")
        keys = CODE_SPAN_RE.findall(cells[mutation_col])
        if len(keys) != 1:
            raise RegistryError(
                f"mutation cell for {file} must contain exactly one code span: {row}"
            )
        count_text = cells[count_col]
        if not count_text.isdigit() or int(count_text) < 1:
            raise RegistryError(f"invalid Count for {file}: {count_text!r}")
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


def load_registry_from_ref(ref):
    check = subprocess.run(
        ["git", "cat-file", "-e", f"{ref}^{{commit}}"],
        capture_output=True,
        text=True,
    )
    if check.returncode == 0:
        result = subprocess.run(
            ["git", "show", f"{ref}:docs/mutation-triage.md"],
            capture_output=True,
        )
        if result.returncode != 0:
            raise RegistryError(
                f"cannot read docs/mutation-triage.md at {ref}: "
                f"{result.stderr.decode('utf-8', errors='replace').strip()}"
            )
        return result.stdout.decode("utf-8", errors="replace")

    endpoint = (
        "repos/{owner}/{repo}/contents/docs/mutation-triage.md"
        f"?ref={ref}"
    )
    result = subprocess.run(
        [
            "gh",
            "api",
            endpoint,
            "-H",
            "Accept: application/vnd.github.raw+json",
        ],
        capture_output=True,
    )
    if result.returncode != 0:
        raise RegistryError(
            f"cannot read docs/mutation-triage.md at {ref}: "
            f"{result.stderr.decode('utf-8', errors='replace').strip()}"
        )
    return result.stdout.decode("utf-8", errors="replace")


def load_registry(args):
    if args.registry is not None:
        path = Path(args.registry)
        if not path.is_file():
            raise RegistryError(f"missing registry {path}")
        return path.read_text(encoding="utf-8"), str(path)
    if args.ref is not None:
        return load_registry_from_ref(args.ref), f"docs/mutation-triage.md at {args.ref}"
    return None, None


def canonical_line(entry):
    kind, file, line, col, desc = entry
    return f"{kind} {file}:{line}:{col}: {desc}"


def main(argv=None):
    parser = argparse.ArgumentParser(
        description=(
            "Normalize gh run view --log-failed output for mutation triage "
            "(read-only)."
        )
    )
    group = parser.add_mutually_exclusive_group()
    group.add_argument(
        "--registry",
        metavar="PATH",
        help="compare extracted mutants with this triage registry file",
    )
    group.add_argument(
        "--ref",
        metavar="SHA",
        help=(
            "compare with docs/mutation-triage.md at SHA via git show or "
            "read-only gh api"
        ),
    )
    args = parser.parse_args(argv)

    registry_text = None
    registry_label = None
    if args.registry is not None or args.ref is not None:
        try:
            registry_text, registry_label = load_registry(args)
        except (RegistryError, OSError) as exc:
            print(f"extract-mutation-log.py: {exc}", file=sys.stderr)
            return 2

    budget = None
    if registry_text is not None:
        try:
            budget = parse_registry(registry_text)
        except RegistryError as exc:
            print(
                f"extract-mutation-log.py: invalid registry {registry_label}: {exc}",
                file=sys.stderr,
            )
            return 2

    text = sys.stdin.buffer.read().decode("utf-8", errors="replace")
    entries, mutants = parse_log(text)

    if budget is not None:
        uncovered = []
        for file, line, col, desc in mutants:
            key = (file, desc)
            if budget[key] > 0:
                budget[key] -= 1
            else:
                uncovered.append((file, line, col, desc))

        existing_untriaged = {
            (file, line, col, desc)
            for kind, file, line, col, desc in entries
            if kind == "UNTRIAGED"
        }
        for file, line, col, desc in uncovered:
            if (file, line, col, desc) not in existing_untriaged:
                entries.append(("UNTRIAGED", file, line, col, desc))

    output = [canonical_line(entry) for entry in entries]
    if output:
        sys.stdout.write("\n".join(output) + "\n")
    return 0


if __name__ == "__main__":
    sys.exit(main())
