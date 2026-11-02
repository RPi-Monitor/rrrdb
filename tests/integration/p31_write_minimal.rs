//! P31 — integration tests of the minimal file writer against the rrdtool
//! oracle (test-only, never a runtime dependency of the crate).

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf); see p02_format_skeleton.rs for the rationale.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::path::PathBuf;
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::process::Command;

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn temp_rrd(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
}

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn rrdtool(args: &[&str], path: &std::path::Path) -> std::process::Output {
    Command::new("rrdtool")
        .args(args)
        .arg(path)
        .output()
        .expect("rrdtool must be installed for tests (oracle)")
}

/// The metadata written by `write_skeleton` must match what the rrdtool
/// oracle reads back (`info` and `dump`).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn skeleton_metadata_matches_rrdtool_info_and_dump() {
    let path = temp_rrd("rrrdb_p31_info.rrd");
    let _ = std::fs::remove_file(&path);
    let spec = rrrdb::SkeletonSpec::default();
    rrrdb::write_skeleton(&path, &spec).unwrap();

    let total = rrrdb::skeleton_len(spec.row_cnt).unwrap();
    let header_size = total - spec.row_cnt as usize * 8; // data section = rows * 8

    let out = rrdtool(&["info"], &path);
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
        "last_update = 0",
        &format!("header_size = {header_size}"),
    ] {
        assert!(
            info.contains(expected),
            "rrdtool info missing {expected:?}\n{info}"
        );
    }

    let out = rrdtool(&["dump"], &path);
    assert!(
        out.status.success(),
        "rrdtool dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let dump = String::from_utf8_lossy(&out.stdout);
    for expected in [
        "<version>0003</version>",
        "<step>10</step>",
        "<lastupdate>0</lastupdate>",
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
    assert_eq!(nan_rows, spec.row_cnt as usize, "expected only NaN rows");

    std::fs::remove_file(&path).unwrap();
}

/// A file truncated inside the data section must be rejected by the oracle:
/// the computed total size is what makes the file valid.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn truncated_file_is_rejected_by_rrdtool() {
    let path = temp_rrd("rrrdb_p31_truncated.rrd");
    let _ = std::fs::remove_file(&path);
    let spec = rrrdb::SkeletonSpec::default();
    rrrdb::write_skeleton(&path, &spec).unwrap();
    let full_len = rrrdb::skeleton_len(spec.row_cnt).unwrap();
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(bytes.len(), full_len);

    // Truncate in the middle of the data section.
    std::fs::write(&path, &bytes[..full_len / 2]).unwrap();
    let out = rrdtool(&["info"], &path);
    assert!(
        !out.status.success(),
        "rrdtool info must reject a truncated file"
    );

    std::fs::remove_file(&path).unwrap();
}
