//! Issue #51: triage gate tests on synthetic registries. Matching is keyed by
//! file path plus exact cargo-mutants mutation description, so source line
//! shifts preserve entries, prefixes cannot collide, and unknown mutants fail.

use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::{temp_dir, TempDir};

/// Builds a synthetic registry with one table per file.
fn registry(equivalent: &str, timeouts: &str) -> String {
    format!(
        "# Mutation triage registry\n\n\
         Matching is exact on file and mutation description. Historical note: \
         `src/lib.rs:551` was once referenced here.\n\n\
         ## Equivalent mutants\n\n\
         {equivalent}\n\
         ## Timeouts\n\n\
         {timeouts}\n\
         ## Reference campaigns\n\n\
         | Date | Scope |\n\
         | :--- | :--- |\n\
         | 2026-12-25 | Full |\n"
    )
}

/// Builds a registry table for `file` from `(mutation, count, proof)` rows.
fn table(file: &str, rows: &[(&str, usize, &str)]) -> String {
    let mut out = format!(
        "### `{file}`\n\n\
         | Mutation | Count | Proof |\n\
         | :--- | ---: | :--- |\n"
    );
    for (mutation, count, proof) in rows {
        out.push_str(&format!("| `{mutation}` | {count} | {proof} |\n"));
    }
    out.push('\n');
    out
}

/// Writes the registry and cargo-mutants missed/timeout listings in a fresh
/// temporary directory that is used as the repository root.
fn write_fixture(tag: &str, docs: &str, missed: &str, timeout: &str) -> TempDir {
    let dir = temp_dir("issue51", tag);
    std::fs::create_dir_all(dir.path().join("docs")).unwrap();
    std::fs::create_dir_all(dir.path().join("mutants.out")).unwrap();
    std::fs::write(dir.path().join("docs/mutation-triage.md"), docs).unwrap();
    if !missed.is_empty() {
        std::fs::write(dir.path().join("mutants.out/missed.txt"), missed).unwrap();
    }
    if !timeout.is_empty() {
        std::fs::write(dir.path().join("mutants.out/timeout.txt"), timeout).unwrap();
    }
    dir
}

/// Runs the triage gate from the fixture directory, returning the exit code and
/// stderr.
fn run_gate(dir: &Path) -> (i32, String) {
    let script = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("scripts/check-mutant-triage.sh");
    let out = Command::new("bash")
        .arg(script)
        .arg("mutants.out")
        .current_dir(dir)
        .output()
        .expect("bash must be installed to run the triage gate tests");
    (
        out.status.code().unwrap_or(-1),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn accepts_documented_mutant_after_line_shift() {
    let key = "replace >> with << in AlignedReader<'a>::read_time_t";
    let docs = registry(&table("src/format.rs", &[(key, 1, "equivalent proof")]), "");
    let dir = write_fixture(
        "shift",
        &docs,
        "src/format.rs:999:36: replace >> with << in AlignedReader<'a>::read_time_t\n",
        "",
    );
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(
        code, 0,
        "shifted line must still be triaged, stderr: {stderr}"
    );
    assert!(stderr.is_empty(), "unexpected stderr: {stderr}");
}

#[test]
fn accepts_documented_timeout_occurrences_after_line_shift() {
    let key = "replace += with *= in parse_last_ds";
    let docs = registry("", &table("src/pdp.rs", &[(key, 2, "looping proof")]));
    let dir = write_fixture(
        "timeout",
        &docs,
        "",
        "src/pdp.rs:900:11: replace += with *= in parse_last_ds\n\
         src/pdp.rs:901:11: replace += with *= in parse_last_ds\n",
    );
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(
        code, 0,
        "shifted timeouts must be triaged, stderr: {stderr}"
    );
}

#[test]
fn rejects_coordinate_prefix_and_unknown_mutant() {
    let key = "replace * with + in build_image";
    let docs = registry(&table("src/lib.rs", &[(key, 1, "equivalent proof")]), "");
    let line = "src/lib.rs:55:26: replace * with / in build_image";
    let dir = write_fixture("prefix", &docs, &format!("{line}\n"), "");
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 1, "different mutation must fail, stderr: {stderr}");
    assert!(
        stderr.contains(&format!(
            "  UNTRIAGED mutant (not referenced in docs/mutation-triage.md): {line}"
        )),
        "unexpected stderr: {stderr}"
    );
    assert!(
        stderr.contains("cargo mutants: untriaged survivors/timeouts in mutants.out"),
        "missing summary, stderr: {stderr}"
    );
}

#[test]
fn rejects_description_prefix_collision() {
    let docs = registry(
        &table(
            "src/rra.rs",
            &[("replace > with >= in set_bulk", 1, "proof")],
        ),
        "",
    );
    let line = "src/rra.rs:228:23: replace > with >= in set_bulk_values";
    let dir = write_fixture("desc_prefix", &docs, &format!("{line}\n"), "");
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(
        code, 1,
        "prefix key must not match longer description, stderr: {stderr}"
    );
    assert!(stderr.contains(line), "unexpected stderr: {stderr}");
}

#[test]
fn rejects_reported_description_that_prefixes_registered_key() {
    let docs = registry(
        &table(
            "src/rra.rs",
            &[("replace > with >= in set_bulk_values_extra", 1, "proof")],
        ),
        "",
    );
    let line = "src/rra.rs:228:23: replace > with >= in set_bulk_values";
    let dir = write_fixture("reverse_desc_prefix", &docs, &format!("{line}\n"), "");
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(
        code, 1,
        "reported key that prefixes a registered key must fail, stderr: {stderr}"
    );
    assert!(stderr.contains(line), "unexpected stderr: {stderr}");
}

#[test]
fn rejects_unknown_mutation_at_documented_line() {
    let key = "replace DsType::is_supported -> bool with true";
    let docs = registry(&table("src/api.rs", &[(key, 1, "equivalent proof")]), "");
    let line = "src/api.rs:112:9: replace DsType::is_supported -> bool with false";
    let dir = write_fixture("unknown", &docs, &format!("{line}\n"), "");
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 1, "unknown mutation must fail, stderr: {stderr}");
    assert!(stderr.contains(line), "unexpected stderr: {stderr}");
}

#[test]
fn rejects_occurrence_beyond_documented_count() {
    let key = "replace += with *= in oracle_strtod";
    let docs = registry(&table("src/pdp.rs", &[(key, 1, "timeout proof")]), "");
    let first = "src/pdp.rs:161:11: replace += with *= in oracle_strtod";
    let second = "src/pdp.rs:218:15: replace += with *= in oracle_strtod";
    let dir = write_fixture("count", &docs, "", &format!("{first}\n{second}\n"));
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 1, "extra occurrence must fail, stderr: {stderr}");
    assert!(stderr.contains(second), "unexpected stderr: {stderr}");
    assert!(
        !stderr.contains(first),
        "first occurrence must pass: {stderr}"
    );
}

#[test]
fn accepts_escaped_pipe_in_mutation_description() {
    let docs = registry(
        &table(
            "src/api.rs",
            &[(
                "replace \\|\\| with && in DataSourceSpec::validate",
                1,
                "proof",
            )],
        ),
        "",
    );
    let line = "src/api.rs:42:9: replace || with && in DataSourceSpec::validate";
    let dir = write_fixture("pipe", &docs, &format!("{line}\n"), "");
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 0, "escaped pipe key must match, stderr: {stderr}");
}

#[test]
fn rejects_invalid_registry_with_error_exit() {
    let docs = "# Mutation triage registry\n\n\
                ## Equivalent mutants\n\n\
                ### `src/lib.rs`\n\n\
                | Mutation | Count | Proof |\n\
                | :--- | ---: | :--- |\n\
                | `replace * with + in build_image` | 0 | proof |\n";
    let dir = write_fixture("invalid_registry", docs, "", "");
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 2, "invalid registry must error, stderr: {stderr}");
    assert!(
        stderr.contains("invalid registry docs/mutation-triage.md"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn rejects_missing_registry_with_error_exit() {
    let dir = temp_dir("issue51", "missing_registry");
    std::fs::create_dir_all(dir.path().join("mutants.out")).unwrap();
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 2, "missing registry must error, stderr: {stderr}");
    assert!(
        stderr.contains("missing registry docs/mutation-triage.md"),
        "unexpected stderr: {stderr}"
    );
}

#[test]
fn repository_registry_parses_with_empty_listings() {
    let dir = temp_dir("issue51", "repository");
    let docs_dir = dir.path().join("docs");
    std::fs::create_dir_all(&docs_dir).unwrap();
    std::fs::copy(
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("docs/mutation-triage.md"),
        docs_dir.join("mutation-triage.md"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.path().join("mutants.out")).unwrap();
    let (code, stderr) = run_gate(dir.path());
    assert_eq!(code, 0, "repository registry must parse, stderr: {stderr}");
}
