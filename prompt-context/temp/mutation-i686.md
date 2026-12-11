# i686 mutation campaign (audit action A14 / MU-2)

**Date:** 2026-12-08
**Host:** x86_64 Linux, pinned toolchain (`rust-toolchain.toml`), cargo-mutants 27.1.0
**Target:** `i686-unknown-linux-gnu` (measurement proxy only, not a supported target — ADR-007/ADR-013)

## Purpose

The reference mutation campaign runs on x86_64 (`scripts/generate-reports.sh`,
ADR-029). On that host the two `<<`/`>>` mutants of `AlignedReader::read_time_t`
(`src/format.rs:433`) are equivalent because `TIME_T_SIZE == 8` and therefore
`shift = 64 - 8*8 = 0` (ADR-021 n°2). MU-2 (P62 mutation audit) proposed a 32-bit
mutation campaign to kill them directly: on a 32-bit target `shift = 32` and the
swapped shifts produce wrong values that the unit tests catch.

cargo-mutants 27.1.0 has no `--target` flag; the target is selected with the
`CARGO_BUILD_TARGET=i686-unknown-linux-gnu` environment variable, which
cargo-mutants forwards to its cargo invocations (verified: `--target
i686-unknown-linux-gnu` appears in the per-mutant build logs). On an x86_64 host
the i686 test binaries run natively; on any other host they need QEMU (e.g.
`qemu-i386-static` via binfmt) — this is how the P81 CI job will run the script.

## Reproduce

```sh
./scripts/run-mutants-i686.sh          # scoped gate run (src/format.rs), output reports/mutation-i686/
./scripts/run-mutants-i686.sh --full   # whole-crate evidence run, output reports/mutation-i686-full/
```

`reports/` is excluded from version control; this document records the results.

## Results

### Scoped run (default, CI gate) — `src/format.rs` only

177 mutants tested in 2 min (auto test timeout 20 s):

| Outcome | Count | Detail |
|---|---|---|
| caught | 153 | **including both `src/format.rs:433` mutants** (`<<` ↔ `>>` in `read_time_t`) — the MU-2 target-specific equivalents are killed on 32 bits |
| missed | 1 | `src/format.rs:674:47` (`2 * ULONG_SIZE` → `2 + ULONG_SIZE`) — documented equivalent ADR-021 n°3, referenced in `prompt-context/decisions.md`, so the script's triage gate passes (exit 0) |
| unviable | 23 | structural noise, same category as the x86_64 campaign (STRATEGIE_TESTS §3.4) |
| timeouts | 0 | |

### Full run (`--full`, evidence) — whole crate

594 mutants tested in 8 min: **512 caught, 48 unviable, 2 timeouts, 32 missed**.

- The 2 timeouts are the known `strtod_prefix` infinite loops (`src/pdp.rs:66`,
  `src/pdp.rs:74`, killed by the 20 s timeout), identical to the x86_64 campaign
  (ADR-029).
- Of the 32 missed, 11 are the shared documented equivalents already triaged in
  ADR-029 (all except the two `format.rs:433` mutants, which this run kills).
- The remaining 21 are mutants outside `format.rs` that are killed on x86_64
  only by the oracle-gated integration tests. Those tests are compiled out on
  32-bit hosts (`#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]`
  in `tests/integration/`) because the host `rrdtool` oracle writes 64-bit
  files; on i686 only the 272 lib tests + 44 integration tests run. These 21 are
  **not** equivalences: they are caught by the reference x86_64 campaign and by
  the armhf docker runs where the oracle matches the pointer width.

## Conclusion

MU-2 is closed: the two `read_time_t` shift mutants no longer rest on the
"shift == 0 on x86_64" equivalence argument alone — they are directly killed by
the test suite on a 32-bit target (`src/format.rs:433:18` and `:433:36` in
`reports/mutation-i686/mutants.out/caught.txt`). The reference mutation metric
remains the x86_64 campaign (ADR-029); the i686 scoped run is a supplementary
gate. The P81 CI job runs `./scripts/run-mutants-i686.sh` (scoped) — natively on
x86_64 runners, under QEMU elsewhere. Recorded as ADR-030.
