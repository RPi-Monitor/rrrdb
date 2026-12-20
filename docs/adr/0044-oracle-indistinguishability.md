# Oracle indistinguishability

For identical operations on the supported perimeter, a new RRD file produced by `rrrdb` must not be distinguishable from one produced by the RRDtool oracle. This is why `create` randomizes `cur_row`, why update semantics follow `rrd_update.c` and why the differential suite exists; every accepted difference is explicit and documented in `docs/differential-tests.md`.
