---
name: mutation-failure-triage
description: "Triage a failed nightly or manual GitHub Actions mutation campaign run from its logs, without changing the repository, and report proposed corrections."
disable-model-invocation: true
---

# Mutation failure triage

Triage a failed CI mutation campaign in read-only mode. The only output is a
Markdown report in the conversation; never edit files, commit, comment on
GitHub, or open issues. Respond in French, keeping code, paths and log quotes
verbatim.

## 1. Select and resolve the run

- Input: optional GitHub Actions run URL or ID from the user (often copied from
  the failure notification email). Extract the run ID from `/actions/runs/<id>`.
- If omitted, select the latest failed scheduled CI run:

  ```sh
  gh run list --workflow=ci.yml --event=schedule --status failure --limit 1 \
    --json databaseId,headSha,conclusion,url,createdAt
  ```

- Resolve metadata, including `headSha` and job conclusions:

  ```sh
  gh run view <run-id> --json headSha,event,status,conclusion,url,jobs
  ```

- Identify the mutation jobs in `jobs[]` by display name:
  - `mutants-full`: `full mutation campaign (nightly/manual)`
  - `mutants-i686`: `i686 mutation campaign (scoped, nightly/manual)`

  Analyze every failed mutation job (both when both failed), and ignore all
  other jobs, notably `quality` (`fmt, clippy, tests`) and `coverage`
  (`combined coverage (100% gate)`). If no mutation job failed, report that
  the run is **not a mutation failure**, name the failed non-mutation job(s),
  and stop.

## 2. Read-only evidence at `headSha`

Never run `git checkout`, `git switch`, `git fetch`, `git commit`, or any
command that changes the working tree, `.git`, or GitHub. Do not create or
modify any file, including temporary files. Read the code, tests, workflow and
`docs/mutation-triage.md` at the run's `headSha`, not from the current working
tree:

- if the commit is local (`git cat-file -e "<sha>^{commit}"`):
  `git show <sha>:<path>`;
- otherwise:
  `gh api "repos/{owner}/{repo}/contents/<path>?ref=<sha>" -H "Accept: application/vnd.github.raw+json"`.

## 3. Analyze each failed mutation job

Fetch the failed job log and run it through the read-only extractor in one
command:

```sh
gh run view <run-id> --job <job-databaseId> --log-failed \
  | python3 scripts/extract-mutation-log.py --ref <headSha>
```

The helper reads the log from stdin only, strips both real ESC escape sequences
and the literal `^[[...m` caret form emitted by `gh`, and prints canonical
`MISSED` / `TIMEOUT` / `UNTRIAGED` lines with coordinate (`file:line:col`),
mutation and function. It compares every extracted mutant with
`docs/mutation-triage.md` at `headSha` using `git show` for a local commit or
read-only `gh api` otherwise; it creates no files and makes no git or GitHub
state changes. Do not parse the log with ad-hoc regexes.

Classify the failure from the log:

- setup / checkout / container / image failure, or `coverage gate` failure
  before `==> cargo mutants`: **non-mutant failure**; quote the failing step
  and stop analyzing that job;
- `cargo mutants failed (rc=...)` or any other fatal error (exit codes other
  than 0/2/3): **non-mutant failure**; quote the fatal error and still report
  any missed/timeout entries already printed;
- `MISSED` / `TIMEOUT` entries and/or triage gate `UNTRIAGED` entries: **mutant
  failure**. cargo-mutants formats each skipped mutant as one
  `file:line:col: mutation` line (the gate prints the same line after its
  `UNTRIAGED mutant ...:` prefix).

Registry comparison (`--ref <headSha>` in the extractor) uses the same rule as
`scripts/check-mutant-triage.sh`: build the line-stable key `(file path, exact
mutation description)` from each `file:line:col: mutation` line, ignoring line
and column. Accept a mutant only when a file heading (`###` with the path in
backticks) in the `Equivalent mutants` or `Timeouts` section has a `Mutation`
cell containing that exact description in backticks (no substring or prefix
matching) and still has `Count` occurrences available; earlier lines consume
that count, and a `Count` cell covers identical occurrences of the same key. An
extracted mutant whose key is missing or exceeds its recorded count is printed
as `UNTRIAGED`, even when the log does not show a gate line (for example after
a fatal error). Coordinates in prose or historical tables do not satisfy a
mutant.

For every untriaged mutant, inspect the concerned code and existing tests at
`headSha` and report:

- coordinate (`file:line:col`) and mutation;
- concerned code (function/expression and why it matters);
- proposed classification: **real survivor**, **equivalent candidate**, or
  **timeout**;
- concrete proposed correction:
  - real survivor: the test to add/update (test name, assertion, expected
    behaviour);
  - equivalent candidate: add the entry to `docs/mutation-triage.md` with the
    exact line-stable key (file heading plus `cargo-mutants` mutation
    description) and the proof covering every supported width when the
    mutation is width-dependent, or update the existing entry's `Count` if
    the same key gained an occurrence; a pure line shift needs no change.
    State that equivalent decisions require human approval
    (`docs/testing-strategy.md` §7);
  - timeout: the entry to add to the Timeouts section of
    `docs/mutation-triage.md` with the same line-stable key and why it loops;
- one targeted verification command, for example
  `cargo test <test_name>` followed by
  `cargo mutants --file src/<file>.rs -F '<function-or-coordinate>'`
  (prefix `CARGO_BUILD_TARGET=i686-unknown-linux-gnu` for the i686 job), or
  `bash scripts/check-mutant-triage.sh <mutants.out directory>` for a
  documentation-only entry.

## 4. Report

Return only a Markdown report in the conversation, in French, with:

- run ID/URL, `headSha`, workflow event and failed mutation job(s);
- for each failed mutation job, separate sections for:
  1. **Untriaged mutants** with all fields above, grouped by coordinate when
     several mutations share the same `file:line`;
  2. **Already-triaged mutants** with coordinate, mutation and the registry
     entry/classification found at `headSha`;
  3. **Non-mutant failures** (setup, coverage gate, fatal `cargo-mutants`
     error), or "none".

Never write files, commit, modify GitHub, or open/comment on issues.
