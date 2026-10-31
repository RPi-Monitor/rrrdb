//! P12 — checks that the rrdtool reference fixtures are present and consistent.

use std::path::PathBuf;

fn fixtures_dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

#[test]
fn manifest_documents_oracle_version_and_regeneration() {
    let manifest = std::fs::read_to_string(fixtures_dir().join("MANIFEST.md")).unwrap();
    assert!(manifest.contains("RRDtool"), "oracle version missing");
    assert!(
        manifest.contains("generate.sh"),
        "regeneration procedure missing"
    );
}

#[test]
fn every_case_has_non_empty_info_dump_and_fetch() {
    let cases = fixtures_dir().join("cases");
    let mut info_files: Vec<String> = std::fs::read_dir(&cases)
        .unwrap()
        .filter_map(|e| e.ok())
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|n| n.ends_with(".info.txt"))
        .collect();
    info_files.sort();
    assert!(!info_files.is_empty(), "no fixtures generated");
    for info in info_files {
        let name = info.trim_end_matches(".info.txt");
        for file in [
            format!("{name}.info.txt"),
            format!("{name}.dump.xml"),
            format!("{name}.fetch.txt"),
        ] {
            let path = cases.join(&file);
            let meta = std::fs::metadata(&path).unwrap_or_else(|_| panic!("missing {path:?}"));
            assert!(meta.len() > 0, "{path:?} is empty");
        }
    }
}
