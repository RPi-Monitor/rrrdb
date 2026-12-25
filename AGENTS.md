# Repository and architecture directives for AI agents

This document describes the repository organization and the rules that apply to any AI working on the `rrrdb` Rust crate.

## 1. Project

`rrrdb` is a pure Rust library (std-only, no FFI, no `rrdtool` at runtime) that creates and updates RRD files in the standard `0003` format, or `0005` when a file contains `DCOUNTER` or `DDERIVE`, matching RRDtool 1.11.0; `update` preserves the existing version header. Within the supported perimeter, a file produced by `rrrdb` must not be distinguishable from one produced by the RRDtool 1.11.0 oracle by the same operations; accepted differences are documented in `docs/differential-tests.md`. The full Rust port of RPi-Monitor is a separate project that will link `rrrdb` statically; `javascriptrrd` (RPi-Monitor 2.13) is the target consumer of the `0003` files and rejects `0005`.

Permanent goals: 100% coverage (lines/regions/branches) and 100% mutation testing on eligible non-equivalent mutants. All RRDtool data source types are supported; supported platforms are Linux x86_64, i686, arm64 and armhf.

## 2. Repository structure

```text
rrrdb/
├── .github/workflows/           # CI (ci.yml) + CI image publication (ci-image.yml)
├── docker/ci/Dockerfile         # CI environment image (published to GHCR)
├── docs/
│   ├── adr/                     # Architecture decisions (0001-…)
│   ├── agents/                  # Skill conventions (issues, triage, domain)
│   ├── differential-tests.md    # Differential protocol and accepted differences
│   ├── javascriptrrd-compat.md  # javascriptrrd compatibility
│   ├── mutation-triage.md       # Mutation triage registry
│   ├── oracle-notes.md          # Facts verified against the RRDtool oracle
│   ├── implementation-notes.md  # Implementation notes (resource bounds)
│   ├── portability-resources.md # Portability and resources
│   ├── run-tests.md             # Test prerequisites and commands
│   ├── testing-strategy.md      # Test, coverage and mutation goals
│   └── update-integrity.md      # Integrity guarantees and limits
├── reports/                     # Generated reports, ignored by Git
├── scripts/                     # Report, coverage, mutant and triage scripts
├── src/                         # Rust code
├── tests/                       # Unit and integration tests
├── AGENTS.md                    # These directives
├── CODING_STANDARDS.md          # Non-negotiable coding rules
├── GLOSSARY.md                  # Domain vocabulary
├── README.md
└── Cargo.toml
```

## 3. Mandatory context

- Before any modification, read `GLOSSARY.md`, the applicable ADRs in `docs/adr/`, `CODING_STANDARDS.md` and `docs/testing-strategy.md`.
- Before writing tests, read `docs/testing-strategy.md` and, if the format or update engine is involved, `docs/differential-tests.md` and `docs/oracle-notes.md`.
- Work tracking lives in GitHub Issues; there is no longer a roadmap or local plans in the repository.

## 4. Issue- and skill-driven work

- Work follows Matt Pocock's model: GitHub issues are the single source of tracking, and skills are invoked by mention (`@implement`, `@code-review`, `@grill-with-docs`, etc.).
- Handle one issue at a time, in dependency order (`blocked-by`). Do not start a blocked issue.
- Do not create new `Pxxx` identifiers; `Pxxx` mentions still present in code, tests and historical documents are kept as-is (opportunistic cleanup only).
- An audit recommendation is not an order to modify code: verify the finding, present the options and ask for a decision when a point is debatable or out of scope.
- Code simplifications already decided are out of scope for documentation: they are handled in dedicated tickets.

## 5. Code, test and validation rules

- Code rules are defined in `CODING_STANDARDS.md`.
- Test, coverage and mutation goals and procedures are defined in `docs/testing-strategy.md`.
- Follow the layers, interfaces, conventions and test practices already present in the repository.
- Each ticket modifying `src/*.rs` runs at minimum `cargo fmt --check`, `cargo clippy --all-targets --all-features -- -D warnings`, `cargo test` and combined coverage (100% production).
- Mutation testing is not part of day-to-day development: the full x86_64 campaign and the scoped i686 campaign run every night in CI, and on explicit request (`workflow_dispatch` or local scripts with `--mutation`), with triage in `docs/mutation-triage.md`. Do not run `cargo mutants` by default during development.
- A test must fail without the intended behavior and verify the expected state, not merely the absence of a panic. For concurrent behavior, provoke a **stale snapshot** (file reread then rewritten) rather than a race between threads, to stay deterministic.
- Documentation and tests in the same commit say the same thing: a guarantee written in `docs/` is verified by a test in that commit.

## 6. Language and shell commands

- Interaction with the user: French.
- Code, code comments, error messages, steering documents (`AGENTS.md`, instructions) and reference documentation (`README.md`, `docs/`, `GLOSSARY.md`, `CODING_STANDARDS.md`): English.
- Prefix shell commands with `rtk` where relevant (e.g. `rtk git status`, `rtk ls`, `rtk grep`, `rtk diff`).

## 7. ADR before writing

Every architecture decision recorded in `docs/adr/` goes through two distinct validations:

1. **Explanation**: the decision is presented in plain language — problem, options compared, chosen option, why, consequences and risks, rejected alternative. The user must be able to form an opinion before deciding.
2. **Text validation**: the full ADR text is presented to the user before any write to `docs/adr/`. No entry is created or modified before this explicit validation of the text.

Agreement on the principle is not validation of the text. Each decision occupies a file `docs/adr/NNNN-short-title.md` (4-digit number, never renumbered, one decision per file) in the brief format of existing ADRs. Mutant triage evidence goes in `docs/mutation-triage.md`, oracle-verified facts in `docs/oracle-notes.md`, process rules in `CODING_STANDARDS.md` or `docs/testing-strategy.md`: these are not ADRs.

## 8. Commits

- One atomic commit per logical unit, without mixing unrelated changes.
- A commit carries a single logical unit: a refactor mixes neither style cleanup nor external link remapping. Review fixes follow in the same commit or in a separate `fix:` commit.
- A design change or architecture decision outside the scope of an issue requires explicit user agreement, and the corresponding ADR follows the procedure in §7.

### Branch + PR workflow

All issue work happens on a **dedicated branch**, never directly on `main`:

1. `git checkout main && git pull`
2. `git checkout -b feat/issue-N-slug` (prefixes: `feat/`, `fix/`, `docs/`, `chore/`)
3. `@implement` implements and commits on the branch
4. `git push -u origin feat/issue-N-slug`
5. Create the PR (`gh pr create --title "..." --body "..."`)
6. `@code-review` reviews the PR (Standards + Spec axes)
7. Merge via the PR

Rerun `@code-review` after follow-up commits touching `src/` or format/architecture decisions.

The branch protection rule on `main` (created, becomes active when the repo becomes public) will make this step mandatory: PR + required status checks before merge.

## Agent skills

### Issue tracker

Issues and specs live in GitHub Issues (`RPi-Monitor/rrrdb`). See `docs/agents/issue-tracker.md`.

### Triage labels

Default vocabulary of the five triage roles (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

`single-context` layout (`GLOSSARY.md` and `docs/adr/` at the root). See `docs/agents/domain.md`.
