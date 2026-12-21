# Coding standards

Non-negotiable rules for source code in this repository. Validation commands are
defined in [`docs/testing-strategy.md`](docs/testing-strategy.md); workflow rules
are in [`AGENTS.md`](AGENTS.md).

## Rust quality

- **No `unwrap()` / `expect()` in production code.** Use `?`, explicit
  `Result` / `Option`, `match` / `if let`. `unwrap()` / `expect()` are allowed
  only in `#[cfg(test)]` code.
- **Dedicated error type.** Use the crate's `Error` enum; the caller must be
  able to distinguish every error. Do not use `anyhow`. Adding a dependency
  requires explicit approval.
- **Borrow before cloning.** Avoid unnecessary `.clone()`; justify any clone
  that is required.
- **Document public items.** Every public type, trait and function has rustdoc,
  with an `Examples` section when useful. See the [Comments](#comments) section
  for when doc comments may be omitted on self-explanatory items.
- **Strong typing.** Prefer newtypes and dedicated types over catch-all
  primitives when the type can enforce an invariant.

## Comments

- **Comments explain why, not what.** A comment should only be added when it
  explains something non-obvious that cannot be understood by reading the
  code alone — typically an invariant, a constraint from an external system
  (RRDtool oracle, file format), or a subtle interaction between modules.
- **No restating the code.** Do not add comments that merely repeat what the
  adjacent code already says (e.g. `// set x to 1` before `x = 1;`).
- **Doc comments on self-explanatory items are optional.** Public items whose
  names fully convey their purpose (simple enum variants, getters) do not
  need doc comments; add them only when the purpose is not obvious from the
  name.
- **Invariant comments are kept.** Comments justifying `unreachable!()`,
  `debug_assert!`, or safety-critical assumptions must be preserved — they
  explain why a guard can be omitted.

## Safety and linting

- **No dead code.** Dead code cannot be covered; no `#[allow(dead_code)]`
  without explicit user approval.
- **Clippy clean.** `cargo clippy --all-targets --all-features -- -D warnings` must pass.
- **100 % safe Rust.** The crate forbids `unsafe` (`#![forbid(unsafe_code)]`);
  keep it that way unless an ADR approves an exception.

## Guards and invariants

Prefer documented invariants or `debug_assert!` over runtime guards for states
that are provably unreachable in production. Keep runtime guards for caller
inputs (public API) and for genuinely possible states (for example a
misconfigured host clock). Do not add defensive branches that cannot be reached
and cannot be tested; they conflict with the 100 % coverage and mutation goals.

## Tests

- Every new logic or domain function in `src/` has unit tests in a
  `#[cfg(test)]` module.
- Keep code modular and decoupled so it can be tested and mutated
  (`cargo-mutants`).
- Test behavior through public interfaces where possible; tests should not
  depend on implementation details.

## API evolution

Until the first release, breaking API changes are allowed and should not be
deferred for semver reasons. After the first release, the public API follows
semver and any breaking change requires an explicit decision recorded in
[`docs/adr/`](docs/adr/).
