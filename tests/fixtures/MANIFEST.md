# rrdtool reference fixtures

- Oracle: `RRDtool 1.11.0  Copyright by Tobias Oetiker <tobi@oetiker.ch>`
- Generated: 2026-10-31 13:34 UTC
- Regenerate with: `./tests/fixtures/generate.sh`

All timestamps are fixed (start=1700000000, step=10 seconds), so the text
fixtures are deterministic across regenerations. Binary .rrd files are
written to `rrd/` (git-ignored) and are not golden files.

## Cases
- `minimal` — `minimal.info.txt`, `minimal.dump.xml`, `minimal.fetch.txt`
- `multi_ds` — `multi_ds.info.txt`, `multi_ds.dump.xml`, `multi_ds.fetch.txt`
- `multi_rra` — `multi_rra.info.txt`, `multi_rra.dump.xml`, `multi_rra.fetch.txt`, `multi_rra.fetch_r60.txt`
- `numeric` — `numeric.info.txt`, `numeric.dump.xml`, `numeric.fetch.txt`
- `time_boundaries` — `time_boundaries.info.txt`, `time_boundaries.dump.xml`, `time_boundaries.fetch.txt`, `time_boundaries.errors.txt`
- `unknown` — `unknown.info.txt`, `unknown.dump.xml`, `unknown.fetch.txt`
