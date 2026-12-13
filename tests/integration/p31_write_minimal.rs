//! P31 — integration tests of the minimal file writer against the rrdtool
//! oracle (test-only, never a runtime dependency of the crate).

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf); see p02_format_skeleton.rs for the rationale.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use crate::common::{create_det, minimal_spec, rrdtool_output, temp_dir};

/// The metadata written by `create` must match what the rrdtool oracle reads
/// back (`info` and `dump`), including `header_size`.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn minimal_metadata_matches_rrdtool_info_and_dump() {
    let dir = temp_dir("p31", "info");
    let path = dir.path().join("info.rrd");
    let spec = minimal_spec(&path);
    create_det(&spec).unwrap();

    let state = rrrdb::RrdState::open(&path).unwrap();
    let header_size = state.layout.data_off;
    let row_cnt = spec.archives[0].rows as usize;

    let out = rrdtool_output(&["info"], &path);
    assert!(
        out.status.success(),
        "rrdtool info failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let info = String::from_utf8_lossy(&out.stdout);
    // rrdtool prints floats with the locale decimal separator (`,` under
    // e.g. fr_FR, `.` otherwise); normalize before comparing.
    let info = info.replace(',', ".");
    for expected in [
        "rrd_version = \"0003\"",
        "ds[value].type = \"GAUGE\"",
        "ds[value].minimal_heartbeat = 600",
        "ds[value].min = NaN",
        "ds[value].max = NaN",
        "ds[value].last_ds = \"U\"",
        "ds[value].value = NaN",
        "ds[value].unknown_sec = 0",
        "rra[0].cf = \"AVERAGE\"",
        "rra[0].rows = 10",
        "rra[0].pdp_per_row = 1",
        "rra[0].xff = 5.0000000000e-01",
        "rra[0].cur_row = 0",
        "rra[0].cdp_prep[0].value = NaN",
        "step = 10",
        "last_update = 10",
        &format!("header_size = {header_size}"),
    ] {
        assert!(
            info.contains(expected),
            "rrdtool info missing {expected:?}\n{info}"
        );
    }

    let out = rrdtool_output(&["dump"], &path);
    assert!(
        out.status.success(),
        "rrdtool dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dump = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "<version>0003</version>",
        "<step>10</step>",
        "<lastupdate>10</lastupdate>",
        "<name> value </name>",
        "<type> GAUGE </type>",
        "<minimal_heartbeat>600</minimal_heartbeat>",
        "<min>NaN</min>",
        "<max>NaN</max>",
        "<last_ds>U</last_ds>",
        "<value>NaN</value>",
        "<cf>AVERAGE</cf>",
        "<pdp_per_row>1</pdp_per_row>",
    ] {
        assert!(
            dump.contains(expected),
            "rrdtool dump missing {expected:?}\n{dump}"
        );
    }
    // The data ring buffer holds exactly `rows` NaN (unknown) values.
    let nan_rows = dump.matches("<row><v>NaN</v></row>").count();
    assert_eq!(nan_rows, row_cnt, "expected only NaN rows");
}

/// A file truncated inside the data section must be rejected by the oracle:
/// the computed total size is what makes the file valid.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn truncated_file_is_rejected_by_rrdtool() {
    let dir = temp_dir("p31", "truncated");
    let path = dir.path().join("truncated.rrd");
    create_det(&minimal_spec(&path)).unwrap();
    let full_len = rrrdb::RrdState::open(&path).unwrap().layout.total_len;
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), full_len);

    // Truncate in the middle of the data section.
    std::fs::write(&path, &bytes[..full_len / 2]).unwrap();
    let out = rrdtool_output(&["info"], &path);
    assert!(
        !out.status.success(),
        "rrdtool info must reject a truncated file"
    );
}
