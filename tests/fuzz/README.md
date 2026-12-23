# rrrdb fuzz harness (P71)

Development-only [cargo-fuzz](https://github.com/rust-fuzz/cargo-fuzz) harness
for the `rrrdb` crate. This crate is **not part of the shipped library**: it
is a separate workspace (`[workspace]` in its own `Cargo.toml`), excluded from
the root package (`exclude` in `../../Cargo.toml`), and depends on the library
by path only. `libfuzzer-sys` is a dependency of *this* harness, never of
`rrrdb` itself (ADR-008: the delivered crate stays std-only).

## Targets

| Target | What it fuzzes |
|---|---|
| `fuzz_reader` | `RrdState::from_bytes` on raw bytes and on mutated valid files — must never panic, only return structured errors |
| `fuzz_update` | `update` on a corrupted/mutated or valid file on disk, with values for every input DS type — must never panic and never leave a partial file |
| `fuzz_spec` | `CreateSpec::validate` on specs decoded from raw bytes (every DS type, including COMPUTE RPN programs) — must never panic |
| `fuzz_time` | `RrdState::resolve_time` on raw bytes and mutated valid files with fuzz-derived timestamps — must never panic and keep the `ResolvedTime` invariants (P111) |

The shared `base_image()` contains all seven DS types (six input types plus a
COMPUTE DS), so the reader, update and time targets mutate and exercise the
new-type parsing and update paths as well.

## Running a campaign

Requires a nightly toolchain with the `rust-src` component (cargo-fuzz ≥ 0.12
builds with AddressSanitizer and `-Zbuild-std` by default, which needs
`rust-src`) and `cargo-fuzz`:

```sh
cargo install cargo-fuzz --locked   # 0.13.2
rustup toolchain install nightly --component rust-src
```

Run the campaigns **from the repository root**, passing the harness directory
explicitly with `--fuzz-dir`: by default cargo-fuzz looks for a `fuzz/`
directory at the workspace root, but this harness lives in `tests/fuzz`
(verified with cargo-fuzz 0.13.2 — without `--fuzz-dir` the run fails with
`could not read the manifest file: <root>/fuzz/Cargo.toml`):

```sh
cargo +nightly fuzz list --fuzz-dir tests/fuzz
cargo +nightly fuzz run --fuzz-dir tests/fuzz fuzz_reader -- -max_total_time=300
cargo +nightly fuzz run --fuzz-dir tests/fuzz fuzz_update -- -max_total_time=300
cargo +nightly fuzz run --fuzz-dir tests/fuzz fuzz_spec   -- -max_total_time=300
cargo +nightly fuzz run --fuzz-dir tests/fuzz fuzz_time   -- -max_total_time=300
```

Corpus and crash artifacts are written to `tests/fuzz/corpus/` and
`tests/fuzz/artifacts/` (both gitignored).

## From crash to regression test

Any crash found by a campaign must be minimized (`cargo +nightly fuzz cmin --fuzz-dir tests/fuzz <target>`)
and then replayed as a **deterministic** case in
`tests/integration/p71_fuzz.rs` (fixed-seed PRNG, no libfuzzer), so the fix is
protected by the normal `cargo test` gates and the coverage/mutation reports.
