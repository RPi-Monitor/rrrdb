#!/usr/bin/env python3
"""Generate the rrrdb HTML report summary pages.

Reads:
  reports/mutation/mutants.out/mutants.json   (generated mutants, with diffs)
  reports/mutation/mutants.out/outcomes.json  (campaign results)

Writes:
  reports/mutation/index.html   (mutation detail: killed / missed / unviable)
  reports/index.html            (entry page linking all reports)

Usage: python3 scripts/render_reports_html.py   (from the repository root)
"""

import html
import json
import subprocess
from datetime import datetime, timezone
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
MUTANTS_OUT = ROOT / "reports" / "mutation" / "mutants.out"
COVERAGE_HTML = Path("reports/coverage/html/index.html")
MUTATION_HTML = Path("reports/mutation/index.html")
INDEX_HTML = ROOT / "reports" / "index.html"

STATUS = {
    "CaughtMutant": ("killed", "caught"),
    "MissedMutant": ("missed", "missed"),
    "Unviable": ("unviable", "unviable"),
    "Timeout": ("timeout", "timeout"),
}

CSS = """
body { font-family: system-ui, sans-serif; margin: 2rem; color: #1a1a1a; }
h1 { font-size: 1.4rem; } h2 { font-size: 1.1rem; margin-top: 2rem; }
table { border-collapse: collapse; width: 100%; font-size: 0.85rem; }
th, td { border: 1px solid #ccc; padding: 0.3rem 0.5rem; text-align: left; vertical-align: top; }
th { background: #f0f0f0; }
.badge { display: inline-block; padding: 0.1rem 0.5rem; border-radius: 0.6rem; color: #fff; font-size: 0.75rem; }
.caught { background: #2e7d32; } .missed { background: #c62828; }
.unviable { background: #6a1b9a; } .timeout { background: #ef6c00; }
pre { background: #f7f7f7; padding: 0.5rem; overflow-x: auto; font-size: 0.75rem; }
details { cursor: pointer; }
.recap span { margin-right: 1.2rem; }
.meta { color: #666; font-size: 0.8rem; }
a { color: #1565c0; }
"""


def rustc_version() -> str:
    try:
        return subprocess.run(
            ["rustc", "--version"], capture_output=True, text=True, check=True
        ).stdout.strip()
    except Exception:
        return "unknown"


def load_mutation_report():
    mutants = json.loads((MUTANTS_OUT / "mutants.json").read_text(encoding="utf-8"))
    outcomes = json.loads((MUTANTS_OUT / "outcomes.json").read_text(encoding="utf-8"))
    by_name = {m["name"]: m for m in mutants}
    rows = []
    for entry in outcomes["outcomes"]:
        scenario = entry.get("scenario")
        if not isinstance(scenario, dict) or "Mutant" not in scenario:
            continue  # baseline
        name = scenario["Mutant"]["name"]
        mutant = by_name.get(name, {})
        span = mutant.get("span", {}).get("start", {})
        function = mutant.get("function", "")
        if isinstance(function, dict):
            function = function.get("name", "")
        rows.append(
            {
                "summary": entry["summary"],
                "name": str(name),
                "file": str(mutant.get("file", "?")),
                "line": span.get("line", 0),
                "col": span.get("column", 0),
                "function": str(function),
                "replacement": str(mutant.get("replacement", "")),
                "diff": str(mutant.get("diff", "")),
                "log_path": entry.get("log_path"),
            }
        )
    return outcomes, rows


def render_mutation_page(outcomes, rows) -> str:
    total = outcomes.get("total_mutants", len(rows))
    caught = outcomes.get("caught", 0)
    missed = outcomes.get("missed", 0)
    unviable = outcomes.get("unviable", 0)
    timeout = outcomes.get("timeout", 0)
    eligible = total - unviable
    score = (caught / eligible * 100) if eligible else 100.0
    version = outcomes.get("cargo_mutants_version", "?")

    order = {"MissedMutant": 0, "Timeout": 1, "Unviable": 2, "CaughtMutant": 3}
    rows.sort(key=lambda r: (order.get(r["summary"], 9), r["file"], r["line"], r["col"]))

    parts = [
        "<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'>",
        "<title>rrrdb — mutation report</title>",
        f"<style>{CSS}</style></head><body>",
        "<h1>Mutation report — rrrdb</h1>",
        f"<p class='meta'>generated on {datetime.now(timezone.utc):%Y-%m-%d %H:%M UTC}"
        f" — {html.escape(rustc_version())} — cargo-mutants {html.escape(str(version))}</p>",
        "<p class='recap'>"
        f"<span><b>{total}</b> mutants</span>"
        f"<span><b>{caught}</b> killed</span>"
        f"<span><b>{missed}</b> missed</span>"
        f"<span><b>{unviable}</b> unviable</span>"
        f"<span><b>{timeout}</b> timeouts</span>"
        f"<span><b>score: {score:.1f} %</b> (killed / eligible = {caught}/{eligible})</span>"
        "</p>",
        "<table><tr><th>Status</th><th>Mutant</th><th>Location</th>"
        "<th>Function</th><th>Replacement</th><th>Diff</th></tr>",
    ]
    for r in rows:
        label, cls = STATUS.get(r["summary"], (r["summary"], "unviable"))
        diff = html.escape(r["diff"]) or "—"
        parts.append(
            "<tr>"
            f"<td><span class='badge {cls}'>{label}</span></td>"
            f"<td>{html.escape(r['name'])}</td>"
            f"<td>{html.escape(r['file'])}:{r['line']}:{r['col']}</td>"
            f"<td>{html.escape(r['function'])}</td>"
            f"<td><code>{html.escape(r['replacement'])}</code></td>"
            f"<td><details><summary>diff</summary><pre>{diff}</pre></details></td>"
            "</tr>"
        )
    parts.append("</table></body></html>")
    return "\n".join(parts)


def render_index_page(outcomes) -> str:
    total = outcomes.get("total_mutants", 0)
    caught = outcomes.get("caught", 0)
    missed = outcomes.get("missed", 0)
    unviable = outcomes.get("unviable", 0)
    cov = "available" if (ROOT / COVERAGE_HTML).exists() else "not generated"
    return "\n".join(
        [
            "<!DOCTYPE html><html lang='en'><head><meta charset='utf-8'>",
            "<title>rrrdb — reports</title>",
            f"<style>{CSS}</style></head><body>",
            "<h1>rrrdb reports</h1>",
            f"<p class='meta'>generated on {datetime.now(timezone.utc):%Y-%m-%d %H:%M UTC}"
            f" — {html.escape(rustc_version())}</p>",
            "<ul>",
            f"<li><a href='../{COVERAGE_HTML}'>Code coverage (HTML)</a> — {cov}"
            " (<code>reports/coverage/lcov.info</code> for external tools)</li>",
            f"<li><a href='../{MUTATION_HTML}'>Mutation report (HTML)</a> — "
            f"{total} mutants: {caught} killed, {missed} missed, {unviable} unviable</li>",
            "</ul>",
            "</body></html>",
        ]
    )


def main() -> None:
    outcomes, rows = load_mutation_report()
    (ROOT / MUTATION_HTML).parent.mkdir(parents=True, exist_ok=True)
    (ROOT / MUTATION_HTML).write_text(render_mutation_page(outcomes, rows), encoding="utf-8")
    INDEX_HTML.write_text(render_index_page(outcomes), encoding="utf-8")
    print(f"  mutation page: {MUTATION_HTML}")
    print(f"  entry page: {INDEX_HTML.relative_to(ROOT)}")


if __name__ == "__main__":
    main()
