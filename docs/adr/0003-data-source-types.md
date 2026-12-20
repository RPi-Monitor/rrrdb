# Data source types

The crate targets all RRDtool data source types: `GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`, `COUNTER`, `DCOUNTER` and `COMPUTE`. `GAUGE` and `DERIVE` are available first because the RPi-Monitor templates use only those; the remaining types are added progressively with their own semantics and differential tests. Until a type is implemented, it is rejected explicitly and never silently treated as `GAUGE`.
