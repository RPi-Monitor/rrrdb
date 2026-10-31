//! Smoke test (P10): the crate compiles and exposes its minimal public contract.

#[test]
fn crate_exposes_rrd_format_constants() {
    assert_eq!(rrrdb::RRD_MAGIC, *b"RRD\0");
    assert_eq!(rrrdb::RRD_VERSION, *b"0003\0");
}
