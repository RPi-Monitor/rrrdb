//! P51 — compatibility proof with the target reader `javascriptrrd`
//! (the version embedded in RPi-Monitor 2.13, vendored byte-exact in
//! `tests/fixtures/javascriptrrd/`, see its MANIFEST.md).
//!
//! For each scenario, a file is produced **only by the crate**
//! (`rrrdb::create` + `rrrdb::update`), then read by the real JavaScript
//! reader executed under Node (`tests/harness/read-rrd.js`). The test
//! asserts the full read path of the reader:
//! - acceptance: `RRDFile` does not throw (magic, version `0003`,
//!   `magic_float` endianness/width detection);
//! - metadata: `min_step`, `last_update`, DS names/types/min/max, RRA
//!   cf/rows/pdp_per_row/step, `cur_row` bounds;
//! - consolidated data: every ring element read by `javascriptrrd`
//!   (`RRDRRA.getEl`) is compared, by timestamp, with `rrdtool fetch` on
//!   the same file (oracle). Ring row `r` (0 = oldest) has timestamp
//!   `floor(last_up / rra_step) * rra_step - (rows - 1 - r) * rra_step`.
//!
//! Like P50, this suite shells out to host tools (`node`, `rrdtool`) and is
//! skipped on the i686 measurement proxy, which has no `rrdtool` binary.
//! `node` and `rrdtool` are test-only tools: the crate itself has no
//! runtime dependency on them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::TempDir;
use rrrdb::{
    update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp,
    UpdateValue, ULONG_SIZE,
};

/// Base timestamp for all scenarios: a multiple of 10 (aligned on step 10).
const BASE: i64 = 1_699_999_980;

/// The five RRA families of the RPi-Monitor profiles (INVENTAIRE_P00.md §3):
/// (pdp_per_cdp, rows), all AVERAGE with xff = 0.5.
const RPI_MONITOR_RRAS: [(u64, u64); 5] =
    [(1, 8640), (6, 2880), (60, 2016), (180, 1488), (360, 8784)];

fn temp_dir(tag: &str) -> TempDir {
    TempDir::new(&format!("p51_{tag}"))
}

fn harness_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/harness/read-rrd.js")
}

// --- javascriptrrd harness ---

/// Parsed output of `read-rrd.js`: the `key=value` lines as a map.
struct JsRead {
    map: HashMap<String, String>,
}

impl JsRead {
    fn get(&self, key: &str) -> &str {
        self.map
            .get(key)
            .unwrap_or_else(|| panic!("javascriptrrd output missing key {key}"))
    }
    fn u64(&self, key: &str) -> u64 {
        self.get(key).parse().unwrap()
    }
    /// Parses a double printed by the harness (`NaN` for unknown).
    fn f64(&self, key: &str) -> f64 {
        let s = self.get(key);
        if s == "NaN" {
            f64::NAN
        } else {
            s.parse().unwrap()
        }
    }
}

/// Runs the vendored `javascriptrrd` reader (under Node) over `file`.
/// Panics if the reader rejects the file — that is the core P51 assertion.
fn read_with_javascriptrrd(file: &Path) -> JsRead {
    let out = Command::new("node")
        .arg(harness_path())
        .arg(file)
        .output()
        .expect("failed to run node (nodejs is required for the P51 tests)");
    assert!(
        out.status.success(),
        "javascriptrrd REJECTED {}: {}",
        file.display(),
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    let map = stdout
        .lines()
        .filter_map(|l| l.split_once('='))
        .map(|(k, v)| (k.to_string(), v.to_string()))
        .collect();
    JsRead { map }
}

// --- rrdtool oracle helpers ---

fn rrdtool(args: &[&str]) -> String {
    let out = Command::new("rrdtool")
        .args(args)
        .output()
        .expect("failed to run rrdtool");
    assert!(
        out.status.success(),
        "rrdtool {:?} failed: {}",
        args,
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Replaces decimal commas (FR locale) with dots, digit-to-digit only.
fn normalize_locale(s: &str) -> String {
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

/// Parses `rrdtool fetch` output into (timestamp, values[]) rows.
fn parse_fetch(s: &str) -> Vec<(i64, Vec<f64>)> {
    let s = normalize_locale(s);
    let mut out = Vec::new();
    for line in s.lines() {
        let line = line.trim();
        if line.is_empty() || !line.contains(':') {
            continue;
        }
        let Some((ts, vals)) = line.split_once(':') else {
            continue;
        };
        let Ok(ts) = ts.trim().parse::<i64>() else {
            continue;
        };
        let mut row = Vec::new();
        for tok in vals.split_whitespace() {
            let v = if tok.contains("NaN") || tok.contains("nan") {
                f64::NAN
            } else {
                tok.parse::<f64>().unwrap_or(f64::NAN)
            };
            row.push(v);
        }
        out.push((ts, row));
    }
    out
}

fn assert_approx_eq(a: f64, b: f64, ctx: &str) {
    if a.is_nan() && b.is_nan() {
        return;
    }
    let tol = 1e-9 * a.abs().max(b.abs()).max(1.0);
    assert!((a - b).abs() <= tol, "{ctx}: javascriptrrd={a} rrdtool={b}");
}

// --- spec builders ---

fn ds_spec(
    name: &str,
    ds_type: DsType,
    heartbeat: u64,
    min: Option<f64>,
    max: Option<f64>,
) -> DataSourceSpec {
    DataSourceSpec {
        name: name.into(),
        ds_type,
        heartbeat,
        min,
        max,
    }
}

fn spec(
    path: &Path,
    step: u64,
    data_sources: Vec<DataSourceSpec>,
    rras: &[(u64, u64)],
) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(BASE),
        step,
        data_sources,
        archives: rras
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

/// Applies updates to the crate-produced file; returns the last timestamp.
fn apply_updates(file: &Path, updates: &[(i64, Vec<UpdateValue>)]) -> i64 {
    let mut last = BASE;
    for (ts, vals) in updates {
        update(file, Timestamp::At(*ts), vals).unwrap();
        last = *ts;
    }
    last
}

// --- the P51 check: full read path of javascriptrrd vs the oracle ---

/// Reads `file` with the vendored `javascriptrrd` and checks the whole
/// parcours: acceptance, metadata, and every ring element against
/// `rrdtool fetch` on the same file.
fn check_file(
    file: &Path,
    step: u64,
    data_sources: &[DataSourceSpec],
    rras: &[(u64, u64)],
    last_up: i64,
    ctx: &str,
) {
    let js = read_with_javascriptrrd(file);

    // Acceptance + header detection (magic, version, magic_float).
    assert_eq!(js.get("magic"), "RRD", "{ctx}: magic");
    assert_eq!(js.get("version"), "0003", "{ctx}: version");
    assert_eq!(js.u64("float_align"), 8, "{ctx}: float_align");
    assert_eq!(
        js.u64("int_width"),
        ULONG_SIZE as u64,
        "{ctx}: int_width must match the native unsigned long of this target"
    );
    assert_eq!(js.u64("min_step"), step, "{ctx}: min_step");
    assert_eq!(
        js.get("last_update").parse::<i64>().unwrap(),
        last_up,
        "{ctx}: last_update"
    );

    // DS definitions.
    assert_eq!(
        js.u64("ds_cnt") as usize,
        data_sources.len(),
        "{ctx}: ds_cnt"
    );
    for (i, ds) in data_sources.iter().enumerate() {
        assert_eq!(
            js.get(&format!("ds[{i}].name")),
            ds.name,
            "{ctx}: ds[{i}].name"
        );
        assert_eq!(
            js.get(&format!("ds[{i}].type")),
            ds.ds_type.as_str(),
            "{ctx}: ds[{i}].type"
        );
        let mn = js.f64(&format!("ds[{i}].min"));
        match ds.min {
            None => assert!(mn.is_nan(), "{ctx}: ds[{i}].min should be unknown"),
            Some(v) => assert_approx_eq(mn, v, &format!("{ctx}: ds[{i}].min")),
        }
        let mx = js.f64(&format!("ds[{i}].max"));
        match ds.max {
            None => assert!(mx.is_nan(), "{ctx}: ds[{i}].max should be unknown"),
            Some(v) => assert_approx_eq(mx, v, &format!("{ctx}: ds[{i}].max")),
        }
    }

    // RRA definitions + consolidated data.
    assert_eq!(js.u64("rra_cnt") as usize, rras.len(), "{ctx}: rra_cnt");
    let file_str = file.to_str().unwrap();
    for (i, &(pdp_per_cdp, rows)) in rras.iter().enumerate() {
        assert_eq!(
            js.get(&format!("rra[{i}].cf")),
            "AVERAGE",
            "{ctx}: rra[{i}].cf"
        );
        assert_eq!(
            js.u64(&format!("rra[{i}].rows")),
            rows,
            "{ctx}: rra[{i}].rows"
        );
        assert_eq!(
            js.u64(&format!("rra[{i}].pdp_per_row")),
            pdp_per_cdp,
            "{ctx}: rra[{i}].pdp_per_row"
        );
        let rra_step = step * pdp_per_cdp;
        assert_eq!(
            js.u64(&format!("rra[{i}].step")),
            rra_step,
            "{ctx}: rra[{i}].step"
        );
        assert!(
            js.u64(&format!("rra[{i}].cur_row")) < rows,
            "{ctx}: rra[{i}].cur_row out of bounds"
        );

        // Oracle fetch on the same file at this RRA's resolution. The
        // requested window must be exactly covered by this RRA
        // (rows * rra_step), otherwise `rrdtool fetch` picks a coarser
        // RRA that fully covers the range.
        let t_newest = last_up.div_euclid(rra_step as i64) * rra_step as i64;
        let ts_row0 = t_newest - (rows as i64 - 1) * rra_step as i64;
        let start = ts_row0 - rra_step as i64;
        let end = t_newest;
        let fetch = rrdtool(&[
            "fetch",
            file_str,
            "AVERAGE",
            "--start",
            &start.to_string(),
            "--end",
            &end.to_string(),
            "--resolution",
            &rra_step.to_string(),
        ]);
        let fetch_rows = parse_fetch(&fetch);
        let by_ts: HashMap<i64, &Vec<f64>> = fetch_rows.iter().map(|(t, v)| (*t, v)).collect();

        // Ring row r (0 = oldest) has timestamp t_newest - (rows-1-r)*step.
        for r in 0..rows {
            let ts = t_newest - (rows - 1 - r) as i64 * rra_step as i64;
            let fvals = by_ts
                .get(&ts)
                .unwrap_or_else(|| panic!("{ctx}: rrdtool fetch missing ts {ts} (rra {i})"));
            assert_eq!(
                fvals.len(),
                data_sources.len(),
                "{ctx}: fetch column count at ts {ts}"
            );
            for d in 0..data_sources.len() {
                let jv = js.f64(&format!("rra[{i}].data[{r}][{d}]"));
                assert_approx_eq(
                    jv,
                    fvals[d],
                    &format!("{ctx}: rra[{i}] row {r} ds {d} ts {ts}"),
                );
            }
        }
    }
}

// --- scenarios ---

/// The RPi-Monitor profile: 1 GAUGE DS, the five AVERAGE RRA families,
/// a mix of known and unknown updates.
#[test]
fn p51_rpi_monitor_profile_gauge() {
    let dir = temp_dir("rpi_profile");
    let file = dir.path().join("load.rrd");
    let dss = vec![ds_spec("load", DsType::Gauge, 600, None, None)];
    rrrdb::create(&spec(&file, 10, dss.clone(), &RPI_MONITOR_RRAS)).unwrap();

    let mut updates = Vec::new();
    for i in 1..=40i64 {
        let ts = BASE + 10 * i;
        let v = if i == 17 || i == 33 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value((i as f64 * 1.7) % 13.0 - 4.0)
        };
        updates.push((ts, vec![v]));
    }
    let last_up = apply_updates(&file, &updates);

    check_file(&file, 10, &dss, &RPI_MONITOR_RRAS, last_up, "rpi_profile");
}

/// Two DS (DERIVE with a lower bound, GAUGE with min/max), two RRAs,
/// mixed known/unknown values.
#[test]
fn p51_derive_multi_ds() {
    let dir = temp_dir("multi_ds");
    let file = dir.path().join("net.rrd");
    let dss = vec![
        ds_spec("rx", DsType::Derive, 600, Some(0.0), None),
        ds_spec("temp", DsType::Gauge, 600, Some(-40.0), Some(85.0)),
    ];
    let rras = [(1u64, 50u64), (6, 20)];
    rrrdb::create(&spec(&file, 10, dss.clone(), &rras)).unwrap();

    let mut updates = Vec::new();
    let mut counter = 1000.0f64;
    for i in 1..=30i64 {
        let ts = BASE + 10 * i;
        let rx = if i % 7 == 0 {
            UpdateValue::Unknown
        } else {
            counter += 50.0 + (i as f64 * 3.0) % 120.0;
            UpdateValue::Value(counter)
        };
        let temp = if i % 5 == 0 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(20.0 + (i as f64 * 2.3) % 15.0)
        };
        updates.push((ts, vec![rx, temp]));
    }
    let last_up = apply_updates(&file, &updates);

    check_file(&file, 10, &dss, &rras, last_up, "multi_ds");
}

/// Short heartbeat + gaps + unknowns: unknown propagation and ring
/// rotation (25 updates over rings of 10 and 6 rows).
#[test]
fn p51_unknown_and_ring_rotation() {
    let dir = temp_dir("rotation");
    let file = dir.path().join("m.rrd");
    let dss = vec![ds_spec("m", DsType::Gauge, 30, None, None)];
    let rras = [(1u64, 10u64), (3, 6)];
    rrrdb::create(&spec(&file, 10, dss.clone(), &rras)).unwrap();

    let mut updates = Vec::new();
    for i in 1..=25i64 {
        if i == 8 || i == 19 {
            continue; // gap > heartbeat (30 s): forces unknown intervals
        }
        let ts = BASE + 10 * i;
        let v = if i % 4 == 0 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value((i as f64 * 5.0) % 23.0)
        };
        updates.push((ts, vec![v]));
    }
    let last_up = apply_updates(&file, &updates);

    check_file(&file, 10, &dss, &rras, last_up, "rotation");
}
