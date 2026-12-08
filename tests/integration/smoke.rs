//! Smoke test (P10): the crate compiles and exposes its minimal public contract.

#[test]
fn crate_exposes_rrd_format_constants() {
    // P64 A16/CA-3: RRD_MAGIC/RRD_VERSION are format-internal constants, no
    // longer re-exported; the contract check now verifies the public types.
    let spec = rrrdb::CreateSpec {
        path: std::path::PathBuf::from("/dev/null"),
        start: rrrdb::Timestamp::At(1),
        step: 10,
        data_sources: vec![rrrdb::DataSourceSpec {
            name: "v".into(),
            ds_type: rrrdb::DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: vec![rrrdb::ArchiveSpec {
            cf: rrrdb::ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 10,
        }],
        overwrite: false,
    };
    assert!(spec.validate().is_ok());
    let _ = rrrdb::Error::InvalidSpec("x".into());
}
