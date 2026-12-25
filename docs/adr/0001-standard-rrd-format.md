# Standard RRD format

The crate writes the standard binary RRD format, not a private format. Files are readable by the RRDtool oracle without patching, and crate-written files that do not contain `DCOUNTER` or `DDERIVE` are also readable by the `javascriptrrd` reader embedded in RPi-Monitor 2.13. `create` writes version `0003`, or version `0005` when at least one data source is `DCOUNTER` or `DDERIVE`, matching RRDtool 1.11.0; `update` preserves the version header of foreign files. `rrdtool` is a test oracle only and never a runtime dependency.
