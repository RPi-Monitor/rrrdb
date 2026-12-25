//! P51 — compatibility proof with the target reader `javascriptrrd`
//! (the version embedded in RPi-Monitor 2.13, vendored byte-exact in
//! `tests/fixtures/javascriptrrd/`, see its MANIFEST.md).
//!
//! For each scenario, a file is produced **only by the crate**
//! (`rrrdb::create` + `rrrdb::update`), then read by the real JavaScript
//! reader executed under Node (`tests/harness/read-rrd.js`). The test
//! asserts the full read path of the reader:
//! - acceptance: `RRDFile` does not throw (magic, version `0003`,
//!   `magic_float` endianness/width detection); rejection with
//!   `Unsupported RRD version 0005.` is asserted for files containing
//!   `DCOUNTER` or `DDERIVE`, which the crate stamps `0005` like RRDtool;
//! - metadata: `min_step`, `last_update`, DS names/types and input-DS
//!   min/max (for `COMPUTE`, the reader's fixed-offset RPN reinterpretation
//!   is asserted as the documented accepted difference), RRA
//!   cf/rows/pdp_per_row/step, `cur_row` bounds;
//! - consolidated data: every ring element read by `javascriptrrd`
//!   (`RRDRRA.getEl`) is compared, by timestamp, with `rrdtool fetch` on
//!   the same file (oracle). Ring row `r` (0 = oldest) has timestamp
//!   `floor(last_up / rra_step) * rra_step - (rows - 1 - r) * rra_step`.
//!
//! Acceptance scenarios cover the RPi-Monitor perimeter (`GAUGE`, `DERIVE`)
//! and every other `0003` DS type (`ABSOLUTE`, `COUNTER`, `COMPUTE`),
//! proving that the reader ignores `dst` rather than rejecting unknown types
//! (accepted difference, see `docs/javascriptrrd-compat.md`). Files with
//! `DDERIVE` or `DCOUNTER` are stamped `0005` by the crate (matching
//! RRDtool) and explicitly rejected by the vendored reader, which only
//! accepts versions `0001`/`0003`/`0004`.
//!
//! Like P50, this suite shells out to host tools (`node`, `rrdtool`) and is
//! skipped on the i686 measurement proxy, which has no `rrdtool` binary.
//! `node` and `rrdtool` are test-only tools: the crate itself has no
//! runtime dependency on them.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::common::{
    assert_approx_eq, ds_spec, parse_fetch_multi, rrdtool, temp_dir, BASE, RPI_MONITOR_RRAS,
};
use rrrdb::{
    update, ArchiveSpec, ComputeExpression, ConsolidationFunction, CreateSpec, DataSourceSpec,
    DsType, Timestamp, UpdateValue,
};

/// Native C `unsigned long` width of this target (P64 A16/CA-3: `ULONG_SIZE`
/// is no longer re-exported; the RRD format uses the C native width).
fn ulong_size() -> u64 {
    std::mem::size_of::<std::os::raw::c_ulong>() as u64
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

/// Runs the vendored `javascriptrrd` reader and asserts that it rejects the
/// file with the expected error message (version `0005` files).
fn reject_with_javascriptrrd(file: &Path, expected: &str, ctx: &str) {
    let out = Command::new("node")
        .arg(harness_path())
        .arg(file)
        .output()
        .expect("failed to run node (nodejs is required for the P51 tests)");
    assert!(
        !out.status.success(),
        "{ctx}: javascriptrrd unexpectedly accepted {}",
        file.display()
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stderr.contains(expected),
        "{ctx}: expected javascriptrrd rejection containing {expected:?}, got {stderr:?}"
    );
}

// --- spec builders ---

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
fn check_file(file: &Path, create_spec: &CreateSpec, last_up: i64, ctx: &str) {
    let step = create_spec.step;
    let data_sources = &create_spec.data_sources;
    let rras = &create_spec.archives;
    let js = read_with_javascriptrrd(file);

    // Acceptance + header detection (magic, version, magic_float).
    assert_eq!(js.get("magic"), "RRD", "{ctx}: magic");
    assert_eq!(js.get("version"), "0003", "{ctx}: version");
    assert_eq!(js.u64("float_align"), 8, "{ctx}: float_align");
    assert_eq!(
        js.u64("int_width"),
        ulong_size(),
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
            ds.name(),
            "{ctx}: ds[{i}].name"
        );
        assert_eq!(
            js.get(&format!("ds[{i}].type")),
            ds.ds_type().as_str(),
            "{ctx}: ds[{i}].type"
        );
        let mn = js.f64(&format!("ds[{i}].min"));
        let mx = js.f64(&format!("ds[{i}].max"));
        if matches!(ds, DataSourceSpec::Compute { .. }) {
            // javascriptrrd has no COMPUTE-specific parsing: `getMin` and
            // `getMax` blindly read the doubles at `par[1]`/`par[2]`
            // (ds_def + 48/+56), which for COMPUTE hold RPN node bytes.
            // With the short expressions used by the scenarios the high
            // bytes are zero, so its `getDoubleAt` returns 0.0. This is an
            // accepted reader behaviour (docs/javascriptrrd-compat.md), not
            // a DS bound: COMPUTE has none on disk.
            assert_eq!(mn, 0.0, "{ctx}: ds[{i}].min (COMPUTE RPN bytes)");
            assert_eq!(mx, 0.0, "{ctx}: ds[{i}].max (COMPUTE RPN bytes)");
        } else {
            match ds.min() {
                None => assert!(mn.is_nan(), "{ctx}: ds[{i}].min should be unknown"),
                Some(v) => assert_approx_eq(mn, v, &format!("{ctx}: ds[{i}].min")),
            }
            match ds.max() {
                None => assert!(mx.is_nan(), "{ctx}: ds[{i}].max should be unknown"),
                Some(v) => assert_approx_eq(mx, v, &format!("{ctx}: ds[{i}].max")),
            }
        }
    }

    // RRA definitions + consolidated data.
    assert_eq!(js.u64("rra_cnt") as usize, rras.len(), "{ctx}: rra_cnt");
    let file_str = file.to_str().unwrap();
    for (i, rra) in rras.iter().enumerate() {
        let pdp_per_cdp = rra.pdp_per_cdp;
        let rows = rra.rows;
        assert_eq!(
            js.get(&format!("rra[{i}].cf")),
            rra.cf.as_str(),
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
        let fetch_rows = parse_fetch_multi(&fetch);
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
    let dir = temp_dir("p51", "rpi_profile");
    let file = dir.path().join("load.rrd");
    let dss = vec![ds_spec("load", DsType::Gauge, 600, None, None)];
    let create_spec = spec(&file, 10, dss, &RPI_MONITOR_RRAS);
    rrrdb::create(&create_spec).unwrap();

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

    check_file(&file, &create_spec, last_up, "rpi_profile");
}

/// Two DS (DERIVE with a lower bound, GAUGE with min/max), two RRAs,
/// mixed known/unknown values.
#[test]
fn p51_derive_multi_ds() {
    let dir = temp_dir("p51", "multi_ds");
    let file = dir.path().join("net.rrd");
    let dss = vec![
        ds_spec("rx", DsType::Derive, 600, Some(0.0), None),
        ds_spec("temp", DsType::Gauge, 600, Some(-40.0), Some(85.0)),
    ];
    let rras = [(1u64, 50u64), (6, 20)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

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

    check_file(&file, &create_spec, last_up, "multi_ds");
}

/// Short heartbeat + gaps + unknowns: unknown propagation and ring
/// rotation (25 updates over rings of 10 and 6 rows).
#[test]
fn p51_unknown_and_ring_rotation() {
    let dir = temp_dir("p51", "rotation");
    let file = dir.path().join("m.rrd");
    let dss = vec![ds_spec("m", DsType::Gauge, 30, None, None)];
    let rras = [(1u64, 10u64), (3, 6)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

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

    check_file(&file, &create_spec, last_up, "rotation");
}

/// `ABSOLUTE` DS: values are divided by elapsed time; min bound on the
/// rate, mixed known/unknown updates.
#[test]
fn p51_absolute_ds() {
    let dir = temp_dir("p51", "absolute");
    let file = dir.path().join("abs.rrd");
    let dss = vec![ds_spec("abs", DsType::Absolute, 600, Some(0.0), None)];
    let rras = [(1u64, 20u64), (3, 10)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

    let mut updates = Vec::new();
    for i in 1..=30i64 {
        let ts = BASE + 10 * i;
        let v = if i == 9 || i == 23 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value((i as f64 * 37.0) % 240.0 + 20.0)
        };
        updates.push((ts, vec![v]));
    }
    let last_up = apply_updates(&file, &updates);

    check_file(&file, &create_spec, last_up, "absolute");
}

/// `DDERIVE` DS: the crate stamps the file `0005` like RRDtool, and the
/// vendored `javascriptrrd` explicitly rejects that version (outside the
/// RPi-Monitor compatibility perimeter).
#[test]
fn p51_dderive_rejected_as_version_0005() {
    let dir = temp_dir("p51", "dderive");
    let file = dir.path().join("dd.rrd");
    let dss = vec![ds_spec("dd", DsType::DDerive, 600, None, None)];
    let rras = [(1u64, 20u64), (2, 12)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

    let mut updates = Vec::new();
    for i in 1..=30i64 {
        let ts = BASE + 10 * i;
        let v = if i == 6 || i == 19 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(100.0 + (i as f64 * 2.75) % 17.0 - i as f64 * 0.5)
        };
        updates.push((ts, vec![v]));
    }
    apply_updates(&file, &updates);

    assert_eq!(
        &std::fs::read(&file).unwrap()[4..9],
        b"0005\0",
        "DDERIVE file must carry version 0005"
    );
    reject_with_javascriptrrd(
        &file,
        "Unsupported RRD version 0005.",
        "DDERIVE version 0005",
    );
}

/// `COUNTER` DS: integer readings crossing the 32-bit wrap (overflow
/// addend), min bound on the rate and unknown updates.
#[test]
fn p51_counter_ds() {
    let dir = temp_dir("p51", "counter");
    let file = dir.path().join("cnt.rrd");
    let dss = vec![ds_spec("cnt", DsType::Counter, 600, Some(0.0), None)];
    let rras = [(1u64, 20u64), (4, 8)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

    let mut raw = 4_294_966_000u64;
    let mut updates = Vec::new();
    for i in 1..=30i64 {
        let ts = BASE + 10 * i;
        let v = if i == 12 || i == 25 {
            UpdateValue::Unknown
        } else {
            if i == 10 {
                raw = 100;
            } else {
                raw += i as u64 * 10;
            }
            UpdateValue::Value(raw as f64)
        };
        updates.push((ts, vec![v]));
    }
    let last_up = apply_updates(&file, &updates);

    check_file(&file, &create_spec, last_up, "counter");
}

/// `DCOUNTER` DS: the crate stamps the file `0005` like RRDtool, and the
/// vendored `javascriptrrd` explicitly rejects that version (outside the
/// RPi-Monitor compatibility perimeter).
#[test]
fn p51_dcounter_rejected_as_version_0005() {
    let dir = temp_dir("p51", "dcounter");
    let file = dir.path().join("dcnt.rrd");
    let dss = vec![ds_spec("dcnt", DsType::DCounter, 600, None, None)];
    let rras = [(1u64, 20u64), (3, 10)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

    let mut updates = Vec::new();
    for i in 1..=30i64 {
        let ts = BASE + 10 * i;
        let v = if i == 11 || i == 24 {
            UpdateValue::Unknown
        } else if i == 8 {
            UpdateValue::Value(10.0) // lower positive: direction reversal => U
        } else if i <= 10 {
            UpdateValue::Value(50.0 + i as f64 * 1.5)
        } else if i <= 20 {
            UpdateValue::Value(-10.0 - i as f64 * 2.25)
        } else {
            UpdateValue::Value(20.0 + i as f64 * 1.25)
        };
        updates.push((ts, vec![v]));
    }
    apply_updates(&file, &updates);

    assert_eq!(
        &std::fs::read(&file).unwrap()[4..9],
        b"0005\0",
        "DCOUNTER file must carry version 0005"
    );
    reject_with_javascriptrrd(
        &file,
        "Unsupported RRD version 0005.",
        "DCOUNTER version 0005",
    );
}

/// `COMPUTE` DS (sum and comparison over two input DS): only the input DS
/// receive update values; unknown propagation is exercised on both.
#[test]
fn p51_compute_ds() {
    let dir = temp_dir("p51", "compute");
    let file = dir.path().join("comp.rrd");
    let dss = vec![
        ds_spec("a", DsType::Gauge, 600, None, None),
        ds_spec("b", DsType::Gauge, 600, Some(0.0), Some(100.0)),
        DataSourceSpec::compute(
            "sum",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::Add,
            ],
        ),
        DataSourceSpec::compute(
            "flag",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::GreaterThan,
            ],
        ),
    ];
    let rras = [(1u64, 20u64), (3, 10)];
    let create_spec = spec(&file, 10, dss, &rras);
    rrrdb::create(&create_spec).unwrap();

    let mut updates = Vec::new();
    for i in 1..=30i64 {
        let ts = BASE + 10 * i;
        let a = if i == 8 || i == 21 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value((i as f64 * 7.0) % 50.0 + 10.0)
        };
        let b = if i == 18 {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value((i as f64 * 5.0) % 30.0 + 5.0)
        };
        updates.push((ts, vec![a, b]));
    }
    let last_up = apply_updates(&file, &updates);

    check_file(&file, &create_spec, last_up, "compute");
}
