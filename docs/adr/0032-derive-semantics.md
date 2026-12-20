# DERIVE semantics

Readings and differences follow the oracle's `rrd_diff`: the first signed digit run is parsed, mixed signs yield unknown, two negative readings keep a negative difference, and `-0` is preserved. `update` rejects non-finite, non-integer or 29+ character signed-decimal DERIVE values with `Error::InvalidSpec` instead of reproducing the oracle CLI's silent truncation.
