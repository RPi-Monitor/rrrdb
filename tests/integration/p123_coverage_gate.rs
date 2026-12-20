//! P123: positive and negative tests of the combined-coverage gate
//! (`scripts/check_coverage_gate.py`) on synthetic lcov fixtures. The gate
//! must fail when a production line or branch is uncovered, and must ignore
//! #[cfg(test)] code and non-src records (docs/testing-strategy.md §2).

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::{temp_dir, TempDir};

/// Fixture source: production `add` (lines 1-6), a #[cfg(test)] helper with
/// braces in a char literal and a string (lines 8-13), and a #[cfg(test)]
/// test module (lines 15-21). Line numbers matter: the synthetic lcov below
/// references them.
const FIXTURE_SOURCE: &str = r#"pub fn add(a: u64, b: u64) -> u64 {
    if b == 0 {
        return a;
    }
    a + b
}

#[cfg(test)]
pub(crate) fn helper() -> u64 {
    let _ = '{';
    let _ = format!("{ not code }");
    42
}

#[cfg(test)]
mod tests {
    #[test]
    fn it_works() {
        assert_eq!(super::add(1, 2), 3);
    }
}
"#;

/// Writes the fixture source and a synthetic lcov in a fresh temporary
/// directory; `da3` is the execution count of production line 3, `br1` the
/// taken count of production branch 2,0,1. Returns the temporary directory
/// (kept alive by the caller so the RAII cleanup does not delete the
/// fixtures before the gate runs).
fn write_fixture(tag: &str, da3: u32, br1: &str) -> TempDir {
    let dir = temp_dir("p123", tag);
    let src_dir = dir.path().join("src");
    std::fs::create_dir_all(&src_dir).unwrap();
    let src = src_dir.join("lib.rs");
    std::fs::write(&src, FIXTURE_SOURCE).unwrap();
    // A non-src record with an uncovered line: the gate must ignore it.
    let other = dir.path().join("tests/integration/foo.rs");
    let lcov = format!(
        "TN:\n\
         SF:{src}\n\
         DA:1,1\n\
         DA:2,1\n\
         DA:3,{da3}\n\
         DA:5,1\n\
         DA:9,0\n\
         DA:10,0\n\
         DA:11,0\n\
         DA:12,0\n\
         DA:16,0\n\
         DA:19,0\n\
         LF:10\n\
         LH:4\n\
         BRDA:2,0,0,1\n\
         BRDA:2,0,1,{br1}\n\
         BRDA:11,0,0,-\n\
         BRF:3\n\
         BRH:2\n\
         end_of_record\n\
         SF:{other}\n\
         DA:1,0\n\
         LF:1\n\
         LH:0\n\
         end_of_record\n",
        src = src.display(),
        other = other.display(),
    );
    let lcov_path = dir.path().join("lcov.info");
    std::fs::write(&lcov_path, lcov).unwrap();
    dir
}

/// Runs the coverage gate on `lcov`, returns (exit code, stderr).
fn run_gate(lcov: &Path) -> (i32, String) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/check_coverage_gate.py");
    let out = Command::new("python3")
        .arg(script)
        .arg(lcov)
        .output()
        .expect("python3 must be installed to run the coverage gate tests");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn accepts_full_coverage_and_ignores_cfg_test_and_non_src_records() {
    let dir = write_fixture("accept", 1, "1");
    let (code, stderr) = run_gate(&dir.path().join("lcov.info"));
    assert_eq!(code, 0, "gate should pass, stderr: {stderr}");
}

#[test]
fn rejects_uncovered_production_line() {
    let dir = write_fixture("line", 0, "1");
    let (code, stderr) = run_gate(&dir.path().join("lcov.info"));
    assert_eq!(code, 1, "gate should fail, stderr: {stderr}");
    assert!(
        stderr.contains("lib.rs:3: line not covered"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn rejects_untaken_production_branch() {
    let dir = write_fixture("branch", 1, "-");
    let (code, stderr) = run_gate(&dir.path().join("lcov.info"));
    assert_eq!(code, 1, "gate should fail, stderr: {stderr}");
    assert!(
        stderr.contains("lib.rs:2: branch not taken"),
        "unexpected stderr: {stderr}"
    );
}
