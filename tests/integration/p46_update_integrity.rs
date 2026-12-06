//! P46 — integration tests for update integrity under failure.
//!
//! Guarantee under test: after any failed `update` the file at `path` is
//! still a complete, valid RRD (byte-identical to its previous state), no
//! temporary file leaks, and a later `update` succeeds on top of the old
//! state (recovery). One test injects a real filesystem failure (read-only
//! directory) through the public API; one compares the rejection semantics
//! with the `rrdtool` oracle.

use std::path::Path;
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    update, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Error, RrdState, Timestamp,
    UpdateValue,
};

fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p46_it_{tag}"))
}

/// Deterministic `create`: all `cur_row` start at 0 (ADR-023).
fn create_det(spec: &CreateSpec) -> Result<(), rrrdb::Error> {
    let zeros = vec![0u64; spec.archives.len()];
    rrrdb::create_with_cur_row(spec, &zeros)
}

fn spec(path: &Path, start: i64) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step: 10,
        data_sources: vec![DataSourceSpec {
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: vec![rrrdb::ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 10,
        }],
        overwrite: false,
    }
}

/// Names of the entries in `dir` that look like rrrdb temp files.
fn temp_leaks(dir: &Path) -> Vec<String> {
    std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| {
            let name = e.unwrap().file_name();
            let name = name.to_str().unwrap().to_string();
            name.contains("rrrdb-tmp").then_some(name)
        })
        .collect()
}

/// Runs `rrdtool`, returning (success, stdout, stderr).
fn rrdtool_raw(args: &[&str]) -> (bool, String, String) {
    let out = Command::new("rrdtool")
        .args(args)
        .output()
        .expect("failed to run rrdtool");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Runs `rrdtool` and returns stdout, panics on failure.
fn rrdtool(args: &[&str]) -> String {
    let (ok, stdout, stderr) = rrdtool_raw(args);
    assert!(ok, "rrdtool {args:?} failed: {stderr}");
    stdout
}

/// Normalizes `rrdtool fetch` output for locale-independent comparison.
fn normalize_fetch(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let bytes = s.as_bytes();
    for (i, &b) in bytes.iter().enumerate() {
        if b == b','
            && i > 0
            && i + 1 < bytes.len()
            && bytes[i - 1].is_ascii_digit()
            && bytes[i + 1].is_ascii_digit()
        {
            out.push('.');
        } else {
            out.push(b as char);
        }
    }
    out
}

/// Parses `rrdtool fetch` output into (timestamp, value) pairs.
fn parse_fetch(s: &str) -> Vec<(i64, f64)> {
    let s = normalize_fetch(s);
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty() || !line.contains(':') {
            continue;
        }
        if let Some((ts, val)) = line.split_once(':') {
            let ts: i64 = ts.trim().parse().unwrap_or(-1);
            if ts < 0 {
                continue;
            }
            let val_str = val.trim();
            let v = if val_str.contains("NaN") || val_str.contains("nan") {
                f64::NAN
            } else {
                val_str.parse::<f64>().unwrap_or(f64::NAN)
            };
            out.push((ts, v));
        }
    }
    out
}

/// Compares two f64 values with NaN equality and small epsilon for floats.
fn assert_approx_eq(a: f64, b: f64, ctx: &str) {
    if a.is_nan() && b.is_nan() {
        return;
    }
    assert!((a - b).abs() < 1e-9 || a == b, "{ctx}: {a} != {b}");
}

// ============================================================================
// Reprise après une mise à jour rejetée (API publique)
// ============================================================================

#[test]
fn rejected_update_leaves_file_valid_and_next_update_recovers() {
    let dir = temp_dir("recover");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(&path, base)).unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let before = std::fs::read(&path).unwrap();

    // Rejected updates: timestamp equal to / before last_up.
    let err = update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
    let err = update(&path, Timestamp::At(base + 5), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

    // The file is byte-identical and still a valid RRD.
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
    assert_eq!(st.rra_ptrs, vec![1]);
    assert!(temp_leaks(dir.path()).is_empty());

    // Recovery: the next valid update applies on top of the old state.
    update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(7.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 20);
    assert_eq!(st.pdp_preps[0].last_ds, "7");
    assert_eq!(st.rra_ptrs, vec![2]);
    let bytes = std::fs::read(&path).unwrap();
    let off = st.layout.data_off + 2 * 8; // row 2
    let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    assert_eq!(v, 7.0, "row 2 must hold the recovered value");
    let off = st.layout.data_off + 8; // row 1 kept the pre-failure value
    let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
    assert_eq!(v, 42.0, "row 1 must be untouched by the failed updates");
}

// ============================================================================
// Échec réel du système de fichiers : répertoire en lecture seule
// ============================================================================

#[test]
#[cfg(unix)]
fn update_in_readonly_directory_fails_cleanly_then_recovers() {
    use std::os::unix::fs::PermissionsExt;

    let dir = temp_dir("readonly");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(&path, base)).unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let before = std::fs::read(&path).unwrap();

    // Make the directory read-only: creating the temp file must fail.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o555)).unwrap();

    // Skip when running as root (root bypasses permission checks — e.g.
    // in the docker CI images): detected by trying to write a probe file
    // in the read-only dir, same pattern as the P34 create tests. The
    // create-phase failure is still covered unconditionally by
    // `update_with_overlong_temp_name_fails_cleanly` below.
    let probe = dir.path().join(".rrrdb-write-probe");
    if std::fs::write(&probe, b"x").is_ok() {
        let _ = std::fs::remove_file(&probe);
        std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
        return;
    }

    let err = update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(7.0)]).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");

    // Invariants: file byte-identical, still valid, no temp leak.
    assert_eq!(std::fs::read(&path).unwrap(), before);
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
    assert!(temp_leaks(dir.path()).is_empty());

    // Recovery: once the directory is writable again, the update applies.
    std::fs::set_permissions(dir.path(), std::fs::Permissions::from_mode(0o755)).unwrap();
    update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(7.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 20);
    // post_int = (base+20) % 10 = 0 → PDP_val = 0; last_ds carries the value.
    assert_eq!(st.pdp_preps[0].last_ds, "7");
    assert_eq!(st.pdp_preps[0].scratch[1], 0.0);
    assert_eq!(st.rra_ptrs, vec![2]);
    assert!(temp_leaks(dir.path()).is_empty());
}

#[test]
#[cfg(unix)]
fn update_with_overlong_temp_name_fails_cleanly() {
    // Root-proof create-phase injection through the public API: the temp
    // name is ".{file}.rrrdb-tmp-{pid}-{n}". With a 254-char file name
    // (still <= NAME_MAX, so the file itself is creatable/readable) the
    // temp name exceeds NAME_MAX (255), so creating the temp file fails
    // with ENAMETOOLONG even when running as root (docker CI images).
    let dir = temp_dir("longname");
    let short = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(&short, base)).unwrap();
    update(
        &short,
        Timestamp::At(base + 10),
        &[UpdateValue::Value(42.0)],
    )
    .unwrap();

    // Rename to a 254-char name: `create`/`update` can no longer make a
    // temp file, but the file itself stays readable.
    let long_name = format!("{}.rrd", "x".repeat(250));
    assert_eq!(long_name.len(), 254);
    let path = dir.path().join(&long_name);
    std::fs::rename(&short, &path).unwrap();
    let before = std::fs::read(&path).unwrap();

    let err = update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(7.0)]).unwrap_err();
    assert!(matches!(err, Error::Io(_)), "got {err:?}");

    // Invariants: file byte-identical, still valid, no temp leak.
    assert_eq!(
        std::fs::read(&path).unwrap(),
        before,
        "file must be untouched"
    );
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10, "file must still be a valid RRD");
    assert!(
        temp_leaks(dir.path()).is_empty(),
        "no temp file must remain"
    );

    // Recovery: with a normal name again, the same update applies.
    std::fs::rename(&path, &short).unwrap();
    update(&short, Timestamp::At(base + 20), &[UpdateValue::Value(7.0)]).unwrap();
    let st = RrdState::open(&short).unwrap();
    assert_eq!(st.last_up, base + 20);
    // post_int = (base+20) % 10 = 0 → PDP_val = 0; last_ds carries the value.
    assert_eq!(st.pdp_preps[0].last_ds, "7");
    assert_eq!(st.pdp_preps[0].scratch[1], 0.0);
    assert_eq!(st.rra_ptrs, vec![2]);
}

// ============================================================================
// Fichiers temporaires orphelins et fuites
// ============================================================================

#[test]
fn stale_temp_file_does_not_break_update() {
    // A leftover temp file from a hard-killed process must not interfere:
    // update uses unique temp names and never renames a foreign temp.
    let dir = temp_dir("stale_tmp");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(&path, base)).unwrap();
    let stale = dir.path().join(".x.rrd.rrrdb-tmp-424242-0");
    std::fs::write(&stale, b"garbage from a crashed process").unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();

    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
    assert_eq!(st.rra_ptrs, vec![1]);
    // The stale temp is left alone (we never delete other processes' temps).
    assert!(stale.exists());
}

#[test]
fn no_temp_leak_after_mixed_success_and_failure() {
    let dir = temp_dir("no_leak");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(&path, base)).unwrap();

    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap();
    let _ = update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(2.0)]).unwrap_err();
    let _ = update(&path, Timestamp::At(base), &[UpdateValue::Value(3.0)]).unwrap_err();
    update(&path, Timestamp::At(base + 20), &[UpdateValue::Value(4.0)]).unwrap();

    let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1, "only x.rrd must remain");
    assert_eq!(entries[0].as_ref().unwrap().file_name(), "x.rrd");
}

// ============================================================================
// Lisibilité externe après échec + parité de rejet avec l'oracle
// ============================================================================

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn file_still_readable_by_rrdtool_after_failed_update() {
    let dir = temp_dir("rrdtool_ok");
    let path = dir.path().join("x.rrd");
    let base = 1_700_000_000i64;
    create_det(&spec(&path, base)).unwrap();
    update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();

    // Failed update (timestamp not after last_up).
    let err = update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)));

    // The external reader (rrdtool) still accepts the file.
    let info = rrdtool(&["info", path.to_str().unwrap()]);
    assert!(
        info.contains(&format!("last_update = {}", base + 10)),
        "rrdtool info must show last_update = {}: {info}",
        base + 10
    );
    let fetch = rrdtool(&[
        "fetch",
        path.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base.to_string(),
        "--end",
        &(base + 30).to_string(),
    ]);
    let rows = parse_fetch(&fetch);
    assert!(!rows.is_empty(), "fetch must return rows: {fetch}");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_rejected_update_matches_oracle() {
    // Same sequence on both sides, including a rejected update at an old
    // timestamp: the oracle rejects it too, and both files stay comparable.
    let dir = temp_dir("diff_reject");
    let base = 1_699_999_980i64;
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");

    let base_s = base.to_string();
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &base_s,
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    create_det(&spec(&ours, base)).unwrap();

    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:42", base + 10),
    ]);
    update(&ours, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();

    // Rejected on both sides: timestamp equal to last_update.
    let (ok, _, stderr) = rrdtool_raw(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:1", base + 10),
    ]);
    assert!(!ok, "oracle must reject an update at last_update: {stderr}");
    let err = update(&ours, Timestamp::At(base + 10), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

    // Both sides continue with a valid update.
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:84", base + 20),
    ]);
    update(&ours, Timestamp::At(base + 20), &[UpdateValue::Value(84.0)]).unwrap();

    let end = base + 30;
    let of = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base_s,
        "--end",
        &end.to_string(),
    ]);
    let mf = rrdtool(&[
        "fetch",
        ours.to_str().unwrap(),
        "AVERAGE",
        "--start",
        &base_s,
        "--end",
        &end.to_string(),
    ]);
    let orows = parse_fetch(&of);
    let mrows = parse_fetch(&mf);
    assert_eq!(orows.len(), mrows.len());
    for ((ots, ov), (mts, mv)) in orows.iter().zip(mrows.iter()) {
        assert_eq!(ots, mts);
        assert_approx_eq(*ov, *mv, &format!("ts={ots}"));
    }
}
