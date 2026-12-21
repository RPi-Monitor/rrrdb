//! Reproducible `create` / `update` performance baseline (issue #4).
//!
//! Dedicated test binary (`[[test]] harness = false`, gated behind the
//! opt-in `perf` Cargo feature in `Cargo.toml`): it is not part of the
//! `cargo test` gates and not part of the shipped library. It only uses the
//! public API and `/proc` (Linux) for memory counters, so `src/` keeps
//! `#![forbid(unsafe_code)]` and the crate itself stays dependency-free.
//!
//! Method and accepted results are recorded in `docs/implementation-notes.md`.
//!
//! ```sh
//! cargo test --release --features perf --test perf -- --out-dir reports/perf
//! cargo test --release --features perf --test perf -- --stress   # adds 1 GiB
//! ```
//!
//! The default scenarios top out at a 50 MiB file (`large-ring`), ~700 times
//! the largest nominal RPi-Monitor profile (ADR-015) and ~7 times the 8 MiB
//! file already exercised by the regular integration tests. The 1 GiB
//! ADR-015-cap scenario (`large-ring-1gib`) is opt-in via `--stress`: it
//! validates the documented file-size bound but is not representative of
//! nominal use and makes the run ~20 times longer.
//!
//! Per scenario:
//!
//! 1. a **child run** (this binary re-executed with
//!    `--worker <scenario> <op index>`) builds the file, records its
//!    current `VmRSS` and minor-fault counter, runs exactly one call of the
//!    operation, then reads this process's `VmHWM` (kernel exact high-water
//!    mark, fresh at `exec`) and minor-fault counter again. A fresh process
//!    per measurement keeps allocator state and the parent's memory out of
//!    the numbers;
//! 2. the **parent** runs [`WARMUP`] warm-up calls, then [`ITERATIONS`]
//!    measured calls of the same operation and reports median, p95, min and
//!    max wall-clock time. `create` uses one fixed `cur_row` (ADR-023) so
//!    every iteration performs identical work.
//!
//! The output directory holds the generated files (~50 MiB by default, ~1 GiB
//! with `--stress`): keep it on a disk, not on a `tmpfs`.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};
use std::time::Instant;

use rrrdb::{
    create_with_cur_row, update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec,
    DsType, Timestamp, UpdateValue, MAX_FILE_SIZE,
};

/// Base timestamp, aligned on every step used by the scenarios.
const BASE: i64 = 1_700_000_000;

/// Measured iterations per operation (median is the reported time).
const ITERATIONS: usize = 30;

/// Warm-up iterations (page cache, allocator, branch predictors).
const WARMUP: usize = 3;

/// A `Vm*` field of `/proc/self/status` in bytes (Linux reports kibibytes).
fn proc_status_bytes(field: &str) -> u64 {
    let status = fs::read_to_string("/proc/self/status").expect("read /proc/self/status");
    let value = status
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .unwrap_or_else(|| panic!("{field} missing from /proc/self/status"));
    let kb = value
        .trim()
        .strip_suffix("kB")
        .unwrap_or_else(|| panic!("{field} without kB unit: {value:?}"));
    kb.trim()
        .parse::<u64>()
        .unwrap_or_else(|e| panic!("bad {field} value {value:?}: {e}"))
        * 1024
}

/// Current resident set size, in bytes.
fn vm_rss_bytes() -> u64 {
    proc_status_bytes("VmRSS")
}

/// Peak resident set size reached so far in this process, in bytes. The
/// kernel tracks it exactly; `exec` starts it fresh, so it is not inherited
/// from the parent process (unlike `getrusage`'s `ru_maxrss` across fork).
fn vm_hwm_bytes() -> u64 {
    proc_status_bytes("VmHWM")
}

/// Minor page faults of this process, from field 10 of `/proc/self/stat`
/// (field 3 is the state, so the 8th field after the parenthesized command
/// name). `/proc/self/status` does not expose `minflt` to unprivileged
/// readers.
fn minor_faults() -> u64 {
    let stat = fs::read_to_string("/proc/self/stat").expect("read /proc/self/stat");
    let tail = &stat[stat.rfind(')').expect("comm in /proc/self/stat") + 1..];
    tail.split_whitespace()
        .nth(7)
        .and_then(|v| v.parse().ok())
        .expect("minflt field in /proc/self/stat")
}

/// One measured operation of a scenario.
#[derive(Clone)]
enum Op {
    Create,
    Update { ts: i64, values: Vec<UpdateValue> },
}

/// A named, reproducible workload.
struct Scenario {
    name: &'static str,
    description: &'static str,
    spec: CreateSpec,
    ops: Vec<(String, Op)>,
    /// Not run unless `--stress` is passed (the 1 GiB ADR-015 file).
    stress: bool,
}

fn gauge(name: &str) -> DataSourceSpec {
    DataSourceSpec {
        name: name.into(),
        ds_type: DsType::Gauge,
        heartbeat: 600,
        min: None,
        max: None,
    }
}

fn average(pdp_per_cdp: u64, rows: u64) -> ArchiveSpec {
    ArchiveSpec {
        cf: ConsolidationFunction::Average,
        xff: 0.5,
        pdp_per_cdp,
        rows,
    }
}

fn spec(
    path: &Path,
    step: u64,
    data_sources: Vec<DataSourceSpec>,
    archives: Vec<ArchiveSpec>,
) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(BASE),
        step,
        data_sources,
        archives,
        overwrite: true,
    }
}

/// Small RPi-Monitor profile: 1 GAUGE DS and the five AVERAGE RRAs of the
/// RPi-Monitor 2.13 templates (step 10), plus one ordinary update at the next
/// step.
fn rpi_monitor(path: &Path) -> Scenario {
    Scenario {
        name: "rpi-monitor",
        description: "1 GAUGE DS, five AVERAGE RRAs (1/8640, 6/2880, 60/2016, 180/1488, 360/8784)",
        spec: spec(
            path,
            10,
            vec![gauge("value")],
            vec![
                average(1, 8640),
                average(6, 2880),
                average(60, 2016),
                average(180, 1488),
                average(360, 8784),
            ],
        ),
        ops: vec![
            ("create".into(), Op::Create),
            (
                "update".into(),
                Op::Update {
                    ts: BASE + 10,
                    values: vec![UpdateValue::Value(42.0)],
                },
            ),
        ],
        stress: false,
    }
}

/// Header-heavy file: 64 DS x 128 RRA (8192 PDP and 8192 CDP prep entries),
/// small rings.
fn header_heavy(path: &Path) -> Scenario {
    Scenario {
        name: "header-heavy",
        description: "64 DS x 128 RRA, step 60, 100 rows each (8192 prep entries of each kind)",
        spec: spec(
            path,
            60,
            (0..64).map(|i| gauge(&format!("ds{i}"))).collect(),
            (0..128u64).map(|i| average(i + 1, 100)).collect(),
        ),
        ops: vec![
            ("create".into(), Op::Create),
            (
                "update".into(),
                Op::Update {
                    ts: BASE + 60,
                    values: (0..64).map(|i| UpdateValue::Value(f64::from(i))).collect(),
                },
            ),
        ],
        stress: false,
    }
}

/// Builds a large-ring scenario: one GAUGE DS and one AVERAGE RRA whose
/// file is approximately `target_bytes` long.
fn ring_scenario(
    path: &Path,
    name: &'static str,
    description: &'static str,
    target_bytes: u64,
    stress: bool,
) -> Scenario {
    // Leave room for the fixed header/layout around the 8-byte data cells.
    let rows = (target_bytes - 4096) / 8;
    Scenario {
        name,
        description,
        spec: spec(path, 10, vec![gauge("value")], vec![average(1, rows)]),
        ops: vec![
            ("create".into(), Op::Create),
            (
                "update".into(),
                Op::Update {
                    ts: BASE + 10,
                    values: vec![UpdateValue::Value(42.0)],
                },
            ),
        ],
        stress,
    }
}

/// Default large ring: a 50 MiB file (6 553 088 rows), ~700 times the
/// largest nominal RPi-Monitor profile (ADR-015) and ~7 times the 8 MiB file
/// of the regular integration tests.
fn large_ring(path: &Path) -> Scenario {
    ring_scenario(
        path,
        "large-ring",
        "1 GAUGE DS, one AVERAGE RRA of 6 553 088 rows (50 MiB, default stress case)",
        50 * 1024 * 1024,
        false,
    )
}

/// Opt-in `--stress` ring: a 1 GiB file at the ADR-015 cap (134 217 216
/// rows). Not representative of nominal use; kept for explicit bound checks.
fn large_ring_stress(path: &Path) -> Scenario {
    ring_scenario(
        path,
        "large-ring-1gib",
        "1 GAUGE DS, one AVERAGE RRA of 134 217 216 rows (1 GiB, ADR-015 cap)",
        MAX_FILE_SIZE,
        true,
    )
}

/// Large time jump: 30 days later, saturating the 259 200-cell RRA and
/// advancing the two coarser rings as well.
fn time_jump(path: &Path) -> Scenario {
    Scenario {
        name: "time-jump",
        description: "1 GAUGE DS, AVERAGE RRAs (1/259_200, 1/1008, 60/2016), update 30 days later",
        spec: spec(
            path,
            10,
            vec![gauge("value")],
            vec![average(1, 259_200), average(1, 1_008), average(60, 2_016)],
        ),
        ops: vec![
            ("create".into(), Op::Create),
            (
                "update".into(),
                Op::Update {
                    ts: BASE + 30 * 86_400,
                    values: vec![UpdateValue::Value(42.0)],
                },
            ),
        ],
        stress: false,
    }
}

fn scenarios(dir: &Path) -> Vec<Scenario> {
    vec![
        rpi_monitor(&dir.join("rpi-monitor.rrd")),
        header_heavy(&dir.join("header-heavy.rrd")),
        large_ring(&dir.join("large-ring.rrd")),
        time_jump(&dir.join("time-jump.rrd")),
        large_ring_stress(&dir.join("large-ring-1gib.rrd")),
    ]
}

/// Runs one call of `op` on a freshly created file (a fixed `cur_row` keeps
/// `create` byte-identical, ADR-023).
fn run_once(spec: &CreateSpec, op: &Op) {
    let cur_rows = vec![0u64; spec.archives.len()];
    match op {
        Op::Create => create_with_cur_row(spec, &cur_rows).expect("create"),
        Op::Update { ts, values } => {
            create_with_cur_row(spec, &cur_rows).expect("create before update");
            update(&spec.path, Timestamp::At(*ts), values).expect("update");
        }
    }
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("{msg}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut out_dir = PathBuf::from("reports/perf");
    let mut markdown = false;
    let mut stress = false;
    let mut worker: Option<(String, usize)> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out-dir" => out_dir = PathBuf::from(next(&mut args, "--out-dir")?),
            "--markdown" => markdown = true,
            "--stress" => stress = true,
            "--worker" => {
                let name = next(&mut args, "--worker")?;
                let index = next(&mut args, "--worker")?
                    .parse()
                    .map_err(|_| "--worker takes <scenario> <op index>".to_string())?;
                worker = Some((name, index));
            }
            other => return Err(format!("unknown argument: {other}")),
        }
    }
    fs::create_dir_all(&out_dir)
        .map_err(|e| format!("cannot create {}: {e}", out_dir.display()))?;
    let scenarios = scenarios(&out_dir);

    if let Some((name, index)) = worker {
        return worker_run(&scenarios, &name, index);
    }

    let mut rows = Vec::new();
    for sc in &scenarios {
        if sc.stress && !stress {
            continue;
        }
        for (index, (op_name, op)) in sc.ops.iter().enumerate() {
            let mem = child_run(&out_dir, sc.name, index)?;
            // The worker leaves the file in its post-call state.
            let file_len = fs::metadata(&sc.spec.path).map_or(0, |m| m.len());
            let samples = timed(sc.spec.clone(), op.clone());
            rows.push(Report {
                scenario: sc.name,
                description: sc.description,
                op: op_name,
                file_len,
                mem,
                samples,
            });
        }
    }

    write_artifacts(&out_dir, &rows)?;
    for r in &rows {
        println!("{}", r.line());
    }
    if markdown {
        print_markdown(&rows);
    }
    Ok(())
}

fn next(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("{flag} needs a value"))
}

/// Child-process measurement of the memory induced by one call.
struct Memory {
    /// Absolute `VmHWM` reached by the time the call returned.
    peak_hwm: u64,
    /// `VmHWM` after the call minus `VmRSS` before it: resident memory the
    /// call added at peak.
    peak_growth: u64,
    /// Minor page faults taken during the call.
    minor_faults: u64,
}

/// Runs this binary as a worker for `(scenario, op index)` and parses its
/// output.
fn child_run(dir: &Path, name: &str, index: usize) -> Result<Memory, String> {
    let exe = std::env::current_exe().map_err(|e| format!("current_exe: {e}"))?;
    let output = Command::new(exe)
        .arg("--out-dir")
        .arg(dir)
        .arg("--worker")
        .arg(name)
        .arg(index.to_string())
        .output()
        .map_err(|e| format!("cannot spawn worker: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "worker {name} failed: {}",
            String::from_utf8_lossy(&output.stderr)
        ));
    }
    let stdout = String::from_utf8_lossy(&output.stdout);
    let field = |key: &str| -> Result<u64, String> {
        stdout
            .split_whitespace()
            .find_map(|kv| kv.strip_prefix(key).and_then(|v| v.strip_prefix('=')))
            .and_then(|v| v.parse().ok())
            .ok_or_else(|| format!("worker {name}: missing or bad {key} in {stdout:?}"))
    };
    Ok(Memory {
        peak_hwm: field("peak_hwm_bytes")?,
        peak_growth: field("peak_growth_bytes")?,
        minor_faults: field("minor_faults")?,
    })
}

/// Worker body: build the file, record current RSS and minor faults, run
/// exactly one call of the op, then report the peak reached during the call.
fn worker_run(scenarios: &[Scenario], name: &str, index: usize) -> Result<(), String> {
    let sc = scenarios
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("unknown scenario {name}"))?;
    let (_, op) = sc
        .ops
        .get(index)
        .ok_or_else(|| format!("scenario {name} has no op {index}"))?;
    let cur_rows = vec![0u64; sc.spec.archives.len()];
    create_with_cur_row(&sc.spec, &cur_rows).map_err(|e| format!("create: {e:?}"))?;
    let baseline_rss = vm_rss_bytes();
    let faults_before = minor_faults();
    match op {
        Op::Create => {
            create_with_cur_row(&sc.spec, &cur_rows).map_err(|e| format!("create: {e:?}"))?
        }
        Op::Update { ts, values } => {
            update(&sc.spec.path, Timestamp::At(*ts), values)
                .map_err(|e| format!("update: {e:?}"))?;
        }
    }
    let call_peak = vm_hwm_bytes();
    let faults_after = minor_faults();
    let faults = faults_after.saturating_sub(faults_before);
    println!(
        "WORKER scenario={name} peak_hwm_bytes={call_peak} peak_growth_bytes={} minor_faults={faults}",
        call_peak.saturating_sub(baseline_rss)
    );
    Ok(())
}

/// Warm-up then [`ITERATIONS`] measured calls; returns sorted nanos.
fn timed(spec: CreateSpec, op: Op) -> Vec<u128> {
    for _ in 0..WARMUP {
        run_once(&spec, &op);
    }
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        let t0 = Instant::now();
        run_once(&spec, &op);
        samples.push(t0.elapsed().as_nanos());
    }
    samples.sort_unstable();
    samples
}

struct Report<'a> {
    scenario: &'a str,
    description: &'a str,
    op: &'a str,
    file_len: u64,
    mem: Memory,
    samples: Vec<u128>,
}

impl Report<'_> {
    fn pct(&self, p: usize) -> f64 {
        let n = self.samples.len();
        self.samples[(n * p).div_ceil(100) - 1] as f64 / 1e6
    }

    fn median(&self) -> f64 {
        self.samples[self.samples.len() / 2] as f64 / 1e6
    }

    fn min(&self) -> f64 {
        self.samples[0] as f64 / 1e6
    }

    fn max(&self) -> f64 {
        self.samples[self.samples.len() - 1] as f64 / 1e6
    }

    fn faults(&self) -> u64 {
        self.mem.minor_faults
    }

    fn line(&self) -> String {
        format!(
            "RESULT scenario={} op={} iterations={} median_ms={:.3} p95_ms={:.3} min_ms={:.3} max_ms={:.3} file_mib={:.1} peak_rss_mib={:.1} peak_rss_growth_kib={} minor_faults={}",
            self.scenario,
            self.op,
            self.samples.len(),
            self.median(),
            self.pct(95),
            self.min(),
            self.max(),
            self.file_len as f64 / (1024.0 * 1024.0),
            self.mem.peak_hwm as f64 / (1024.0 * 1024.0),
            self.mem.peak_growth / 1024,
            self.faults(),
        )
    }

    fn markdown_row(&self) -> String {
        format!(
            "| `{}` | {} | {} | {:.1} MiB | {:.3} ms | {:.3} ms | {:.3} ms | {:.3} ms | {:.1} MiB | {} KiB | {} |\n",
            self.scenario,
            self.op,
            self.description,
            self.file_len as f64 / (1024.0 * 1024.0),
            self.median(),
            self.pct(95),
            self.min(),
            self.max(),
            self.mem.peak_hwm as f64 / (1024.0 * 1024.0),
            self.mem.peak_growth / 1024,
            self.faults(),
        )
    }
}

fn write_artifacts(dir: &Path, rows: &[Report]) -> Result<(), String> {
    let meta = Command::new("rustc").arg("--version").output().ok();
    let meta = meta
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_else(|| "rustc unknown".into());
    let mut out = String::new();
    out.push_str(&format!(
        "# rrrdb create/update performance baseline\n\n{}\n\n",
        meta
    ));
    out.push_str("| scenario | op | description | file | median | p95 | min | max | peak RSS | peak growth | minor faults |\n");
    out.push_str("|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for r in rows {
        out.push_str(&r.markdown_row());
    }
    let path = dir.join("perf.md");
    fs::write(&path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))
}

fn print_markdown(rows: &[Report]) {
    println!(
        "\n| scenario | op | file | median | p95 | min | max | peak RSS | peak growth | minor faults |"
    );
    println!("|---|---|---:|---:|---:|---:|---:|---:|---:|---:|");
    for r in rows {
        println!(
            "| `{}` | {} | {:.1} MiB | {:.3} ms | {:.3} ms | {:.3} ms | {:.3} ms | {:.1} MiB | {} KiB | {} |",
            r.scenario,
            r.op,
            r.file_len as f64 / (1024.0 * 1024.0),
            r.median(),
            r.pct(95),
            r.min(),
            r.max(),
            r.mem.peak_hwm as f64 / (1024.0 * 1024.0),
            r.mem.peak_growth / 1024,
            r.faults(),
        );
    }
}
