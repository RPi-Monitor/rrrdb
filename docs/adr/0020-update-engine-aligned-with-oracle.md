# Update engine aligned with the oracle

PDP alignment, the JKammler split of the open PDP, `pdp_prep`/`cdp_prep` state, native `u_cnt` encoding and ring-write semantics reproduce RRDtool 1.11.0 (`rrd_update.c`). The differential suite (`tests/integration/p50_differential.rs`) compares `rrdtool info` and `rrdtool fetch` against the crate, and the verified semantics are documented in `docs/differential-tests.md`.
