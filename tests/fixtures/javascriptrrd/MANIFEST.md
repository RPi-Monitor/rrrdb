# javascriptrrd fixture — target reader for P51

Vendored copy of the JavaScript RRD reader embedded in **RPi-Monitor 2.13**,
used by the P51 integration tests (`tests/integration/p51_javascriptrrd.rs`)
to prove that files written by the crate are read, unmodified, by the target
consumer.

## Provenance

| Field | Value |
|---|---|
| Repository | `RPi-Monitor/RPi-Monitor` (github.com) |
| Tag | `v2.13` (tag object `8a124dccf407a22e5936bff9db26ca0ed4377e31`) |
| Commit | `dc8e5702772016af6d2a900d54781e25964b2159` |
| Source path | `src/usr/share/rpimonitor/web/js/javascriptrrd/` |
| Retrieved | 2026-08-08, via the GitHub API (`get_file_contents`, `refs/tags/v2.13`) |
| License | MIT (headers preserved in the vendored files) |

## Files

| File | Git blob SHA-1 | SHA-256 | Bytes |
|---|---|---|---|
| `rrdFile.js` | `90142e4c45dcb688041905b476361e7616100700` | `c9b6c9b2b0ddd94c36460ea6e187aa318281fb7108075f27159c85ed63de3089` | 13139 |
| `binaryXHR.js` | `41297198257946c98a9cbdbd232921aef1357d7a` | `a2651c86311310bf30482bd4aa7bf87089ec801a27b0921887afa5092cb828ff` | 7070 |

Only `rrdFile.js` (the reader) and `binaryXHR.js` (its `BinaryFile` byte
accessor) are vendored; the flot/multi-file UI layers are not needed to read
a `.rrd` file.

## Regeneration / verification

`tests/fixtures/fetch-javascriptrrd.sh` re-downloads both files from
`raw.githubusercontent.com` at the pinned commit and verifies the SHA-256
above before replacing the vendored copies:

```sh
./tests/fixtures/fetch-javascriptrrd.sh --check   # verify only, no write
./tests/fixtures/fetch-javascriptrrd.sh           # re-download + verify + write
```
