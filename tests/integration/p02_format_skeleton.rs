//! P02 — integration test of the RRD version 0003 minimal file layout.
//!
//! Checks that the generated file is recognized by the `rrdtool` oracle
//! (test-only, never a runtime dependency of the crate).

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf). Other 32-bit ABIs (e.g. i386, double alignment 4) produce a
// layout no supported reader expects, so the oracle check is skipped there.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::process::Command;

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use crate::common::{create_det, minimal_spec, temp_dir};

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf). Other 32-bit ABIs (e.g. i386, double alignment 4) produce a
// layout no supported reader expects, so the oracle check is skipped there.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn minimal_rrd_is_recognized_by_rrdtool_info() {
    let dir = temp_dir("p02", "info");
    let path = dir.path().join("minimal.rrd");
    create_det(&minimal_spec(&path)).unwrap();

    // Direct structural checks.
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..4], b"RRD\0");
    assert_eq!(&bytes[4..9], b"0003\0");
    let state = rrrdb::RrdState::open(&path).unwrap();
    assert_eq!(bytes.len(), state.layout.total_len);

    // Oracle: rrdtool info must recognize the file (available in tests only).
    let output = Command::new("rrdtool")
        .arg("info")
        .arg(&path)
        .output()
        .expect("rrdtool must be installed for tests (oracle)");
    assert!(
        output.status.success(),
        "rrdtool info failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let info = String::from_utf8_lossy(&output.stdout);
    assert!(
        info.contains("rrd_version = \"0003\""),
        "expected version 0003"
    );
    assert!(
        info.contains("ds[value].type = \"GAUGE\""),
        "expected GAUGE DS"
    );
    assert!(
        info.contains("rra[0].cf = \"AVERAGE\""),
        "expected AVERAGE RRA"
    );
    assert!(info.contains("step = 10"), "expected step 10");
}
