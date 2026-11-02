//! P02 — integration test of the RRD version 0003 file skeleton.
//!
//! Checks that the generated file is recognized by the `rrdtool` oracle
//! (test-only, never a runtime dependency of the crate).

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf). Other 32-bit ABIs (e.g. i386, double alignment 4) produce a
// layout no supported reader expects, so the oracle check is skipped there.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::path::PathBuf;
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::process::Command;

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn temp_rrd(name: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(name)
}

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf). Other 32-bit ABIs (e.g. i386, double alignment 4) produce a
// layout no supported reader expects, so the oracle check is skipped there.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn skeleton_is_recognized_by_rrdtool_info() {
    let path = temp_rrd("rrrdb_p02_integration.rrd");
    // write_skeleton never overwrites (ADR-005): clean up any leftover first.
    let _ = std::fs::remove_file(&path);
    let spec = rrrdb::SkeletonSpec::default();
    rrrdb::write_skeleton(&path, &spec).unwrap();

    // Direct structural checks.
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..4], b"RRD\0");
    assert_eq!(&bytes[4..9], b"0003\0");
    assert_eq!(bytes.len(), rrrdb::skeleton_len(spec.row_cnt).unwrap());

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

    std::fs::remove_file(&path).unwrap();
}
