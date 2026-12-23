# Data source types

The crate supports all RRDtool data source types: `GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`, `COUNTER`, `DCOUNTER` and `COMPUTE`. All seven can be created, read, updated and re-read; their oracle-verified PDP semantics, on-disk storage, API limits and reader behaviour are frozen in [`docs/ds-types.md`](../ds-types.md), with differential proof against RRDtool 1.11.0. A type is never silently treated as `GAUGE`, and unrecognized type names are rejected explicitly with `Error::UnsupportedDsType`.
