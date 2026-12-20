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
