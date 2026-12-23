//! Shared helpers for the rrrdb integration tests (P64 action A9 / audit
//! TA-1): a RAII temporary directory that cleans itself up on drop (even on
//! panic) and lives under `CARGO_TARGET_TMPDIR` (the `target/tmp` directory
//! on the main disk) instead of `/tmp` (a 16 GiB tmpfs on this host), so
//! test artifacts never exhaust the tmpfs quota; plus the spec builders and
//! `rrdtool`-oracle wrappers that used to be copy-pasted in every test file.

use std::path::{Path, PathBuf};
use std::process::Command;

use rrrdb::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Error, RrdState,
    Timestamp,
};

/// A temporary directory that is removed automatically when dropped.
///
/// Uses `CARGO_TARGET_TMPDIR` (set by cargo for integration tests) so the
/// directory lives on the main filesystem, not in the size-limited `/tmp`
/// tmpfs. The `Drop` impl guarantees cleanup even if the test panics.
pub struct TempDir(PathBuf);

impl TempDir {
    /// Creates a fresh unique temporary directory for `tag`.
    pub fn new(tag: &str) -> Self {
        let base = PathBuf::from(env!("CARGO_TARGET_TMPDIR"));
        let dir = base.join(format!("rrrdb_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        TempDir(dir)
    }

    /// Path of the temporary directory.
    pub fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempDir {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Creates a fresh temporary directory named `{prefix}_{tag}`.
pub fn temp_dir(prefix: &str, tag: &str) -> TempDir {
    TempDir::new(&format!("{prefix}_{tag}"))
}

/// Base timestamp for all differential scenarios: a multiple of 10 (aligned
/// on step 10).
pub const BASE: i64 = 1_699_999_980;

/// Every input (non-COMPUTE) data source type, shared by property and fuzz
/// replay generators.
pub const INPUT_DS_TYPES: [DsType; 6] = [
    DsType::Gauge,
    DsType::Derive,
    DsType::Absolute,
    DsType::Counter,
    DsType::DCounter,
    DsType::DDerive,
];

/// Every consolidation function accepted by the crate.
pub const CFS: [ConsolidationFunction; 4] = [
    ConsolidationFunction::Average,
    ConsolidationFunction::Maximum,
    ConsolidationFunction::Minimum,
    ConsolidationFunction::Last,
];

/// The five RRA families of the RPi-Monitor profiles:
/// `(pdp_per_cdp, rows)` for each `AVERAGE` archive, `xff = 0.5`.
pub const RPI_MONITOR_RRAS: [(u64, u64); 5] = [
    (1, 8640),   // 1 day, step granularity
    (6, 2880),   // 2 days, 1 min
    (60, 2016),  // 2 weeks, 10 min
    (180, 1488), // 1 month, 30 min
    (360, 8784), // 1 year, 1 h
];

/// Deterministic `create`: all `cur_row` start at 0 (ADR-023).
pub fn create_det(spec: &CreateSpec) -> Result<(), Error> {
    let zeros = vec![0u64; spec.archives.len()];
    rrrdb::create_with_cur_row(spec, &zeros)
}

/// Minimal spec: one GAUGE DS (`value`, heartbeat 600, min/max U), step 10,
/// start 10, one AVERAGE RRA (xff 0.5, 1 pdp/cdp, 10 rows).
pub fn minimal_spec(path: &Path) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(10),
        step: 10,
        data_sources: vec![DataSourceSpec::Input {
            name: "value".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 10,
        }],
        overwrite: false,
    }
}

/// Spec with a single caller-provided DS and one AVERAGE RRA
/// (xff 0.5, 1 pdp/cdp, 100 rows).
pub fn spec_single_ds(path: &Path, start: i64, step: u64, ds: DataSourceSpec) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources: vec![ds],
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 100,
        }],
        overwrite: false,
    }
}

/// Spec with a single GAUGE DS (`v`, heartbeat 600, min/max U) and
/// caller-provided RRAs as `(cf, xff, pdp_per_cdp, rows)` tuples.
pub fn spec_with_rras(
    path: &Path,
    start: i64,
    step: u64,
    rras: Vec<(ConsolidationFunction, f64, u64, u64)>,
) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources: vec![DataSourceSpec::Input {
            name: "v".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        }],
        archives: rras
            .into_iter()
            .map(|(cf, xff, pdp_per_cdp, rows)| ArchiveSpec {
                cf,
                xff,
                pdp_per_cdp,
                rows,
            })
            .collect(),
        overwrite: false,
    }
}

/// Overwrites `last_up` in `path` with a native `time_t` value, simulating a
/// foreign RRD file whose live head predates the Unix epoch.
pub fn seed_last_up(path: &Path, last_up: i64) {
    let state = RrdState::open(path).unwrap();
    let off = state.layout.live_head_off;
    let size = std::mem::size_of::<isize>();
    let mut buf = std::fs::read(path).unwrap();
    buf[off..off + size].copy_from_slice(&last_up.to_le_bytes()[..size]);
    std::fs::write(path, buf).unwrap();
}

/// Reads one ring-buffer cell (RRA `rra_idx`, DS `ds_idx`) at each ring's
/// current row.
pub fn ring_value(path: &Path, rra_idx: usize, ds_idx: usize) -> f64 {
    let state = RrdState::open(path).unwrap();
    let ds_cnt = state.ds_cnt as usize;
    let mut base = state.layout.data_off;
    for rra in &state.rra_defs[..rra_idx] {
        base += rra.row_cnt as usize * ds_cnt * std::mem::size_of::<f64>();
    }
    let row = state.rra_ptrs[rra_idx] as usize;
    let off = base + (row * ds_cnt + ds_idx) * std::mem::size_of::<f64>();
    let buf = std::fs::read(path).unwrap();
    f64::from_le_bytes(buf[off..off + 8].try_into().unwrap())
}

/// Builds a `DataSourceSpec` from its fields.
pub fn ds_spec(
    name: &str,
    ds_type: DsType,
    heartbeat: u64,
    min: Option<f64>,
    max: Option<f64>,
) -> DataSourceSpec {
    DataSourceSpec::Input {
        name: name.into(),
        ds_type,
        heartbeat,
        min,
        max,
    }
}

/// Builds a GAUGE `DataSourceSpec`.
pub fn gauge(name: &str, heartbeat: u64, min: Option<f64>, max: Option<f64>) -> DataSourceSpec {
    ds_spec(name, DsType::Gauge, heartbeat, min, max)
}

/// Builds a DERIVE `DataSourceSpec` with min/max U.
pub fn derive(name: &str, heartbeat: u64) -> DataSourceSpec {
    ds_spec(name, DsType::Derive, heartbeat, None, None)
}

/// Runs `rrdtool` and returns stdout, panics on failure.
pub fn rrdtool(args: &[&str]) -> String {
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

/// Runs `rrdtool`, returns (success, stderr) without panicking.
pub fn rrdtool_status(args: &[&str]) -> (bool, String) {
    let out = Command::new("rrdtool")
        .args(args)
        .output()
        .expect("failed to run rrdtool");
    (
        out.status.success(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Runs `rrdtool` with `path` appended as the last argument, returns the
/// raw `Output` (for tests that check the exit status themselves).
///
/// The rrdtool oracle only runs on the supported targets (ADR-007).
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
pub fn rrdtool_output(args: &[&str], path: &Path) -> std::process::Output {
    Command::new("rrdtool")
        .args(args)
        .arg(path)
        .output()
        .expect("rrdtool must be installed for tests (oracle)")
}

/// Replaces decimal commas (FR locale) with dots, digit-to-digit only.
pub fn normalize_locale(s: &str) -> String {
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

/// Normalizes `rrdtool info` output for comparison: strips the `filename`
/// line and every `rra[N].cur_row` line (random at create time, ADR-023),
/// and normalizes the decimal separator.
pub fn normalize_info(s: &str) -> String {
    let mut out = String::new();
    for line in s.lines() {
        let t = line.trim_end();
        if t.starts_with("filename =") {
            continue;
        }
        if t.contains(".cur_row =") {
            continue;
        }
        out.push_str(&normalize_locale(t));
        out.push('\n');
    }
    out
}

/// Parses `rrdtool fetch` output into (timestamp, values[]) rows.
/// Handles one or more DS columns; NaN parses as NaN.
pub fn parse_fetch_multi(s: &str) -> Vec<(i64, Vec<f64>)> {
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

/// Parses single-DS `rrdtool fetch` output into (timestamp, value) pairs.
pub fn parse_fetch(s: &str) -> Vec<(i64, f64)> {
    parse_fetch_multi(s)
        .into_iter()
        .filter(|(ts, _)| *ts >= 0)
        .map(|(ts, row)| (ts, row.first().copied().unwrap_or(f64::NAN)))
        .collect()
}

/// Deterministic std-only xorshift64* PRNG, identical on all targets.
pub struct Rng(u64);

impl Rng {
    /// Creates a PRNG from `seed` (forced odd so a zero state cannot stick).
    pub fn new(seed: u64) -> Self {
        Rng(seed | 1)
    }

    /// Next raw 64-bit value.
    pub fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `[0, n)`.
    pub fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// Uniform in `[lo, hi]`, inclusive.
    pub fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }

    /// True with probability `pct / 100`.
    pub fn chance(&mut self, pct: u64) -> bool {
        self.below(100) < pct
    }
}

/// Per-case seed derived from a campaign-wide base seed and its tags.
pub fn case_seed(base_seed: u64, prop_tag: u64, case: u64) -> u64 {
    base_seed
        ^ prop_tag.wrapping_mul(0xA076_1D64_78BD_642F)
        ^ case.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Parsed single-DS `rrdtool fetch` rows: (timestamp, value) pairs.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
pub type FetchRows = Vec<(i64, f64)>;

/// Compares two parsed single-DS fetch row lists.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
pub fn assert_fetch_eq(oracle: &[(i64, f64)], ours: &[(i64, f64)], ctx: &str) {
    assert_eq!(oracle.len(), ours.len(), "{ctx}: row count mismatch");
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts, "{ctx}: timestamp mismatch");
        assert_approx_eq(*ov, *mv, &format!("{ctx} ts={ots}"));
    }
}

/// Creates the same file with rrdtool and rrrdb, applies the same updates
/// to both, and returns the parsed fetch rows of each.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[allow(clippy::too_many_arguments)]
pub fn differential_fetch(
    prefix: &str,
    tag: &str,
    base: i64,
    step: u64,
    rra_defs: &[&str],
    updates: &[(i64, &str)],
    cf: &str,
    resolution: u64,
) -> (FetchRows, FetchRows) {
    let dir = temp_dir(prefix, tag);
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");
    let base_s = base.to_string();
    let step_s = step.to_string();
    let mut args = vec![
        "create",
        oracle.to_str().unwrap(),
        "--step",
        &step_s,
        "--start",
        &base_s,
        "DS:v:GAUGE:600:U:U",
    ];
    for r in rra_defs {
        args.push(r);
    }
    rrdtool(&args);
    let rras: Vec<(ConsolidationFunction, f64, u64, u64)> = rra_defs
        .iter()
        .map(|s| {
            let parts: Vec<&str> = s.split(':').collect();
            let cf = match parts[1] {
                "AVERAGE" => ConsolidationFunction::Average,
                "MAX" => ConsolidationFunction::Maximum,
                "MIN" => ConsolidationFunction::Minimum,
                "LAST" => ConsolidationFunction::Last,
                other => panic!("unknown CF {other}"),
            };
            (
                cf,
                parts[2].parse().unwrap(),
                parts[3].parse().unwrap(),
                parts[4].parse().unwrap(),
            )
        })
        .collect();
    create_det(&spec_with_rras(&ours, base, step, rras)).unwrap();
    for (ts, val) in updates {
        rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{val}")]);
        let uv = if *val == "U" {
            rrrdb::UpdateValue::Unknown
        } else {
            rrrdb::UpdateValue::Value(val.parse().unwrap())
        };
        rrrdb::update(&ours, Timestamp::At(*ts), &[uv]).unwrap();
    }
    let end = base + (updates.len() as i64 + 2) * step as i64;
    let end_s = end.to_string();
    let res_s = resolution.to_string();
    let of = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        cf,
        "--start",
        &base_s,
        "--end",
        &end_s,
        "--resolution",
        &res_s,
    ]);
    let mf = rrdtool(&[
        "fetch",
        ours.to_str().unwrap(),
        cf,
        "--start",
        &base_s,
        "--end",
        &end_s,
        "--resolution",
        &res_s,
    ]);
    (parse_fetch(&of), parse_fetch(&mf))
}

/// Compares two f64 values with NaN and infinity equality and a relative epsilon.
pub fn assert_approx_eq(a: f64, b: f64, ctx: &str) {
    if a.is_nan() && b.is_nan() {
        return;
    }
    if a.is_infinite() || b.is_infinite() {
        assert_eq!(a, b, "{ctx}");
        return;
    }
    let tol = 1e-9 * a.abs().max(b.abs()).max(1.0);
    assert!((a - b).abs() <= tol, "{ctx}: {a} != {b}");
}
