#!/usr/bin/env python3
# check_coverage_gate.py — mechanical 100 % coverage gate on the combined
# reference metric (docs/testing-strategy.md §2).
#
# Usage (from the repository root):
#   scripts/check_coverage_gate.py [lcov.info]
# Default lcov: reports/coverage/lcov.info (combined x86_64 + i686 runs).
#
# Scope: only production sources (SF records under src/). #[cfg(test)] code
# — test modules AND test-only helpers — is excluded from the metric
# (docs/testing-strategy.md §2). Every other instrumented line must have a positive
# execution count and every branch must have been taken at least once.
#
# Exit code: 0 at 100 %, 1 when a production line or branch is uncovered
# (each gap is listed on stderr), 2 on usage or I/O error.

import os
import re
import sys

CFG_TEST_RE = re.compile(r"^\s*#\[cfg\(test\)\]\s*$")
RAW_STRING_RE = re.compile(r'r(#*)"')
PROD_SOURCE_RE = re.compile(r"(^|/)src/.+\.rs$")


def mask_non_code(text):
    """Blanks comments and literal contents (newlines preserved) so that
    the braces left in the masked text are real code braces."""
    out = list(text)
    n = len(text)

    def blank(a, b):
        for k in range(a, b):
            if out[k] != "\n":
                out[k] = " "

    i = 0
    while i < n:
        two = text[i : i + 2]
        c = text[i]
        if two == "//":
            j = text.find("\n", i)
            j = n if j == -1 else j
            blank(i, j)
            i = j
        elif two == "/*":
            depth = 1
            j = i + 2
            while j < n and depth:
                two_j = text[j : j + 2]
                if two_j == "/*":
                    depth += 1
                    j += 2
                elif two_j == "*/":
                    depth -= 1
                    j += 2
                else:
                    j += 1
            blank(i, j)
            i = j
        elif c == '"':
            j = i + 1
            while j < n:
                if text[j] == "\\":
                    j += 2
                    continue
                if text[j] == '"':
                    j += 1
                    break
                j += 1
            blank(i, j)
            i = j
        elif c == "r" and (m := RAW_STRING_RE.match(text, i)):
            close = '"' + m.group(1)
            j = text.find(close, m.end())
            j = n if j == -1 else j + len(close)
            blank(i, j)
            i = j
        elif c == "'":
            if i + 1 < n and text[i + 1] == "\\":
                j = i + 1
                while j < n:
                    if text[j] == "\\":
                        j += 2
                        continue
                    if text[j] == "'":
                        j += 1
                        break
                    j += 1
                blank(i, j)
                i = j
            elif i + 2 < n and text[i + 2] == "'":
                blank(i, i + 3)
                i += 3
            else:
                i += 1  # lifetime: no brace can hide inside
        else:
            i += 1
    return "".join(out)


def match_brace(lines, j, k):
    """Returns the 0-based index of the line holding the brace that closes
    the block opened at lines[j][k]. Unbalanced input excludes to EOF."""
    depth = 0
    first = True
    while j < len(lines):
        line = lines[j]
        start = k if first else 0
        first = False
        for idx in range(start, len(line)):
            if line[idx] == "{":
                depth += 1
            elif line[idx] == "}":
                depth -= 1
                if depth == 0:
                    return j
        j += 1
    return j - 1


def item_end(lines, start):
    """Given the 0-based index of a #[cfg(test)] attribute line, returns the
    0-based index of the last line of the item it applies to: the closing
    brace line for modules and functions, the ';' line for bodyless items.
    Returns start when no item can be located."""
    par = 0
    bracket = 0
    j = start + 1
    while j < len(lines):
        line = lines[j]
        for k, ch in enumerate(line):
            if ch == "(":
                par += 1
            elif ch == ")":
                par -= 1
            elif ch == "[":
                bracket += 1
            elif ch == "]":
                bracket -= 1
            elif par == 0 and bracket == 0:
                if ch == ";":
                    return j
                if ch == "{":
                    return match_brace(lines, j, k)
        j += 1
    return start


def cfg_test_excluded_lines(path):
    """Set of 1-based source line numbers covered by #[cfg(test)] items."""
    with open(path, encoding="utf-8") as f:
        text = f.read()
    lines = mask_non_code(text).split("\n")
    excluded = set()
    i = 0
    while i < len(lines):
        if CFG_TEST_RE.match(lines[i]):
            end = item_end(lines, i)
            excluded.update(range(i + 1, end + 2))  # 1-based line numbers
            i = end + 1
        else:
            i += 1
    return excluded


def parse_lcov(path):
    """Parses an lcov file into a list of (sf, da, brda) records: da maps
    line number to execution count, brda holds (line, block, branch, taken)
    tuples (taken is '-' when the branch was never executed)."""
    records = []
    da = None
    brda = None
    with open(path, encoding="utf-8") as f:
        for raw in f:
            line = raw.strip()
            if line.startswith("SF:"):
                da = {}
                brda = []
                records.append((line[3:].strip(), da, brda))
            elif line.startswith("DA:") and da is not None:
                parts = line[3:].split(",")
                da[int(parts[0])] = int(parts[1]) if len(parts) > 1 else 1
            elif line.startswith("BRDA:") and brda is not None:
                parts = line[5:].split(",")
                taken = parts[3] if len(parts) > 3 else "-"
                brda.append((int(parts[0]), parts[1], parts[2], taken))
    return records


def main(argv):
    if len(argv) > 2:
        print("usage: check_coverage_gate.py [lcov.info]", file=sys.stderr)
        return 2
    lcov_path = argv[1] if len(argv) == 2 else "reports/coverage/lcov.info"
    try:
        records = parse_lcov(lcov_path)
    except OSError as exc:
        print(f"coverage gate: cannot read {lcov_path}: {exc}", file=sys.stderr)
        return 2

    problems = []
    line_total = 0
    branch_total = 0
    for sf, da, brda in records:
        if not PROD_SOURCE_RE.search(sf):
            continue
        src_path = sf if os.path.isabs(sf) else os.path.abspath(sf)
        if not os.path.isfile(src_path):
            print(f"coverage gate: cannot read source {src_path}", file=sys.stderr)
            return 2
        excluded = cfg_test_excluded_lines(src_path)
        with open(src_path, encoding="utf-8") as f:
            source_lines = f.read().split("\n")
        for line_no, count in sorted(da.items()):
            if line_no in excluded:
                continue
            line_total += 1
            if count <= 0:
                text = (
                    source_lines[line_no - 1].strip() if line_no <= len(source_lines) else ""
                )
                problems.append(f"{sf}:{line_no}: line not covered: {text}")
        for line_no, block, branch, taken in brda:
            if line_no in excluded:
                continue
            branch_total += 1
            if taken == "-" or int(taken) <= 0:
                problems.append(
                    f"{sf}:{line_no}: branch not taken (block {block} branch {branch})"
                )
    if problems:
        for problem in problems:
            print(f"  {problem}", file=sys.stderr)
        print(
            f"coverage gate: FAILED — {len(problems)} uncovered production "
            f"line(s)/branch(es) in {lcov_path}",
            file=sys.stderr,
        )
        return 1
    print(
        f"coverage gate: OK — 100% lines/branches on production src/ "
        f"({line_total} lines, {branch_total} branches; #[cfg(test)] excluded)"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
