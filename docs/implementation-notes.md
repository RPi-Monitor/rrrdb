# Implementation notes

Non-normative notes about internal choices that are not architectural
decisions. The contracts live in [`docs/adr/`](adr/).

## Update resource bounds

`update` reads the whole file image, patches it in memory and writes the whole
image to the temporary file before the atomic rename. Memory and I/O are
therefore proportional to the file size, bounded by `MAX_FILE_SIZE` (ADR-015).

On top of the image, the parsed state and the update plan are proportional to
the header sections (`ds_cnt`, `rra_cnt`, `ds_cnt * rra_cnt` prep entries).
Ring-buffer writes are planned as one compact run per RRA and batch
(`Vec<RingRun>`), so a time jump saturating a large ring does not materialize
one plan entry per written cell; the only per-cell cost left is the in-memory
patch loop. `encode_ulong` / `encode_time_t` return stack buffers, and the
reader pre-sizes its buffer to the metadata length instead of growing it by
doubling.

The full in-memory image and the full temporary write are kept because the
atomic swap requires them (ADR-0018); a copy-patch of the temporary file would
still write the whole file on an ordinary filesystem and would add a new
fault-injection surface for `seek`.

## Performance baseline (`create` / `update`)

The baseline lives in the opt-in binary `tests/perf/main.rs` (`perf` Cargo
feature, `harness = false`; plain `cargo test` does not build or run it, while
`cargo clippy --all-targets --all-features -- -D warnings` checks it). It only
uses the public API and `/proc`, and writes its report to
`reports/perf/perf.md` (git-ignored).

```sh
cargo test --release --features perf --test perf -- --out-dir reports/perf
```

The default run takes about 20 s and generates ~60 MiB of files. The opt-in
`--stress` run adds the 1 GiB ADR-015-cap file (~4-5 min, ~1 GiB on disk); it
exists to validate the documented upper bound on demand, not as a nominal
profile or a routine gate. Keep `--out-dir` on a real disk: `/tmp` is often a
small tmpfs.

### Method

- Release profile, pinned toolchain `rustc 1.97.1`, reference host Linux
  x86_64 (AMD Ryzen 5 3500U), files on local btrfs.
- Per scenario and operation: 3 warm-up calls, then 30 measured calls; the
  tables report median, p95, min and max wall-clock time. `create` uses a
  fixed `cur_row = 0` (`create_with_cur_row`, ADR-023) so every call does
  identical work. For `update`, each iteration prepares a freshly created
  file before the timer starts, then times only the update call at the next
  step (or after 30 days for `time-jump`).
- Memory, faults and I/O come from a dedicated fresh child process per
  operation: `VmRSS` before the call, kernel high-water mark `VmHWM` after it,
  field 10 (`minflt`) of `/proc/self/stat`, and `rchar` / `wchar` of
  `/proc/self/io` before and after the call (read and write syscall byte
  counts; page-cache hits are included, storage I/O is not). A fresh `exec`
  resets `VmHWM`, so the numbers are not polluted by the parent's or a
  previous operation's peak. `peak growth` is `VmHWM(after) - VmRSS(before)`;
  `peak RSS` is the absolute `VmHWM` after the call.

### Reference results

Wall-clock time and memory/fault counters:

| scenario | file | op | median | p95 | min | max | peak RSS | peak growth | minor faults |
|---|---:|---|---:|---:|---:|---:|---:|---:|---:|
| `rpi-monitor` (1 GAUGE DS, the five RPi-Monitor AVERAGE RRAs) | 0.2 MiB | `create` | 4.2 ms | 4.4 ms | 3.9 ms | 4.6 ms | 2.7 MiB | 0 KiB | 0 |
| `rpi-monitor` | 0.2 MiB | `update` | 4.6 ms | 7.2 ms | 3.9 ms | 7.3 ms | 2.6 MiB | 0 KiB | 47 |
| `header-heavy` (64 DS x 128 RRA; 64 PDP and 8192 CDP prep entries) | 6.9 MiB | `create` | 27.2 ms | 31.6 ms | 25.2 ms | 32.4 ms | 3.3 MiB | 648 KiB | 162 |
| `header-heavy` | 6.9 MiB | `update` | 24.7 ms | 26.8 ms | 21.2 ms | 27.0 ms | 10.7 MiB | 8252 KiB | 1070 |
| `large-ring` (1 AVERAGE RRA, 6 553 088 rows) | 50.0 MiB | `create` | 166.6 ms | 184.9 ms | 156.3 ms | 195.3 ms | 2.6 MiB | 0 KiB | 0 |
| `large-ring` | 50.0 MiB | `update` | 169.2 ms | 209.4 ms | 149.4 ms | 216.0 ms | 52.4 MiB | 50 976 KiB | 7179 |
| `time-jump` (3 RRAs, 30-day update saturating 259 200 cells) | 2.0 MiB | `create` | 11.1 ms | 12.3 ms | 10.1 ms | 13.7 ms | 2.7 MiB | 0 KiB | 0 |
| `time-jump` | 2.0 MiB | `update` | 11.0 ms | 13.6 ms | 10.2 ms | 14.2 ms | 4.6 MiB | 1952 KiB | 2 |

I/O syscall counters (same child runs):

| scenario | op | read (`rchar`) | written (`wchar`) |
|---|---|---:|---:|
| `rpi-monitor` | `create` | 0.0 MiB | 0.2 MiB |
| `rpi-monitor` | `update` | 0.2 MiB | 0.2 MiB |
| `header-heavy` | `create` | 0.0 MiB | 6.9 MiB |
| `header-heavy` | `update` | 6.9 MiB | 6.9 MiB |
| `large-ring` | `create` | 0.0 MiB | 50.0 MiB |
| `large-ring` | `update` | 50.0 MiB | 50.0 MiB |
| `time-jump` | `create` | 0.0 MiB | 2.0 MiB |
| `time-jump` | `update` | 2.0 MiB | 2.0 MiB |

The numbers confirm the resource bounds above: `update` peak growth tracks the
whole-image read (one file-size buffer: 50.0 MiB for the 50 MiB file, 2.0 MiB
for the 2 MiB time-jump file; the 6.9 MiB header-heavy file also carries its
parsed prep state), while `create` stays near a flat ~2.6-3.3 MiB because it
streams the ring cells initialized to `NAN_UNKNOWN` (`U`) to the temporary
file instead of building the data cells in memory. `create` issues one file
size worth of writes and no reads; `update` reads and writes one file size.
`update` remains linear in file size and in the patched cells; the 30-day
jump over 259 200 cells costs a 11.0 ms update (including its 2 MiB read and
write), showing that writes are not planned or materialized one cell at a
time.

### Minimal performance objective

Target recorded here for issue #4 on the reference host, release profile, with
the profiles above:

- `rpi-monitor`: `create` <= 25 ms, `update` <= 50 ms;
- `header-heavy`: `create` <= 150 ms, `update` <= 300 ms;
- `large-ring` (50 MiB): `create` <= 1 s, `update` <= 2 s;
- `time-jump`: `create` <= 100 ms, `update` <= 150 ms;
- memory: `update` peak growth <= 1.25 x file size + 1 MiB; `create` peak RSS
  <= 16 MiB on files up to 50 MiB (data is streamed, not materialized);
- I/O: `create` writes <= 1.05 x file size + 64 KiB; `update` reads and writes
  each <= 1.05 x file size + 64 KiB.

The wall-clock ceilings leave at least a 5x margin over the measured medians;
the memory and I/O bounds encode the architectural limits rather than a timing
margin. The benchmark records these values for review; it does not assert
host-dependent ceilings. Any change that exceeds a ceiling needs a new
measurement and an explicit decision. Accepted limits: the numbers are
single-host reference values, not a portable SLA; the default run deliberately
stops at 50 MiB (~700x the largest nominal RPi-Monitor profile of ~70 KiB,
ADR-015), while the absolute `MAX_FILE_SIZE = 1 GiB` bound is enforced by the
sparse-file and validation tests and can be measured with `--stress` when
changing I/O or atomic-write code.
