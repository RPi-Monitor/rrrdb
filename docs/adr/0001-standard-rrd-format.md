# Standard RRD format

The crate writes the standard binary RRD format (version `0003`), not a private format, so files are readable by `javascriptrrd` and the RRDtool oracle without patching. `rrdtool` is a test oracle only and never a runtime dependency.
