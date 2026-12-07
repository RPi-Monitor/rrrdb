//! P33 — integration tests of `create` against the RPi-Monitor 2.13 profiles
//! from `prompt-context/INVENTAIRE_P00.md` §3, compared with the rrdtool
//! oracle (test-only, never a runtime dependency of the crate).
//!
//! Profiles under test (INVENTAIRE_P00.md §3):
//! - one DS per file, `step = 10`, `heartbeat = 600`, `min`/`max = U`;
//! - five `AVERAGE` RRAs, `xff = 0.5`, with (steps, rows):
//!   (1, 8640), (6, 2880), (60, 2016), (180, 1488), (360, 8784).

// The rrdtool oracle only runs on the supported targets (ADR-007: x86_64,
// arm64, armhf); see p02_format_skeleton.rs for the rationale.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use std::path::Path;

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use crate::common::{create_det, rrdtool_output, temp_dir, RPI_MONITOR_RRAS};
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
use rrrdb::{ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp};

/// Builds the full RPi-Monitor profile spec: one GAUGE DS (`value`,
/// heartbeat 600, min/max U) and the five AVERAGE RRAs of INVENTAIRE_P00.md §3.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn rpi_monitor_spec(path: &Path) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(10),
        step: 10,
        data_sources: vec![DataSourceSpec {
            name: "value".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: RPI_MONITOR_RRAS
            .iter()
            .map(|&(pdp_per_cdp, rows)| ArchiveSpec {
                cf: ConsolidationFunction::Average,
                xff: 0.5,
                pdp_per_cdp,
                rows,
            })
            .collect(),
        overwrite: false,
    }
}

/// Builds a spec with a single RRA family (one entry of `RPI_MONITOR_RRAS`).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn single_rra_spec(path: &Path, pdp_per_cdp: u64, rows: u64) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(10),
        step: 10,
        data_sources: vec![DataSourceSpec {
            name: "value".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp,
            rows,
        }],
        overwrite: false,
    }
}

/// Builds a DERIVE profile spec (like the network/rclone templates of
/// INVENTAIRE_P00.md §3: DERIVE with `min = 0`).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn derive_spec(path: &Path) -> CreateSpec {
    let mut spec = rpi_monitor_spec(path);
    spec.data_sources[0].ds_type = DsType::Derive;
    spec.data_sources[0].min = Some(0.0);
    spec
}

/// Runs `rrdtool info` and returns stdout as a String with ',' replaced by '.'
/// (locale-independent float parsing).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn rrdtool_info(path: &Path) -> String {
    let out = rrdtool_output(&["info"], path);
    assert!(
        out.status.success(),
        "rrdtool info failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).replace(',', ".")
}

/// Runs `rrdtool dump` and returns stdout as a String.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn rrdtool_dump(path: &Path) -> String {
    let out = rrdtool_output(&["dump"], path);
    assert!(
        out.status.success(),
        "rrdtool dump failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).to_string()
}

/// The full RPi-Monitor profile (1 DS + 5 RRAs) must be recognized by the
/// rrdtool oracle with exactly the requested metadata.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_rpi_monitor_profile_matches_rrdtool_info() {
    let dir = temp_dir("p33_it", "profile_info");
    let path = dir.path().join("profile.rrd");
    create_det(&rpi_monitor_spec(&path)).unwrap();

    let info = rrdtool_info(&path);
    for expected in [
        "rrd_version = \"0003\"",
        "ds[value].type = \"GAUGE\"",
        "ds[value].minimal_heartbeat = 600",
        "ds[value].min = NaN",
        "ds[value].max = NaN",
        "ds[value].last_ds = \"U\"",
        "ds[value].value = NaN",
        "ds[value].unknown_sec = 0",
        "step = 10",
        "last_update = 10",
    ] {
        assert!(
            info.contains(expected),
            "rrdtool info missing {expected:?}\n{info}"
        );
    }
    // Each of the five RRAs must appear with its own rows/pdp_per_row/xff.
    for (i, &(pdp_per_cdp, rows)) in RPI_MONITOR_RRAS.iter().enumerate() {
        for expected in [
            format!("rra[{i}].cf = \"AVERAGE\""),
            format!("rra[{i}].rows = {rows}"),
            format!("rra[{i}].pdp_per_row = {pdp_per_cdp}"),
            format!("rra[{i}].xff = 5.0000000000e-01"),
            format!("rra[{i}].cur_row = 0"),
            format!("rra[{i}].cdp_prep[0].value = NaN"),
        ] {
            assert!(
                info.contains(&expected),
                "rrdtool info missing {expected:?}\n{info}"
            );
        }
    }
}

/// The dump of the full profile must contain the five RRA definitions and
/// exactly sum(rows) NaN data rows.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_rpi_monitor_profile_matches_rrdtool_dump() {
    let dir = temp_dir("p33_it", "profile_dump");
    let path = dir.path().join("profile.rrd");
    create_det(&rpi_monitor_spec(&path)).unwrap();

    let dump = rrdtool_dump(&path);
    for expected in [
        "<version>0003</version>",
        "<step>10</step>",
        "<lastupdate>10</lastupdate>",
        "<name> value </name>",
        "<type> GAUGE </type>",
        "<minimal_heartbeat>600</minimal_heartbeat>",
        "<last_ds>U</last_ds>",
        "<value>NaN</value>",
    ] {
        assert!(
            dump.contains(expected),
            "rrdtool dump missing {expected:?}\n{dump}"
        );
    }
    // Each RRA block: cf and pdp_per_row appear in order; the row count is
    // implicit in the number of <row> entries of each <database> block.
    for &(pdp_per_cdp, _rows) in &RPI_MONITOR_RRAS {
        let expected = format!("<pdp_per_row>{pdp_per_cdp}</pdp_per_row>");
        assert!(
            dump.contains(&expected),
            "rrdtool dump missing {expected:?}\n{dump}"
        );
    }
    assert_eq!(
        dump.matches("<cf>AVERAGE</cf>").count(),
        RPI_MONITOR_RRAS.len(),
        "expected one AVERAGE cf per RRA"
    );
    // Split the dump into <database> blocks (one per RRA, in order) and
    // count the <row> entries of each: they must match the profile rows.
    let mut db_blocks = dump.split("<database>").skip(1);
    for (i, &(_, rows)) in RPI_MONITOR_RRAS.iter().enumerate() {
        let block = db_blocks
            .next()
            .unwrap_or_else(|| panic!("missing <database> block for rra[{i}]"));
        let block = block.split("</database>").next().unwrap_or(block);
        let row_count = block.matches("<row>").count() as u64;
        assert_eq!(
            row_count, rows,
            "rra[{i}] database must hold {rows} rows, got {row_count}"
        );
        // Every row of a fresh file must be NaN (unknown).
        let nan_count = block.matches("<row><v>NaN</v></row>").count() as u64;
        assert_eq!(nan_count, rows, "rra[{i}] must be all NaN");
    }
    assert!(
        db_blocks.next().is_none(),
        "dump must not contain more <database> blocks than RRAs"
    );
}

/// The file size of the full profile must equal the computed layout exactly
/// (guards the data section size: sum(rows) * ds_cnt * 8 bytes).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_rpi_monitor_profile_file_size_matches_layout() {
    let dir = temp_dir("p33_it", "profile_size");
    let path = dir.path().join("profile.rrd");
    create_det(&rpi_monitor_spec(&path)).unwrap();

    let meta = std::fs::metadata(&path).unwrap();
    // 1 DS + 5 RRAs: the on-disk size must equal the layout computed from
    // the file itself (header + sum(rows) * ds_cnt * 8 bytes of data).
    let state = rrrdb::RrdState::open(&path).unwrap();
    assert_eq!(
        meta.len() as usize,
        state.layout.total_len,
        "file size must equal the layout total_len exactly"
    );
}

/// One fixture per RRA family of the inventory: each (steps, rows) pair
/// alone must produce a file the oracle reads with the right metadata.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_each_rra_family_matches_rrdtool_info() {
    for &(pdp_per_cdp, rows) in &RPI_MONITOR_RRAS {
        let dir = temp_dir("p33_it", &format!("rra_{pdp_per_cdp}_{rows}"));
        let path = dir.path().join("single.rrd");
        create_det(&single_rra_spec(&path, pdp_per_cdp, rows)).unwrap();

        let info = rrdtool_info(&path);
        for expected in [
            "rra[0].cf = \"AVERAGE\"".to_string(),
            format!("rra[0].rows = {rows}"),
            format!("rra[0].pdp_per_row = {pdp_per_cdp}"),
            "rra[0].xff = 5.0000000000e-01".to_string(),
            "step = 10".to_string(),
        ] {
            assert!(
                info.contains(&expected),
                "steps={pdp_per_cdp} rows={rows}: info missing {expected:?}\n{info}"
            );
        }

        let dump = rrdtool_dump(&path);
        let nan_rows = dump.matches("<row><v>NaN</v></row>").count() as u64;
        assert_eq!(
            nan_rows, rows,
            "steps={pdp_per_cdp} rows={rows}: expected {rows} NaN rows"
        );
    }
}

/// A DERIVE profile (network/rclone style: `min = 0`, `max = U`) must be
/// recognized by the oracle with the DERIVE type and the numeric min bound.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_derive_profile_matches_rrdtool_info() {
    let dir = temp_dir("p33_it", "derive");
    let path = dir.path().join("network.rrd");
    create_det(&derive_spec(&path)).unwrap();

    let info = rrdtool_info(&path);
    for expected in [
        "ds[value].type = \"DERIVE\"",
        "ds[value].minimal_heartbeat = 600",
        "ds[value].min = 0.0000000000e+00",
        "ds[value].max = NaN",
        "rra[0].cf = \"AVERAGE\"",
        "rra[4].rows = 8784",
        "rra[4].pdp_per_row = 360",
    ] {
        assert!(
            info.contains(expected),
            "rrdtool info missing {expected:?}\n{info}"
        );
    }
}

/// The full profile must not leave any temporary file behind.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[test]
fn create_rpi_monitor_profile_leaves_no_temp_file() {
    let dir = temp_dir("p33_it", "no_temp");
    let path = dir.path().join("profile.rrd");
    create_det(&rpi_monitor_spec(&path)).unwrap();

    let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
    assert_eq!(entries.len(), 1, "only the target file must remain");
    assert_eq!(entries[0].as_ref().unwrap().file_name(), "profile.rrd");
}
