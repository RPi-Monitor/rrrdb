//! P02 — test d'intégration du squelette de fichier RRD version 0003.
//!
//! Vérifie que le fichier généré est reconnu par l'oracle `rrdtool` (test
//! uniquement, jamais dépendance d'exécution du crate).

use std::path::PathBuf;
use std::process::Command;

fn temp_rrd(name: &str) -> PathBuf {
    std::env::temp_dir().join(name)
}

#[test]
fn skeleton_is_recognized_by_rrdtool_info() {
    let path = temp_rrd("rrrdb_p02_integration.rrd");
    let spec = rrrdb::SkeletonSpec::default();
    rrrdb::write_skeleton(&path, &spec).unwrap();

    // Vérifications structurelles directes.
    let bytes = std::fs::read(&path).unwrap();
    assert_eq!(&bytes[0..4], b"RRD\0");
    assert_eq!(&bytes[4..9], b"0003\0");
    assert_eq!(bytes.len(), rrrdb::skeleton_len(spec.row_cnt));

    // Oracle : rrdtool info doit reconnaître le fichier (disponible en test uniquement).
    let output = Command::new("rrdtool")
        .arg("info")
        .arg(&path)
        .output()
        .expect("rrdtool doit être installé pour les tests (oracle)");
    assert!(
        output.status.success(),
        "rrdtool info a échoué : {}",
        String::from_utf8_lossy(&output.stderr)
    );
    let info = String::from_utf8_lossy(&output.stdout);
    assert!(
        info.contains("rrd_version = \"0003\""),
        "version 0003 attendue"
    );
    assert!(
        info.contains("ds[value].type = \"GAUGE\""),
        "DS GAUGE attendue"
    );
    assert!(
        info.contains("rra[0].cf = \"AVERAGE\""),
        "RRA AVERAGE attendue"
    );
    assert!(info.contains("step = 10"), "step 10 attendu");

    std::fs::remove_file(&path).unwrap();
}
