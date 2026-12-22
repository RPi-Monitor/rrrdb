//! Reproducible `create` / `update` performance baseline (issue #4).
//!
//! Dedicated test binary (`[[test]] harness = false`, gated behind the
//! opt-in `perf` Cargo feature in `Cargo.toml`): plain `cargo test` does not
//! build or run it, and it is not part of the shipped library.
//! `cargo clippy --all-targets --all-features -- -D warnings` checks it. It
//! only uses the public API and `/proc` (Linux) for memory, fault and I/O
//! counters, so `src/` keeps `#![forbid(unsafe_code)]` and the crate itself
//! stays dependency-free.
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
//!    current `VmRSS`, minor-fault and `/proc/self/io` counters, runs exactly
//!    one call of the operation, then reads this process's `VmHWM` (kernel
//!    exact high-water mark, fresh at `exec`), minor-fault and I/O counters
//!    again. A fresh process per measurement keeps allocator state and the
//!    parent's memory out of the numbers;
//! 2. the **parent** runs [`WARMUP`] warm-up calls, then [`ITERATIONS`]
//!    measured calls of the same operation and reports median, p95, min and
//!    max wall-clock time. `create` uses one fixed `cur_row` (ADR-023) so
//!    every iteration performs identical work. For `update`, a fresh file is
//!    created before the timer starts, so each sample times the update alone.
//!
//! The output directory holds the generated files (~60 MiB by default, ~1 GiB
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

/// Bytes in one MiB.
const MIB: f64 = 1024.0 * 1024.0;

/// Room reserved for the fixed header/layout around the ring cells.
const RING_HEADER_ALLOWANCE: u64 = 4096;

/// Encoded size of one ring cell.
const RING_CELL_BYTES: u64 = 8;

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

/// Bytes read and written through syscalls (`rchar` and `wchar` of
/// `/proc/self/io`). `read_bytes` / `write_bytes` only count storage I/O and
/// stay at zero while the file is in the page cache.
fn io_bytes() -> (u64, u64) {
    let io = fs::read_to_string("/proc/self/io").expect("read /proc/self/io");
    let field = |key: &str| -> u64 {
        io.lines()
            .find_map(|line| line.strip_prefix(key)?.strip_prefix(':'))
            .unwrap_or_else(|| panic!("{key} missing from /proc/self/io"))
            .trim()
            .parse()
            .unwrap_or_else(|e| panic!("bad {key} in /proc/self/io: {e}"))
    };
    (field("rchar"), field("wchar"))
}

/// One measured operation of a scenario.
enum Op {
    Create,
    Update {
        ts: Timestamp,
        values: Vec<UpdateValue>,
    },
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
    DataSourceSpec::Input {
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

/// The two operations every scenario measures: `create`, then one `update`
/// at `ts` with `values`.
fn create_and_update(ts: Timestamp, values: Vec<UpdateValue>) -> Vec<(String, Op)> {
    vec![
        ("create".into(), Op::Create),
        ("update".into(), Op::Update { ts, values }),
    ]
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
        ops: create_and_update(Timestamp::At(BASE + 10), vec![UpdateValue::Value(42.0)]),
        stress: false,
    }
}

/// Header-heavy file: 64 DS x 128 RRA (64 PDP and 8192 CDP prep entries),
/// small rings.
fn header_heavy(path: &Path) -> Scenario {
    Scenario {
        name: "header-heavy",
        description: "64 DS x 128 RRA, step 60, 100 rows each (64 PDP and 8192 CDP prep entries)",
        spec: spec(
            path,
            60,
            (0..64).map(|i| gauge(&format!("ds{i}"))).collect(),
            (0..128u64).map(|i| average(i + 1, 100)).collect(),
        ),
        ops: create_and_update(
            Timestamp::At(BASE + 60),
            (0..64).map(|i| UpdateValue::Value(f64::from(i))).collect(),
        ),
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
    let rows = (target_bytes - RING_HEADER_ALLOWANCE) / RING_CELL_BYTES;
    Scenario {
        name,
        description,
        spec: spec(path, 10, vec![gauge("value")], vec![average(1, rows)]),
        ops: create_and_update(Timestamp::At(BASE + 10), vec![UpdateValue::Value(42.0)]),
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
        "1 GAUGE DS, one AVERAGE RRA of 6 553 088 rows (50 MiB)",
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
        ops: create_and_update(
            Timestamp::At(BASE + 30 * 86_400),
            vec![UpdateValue::Value(42.0)],
        ),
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

fn lookup_op<'a>(
    scenarios: &'a [Scenario],
    name: &str,
    index: usize,
) -> Result<(&'a Scenario, &'a Op), String> {
    let sc = scenarios
        .iter()
        .find(|s| s.name == name)
        .ok_or_else(|| format!("unknown scenario {name}"))?;
    let (_, op) = sc
        .ops
        .get(index)
        .ok_or_else(|| format!("scenario {name} has no op {index}"))?;
    Ok((sc, op))
}

/// Creates the file with a fixed zero `cur_row` so every call does identical
/// work (ADR-023).
fn create_fresh(spec: &CreateSpec) -> Result<(), String> {
    let cur_rows = vec![0u64; spec.archives.len()];
    create_with_cur_row(spec, &cur_rows).map_err(|e| format!("create: {e:?}"))
}

/// Runs one call of `op` on the prepared file.
fn execute(spec: &CreateSpec, op: &Op) -> Result<(), String> {
    match op {
        Op::Create => create_fresh(spec),
        Op::Update { ts, values } => {
            update(&spec.path, *ts, values).map_err(|e| format!("update: {e:?}"))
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
    let mut stress = false;
    let mut worker: Option<(String, usize)> = None;
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--out-dir" => out_dir = PathBuf::from(next(&mut args, "--out-dir")?),
            "--stress" => stress = true,
            "--worker" => {
                let name = next(&mut args, "--worker scenario")?;
                let index = next(&mut args, "--worker index")?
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
            let usage = child_run(&out_dir, sc.name, index)?;
            // The worker leaves the file in its post-call state.
            let file_len = fs::metadata(&sc.spec.path)
                .map_err(|e| format!("stat {}: {e}", sc.spec.path.display()))?
                .len();
            let samples = timed(&sc.spec, op);
            rows.push(Report {
                scenario: sc.name,
                description: sc.description,
                op: op_name,
                file_len,
                usage,
                samples,
            });
        }
    }

    write_artifacts(&out_dir, &rows)?;
    for r in &rows {
        println!("{}", r.line());
    }
    Ok(())
}

fn next(args: &mut impl Iterator<Item = String>, flag: &str) -> Result<String, String> {
    args.next().ok_or_else(|| format!("{flag} needs a value"))
}

/// Resource counters induced by one call, from a fresh child process.
struct ResourceUsage {
    /// Absolute `VmHWM` reached by the time the call returned.
    peak_hwm: u64,
    /// `VmHWM` after the call minus `VmRSS` before it: resident memory the
    /// call added at peak.
    peak_growth: u64,
    /// Minor page faults taken during the call.
    minor_faults: u64,
    /// `rchar` delta across the call: bytes requested by read syscalls.
    io_read_bytes: u64,
    /// `wchar` delta across the call: bytes requested by write syscalls.
    io_write_bytes: u64,
}

/// Runs this binary as a worker for `(scenario, op index)` and parses its
/// output.
fn child_run(dir: &Path, name: &str, index: usize) -> Result<ResourceUsage, String> {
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
    Ok(ResourceUsage {
        peak_hwm: field("peak_hwm_bytes")?,
        peak_growth: field("peak_growth_bytes")?,
        minor_faults: field("minor_faults")?,
        io_read_bytes: field("io_read_bytes")?,
        io_write_bytes: field("io_write_bytes")?,
    })
}

/// Worker body: build the file, record current RSS, faults and I/O counters,
/// run exactly one call of the op, then report the deltas and peak reached
/// during the call.
fn worker_run(scenarios: &[Scenario], name: &str, index: usize) -> Result<(), String> {
    let (sc, op) = lookup_op(scenarios, name, index)?;
    create_fresh(&sc.spec)?;
    let baseline_rss = vm_rss_bytes();
    let faults_before = minor_faults();
    let (read_before, write_before) = io_bytes();
    execute(&sc.spec, op)?;
    // Snapshot I/O before touching `/proc` again so its reads stay out of the
    // `rchar` delta.
    let (read_after, write_after) = io_bytes();
    let call_peak = vm_hwm_bytes();
    let faults_after = minor_faults();
    let faults = faults_after.saturating_sub(faults_before);
    println!(
        "WORKER scenario={name} peak_hwm_bytes={call_peak} peak_growth_bytes={} minor_faults={faults} io_read_bytes={} io_write_bytes={}",
        call_peak.saturating_sub(baseline_rss),
        read_after.saturating_sub(read_before),
        write_after.saturating_sub(write_before),
    );
    Ok(())
}

/// Warm-up then [`ITERATIONS`] measured calls; returns sorted nanoseconds.
/// For `update`, the fresh file is prepared before the timer starts so each
/// sample times the update alone.
fn timed(spec: &CreateSpec, op: &Op) -> Vec<u128> {
    let measure = || -> u128 {
        if matches!(op, Op::Update { .. }) {
            create_fresh(spec).expect("create before update");
        }
        let t0 = Instant::now();
        execute(spec, op).expect("operation");
        t0.elapsed().as_nanos()
    };
    for _ in 0..WARMUP {
        measure();
    }
    let mut samples = Vec::with_capacity(ITERATIONS);
    for _ in 0..ITERATIONS {
        samples.push(measure());
    }
    samples.sort_unstable();
    samples
}

fn ms(nanos: u128) -> f64 {
    nanos as f64 / 1e6
}

fn mib(bytes: u64) -> f64 {
    bytes as f64 / MIB
}

fn kib(bytes: u64) -> u64 {
    bytes / 1024
}

struct Report<'a> {
    scenario: &'a str,
    description: &'a str,
    op: &'a str,
    file_len: u64,
    usage: ResourceUsage,
    samples: Vec<u128>,
}

impl Report<'_> {
    fn pct(&self, p: usize) -> f64 {
        ms(self.samples[(self.samples.len() * p).div_ceil(100) - 1])
    }

    fn median(&self) -> f64 {
        ms(self.samples[self.samples.len() / 2])
    }

    fn min(&self) -> f64 {
        ms(self.samples[0])
    }

    fn max(&self) -> f64 {
        ms(self.samples[self.samples.len() - 1])
    }

    fn line(&self) -> String {
        format!(
            "RESULT scenario={} op={} iterations={} median_ms={:.3} p95_ms={:.3} min_ms={:.3} max_ms={:.3} file_mib={:.1} peak_rss_mib={:.1} peak_rss_growth_kib={} minor_faults={} io_read_mib={:.1} io_write_mib={:.1}",
            self.scenario,
            self.op,
            self.samples.len(),
            self.median(),
            self.pct(95),
            self.min(),
            self.max(),
            mib(self.file_len),
            mib(self.usage.peak_hwm),
            kib(self.usage.peak_growth),
            self.usage.minor_faults,
            mib(self.usage.io_read_bytes),
            mib(self.usage.io_write_bytes),
        )
    }

    fn markdown_row(&self) -> String {
        format!(
            "| `{}` | {} | {} | {:.1} MiB | {:.3} ms | {:.3} ms | {:.3} ms | {:.3} ms | {:.1} MiB | {} KiB | {} | {:.1} MiB | {:.1} MiB |\n",
            self.scenario,
            self.op,
            self.description,
            mib(self.file_len),
            self.median(),
            self.pct(95),
            self.min(),
            self.max(),
            mib(self.usage.peak_hwm),
            kib(self.usage.peak_growth),
            self.usage.minor_faults,
            mib(self.usage.io_read_bytes),
            mib(self.usage.io_write_bytes),
        )
    }
}

fn write_artifacts(dir: &Path, rows: &[Report]) -> Result<(), String> {
    let output = Command::new("rustc")
        .arg("--version")
        .output()
        .map_err(|e| format!("cannot run rustc --version: {e}"))?;
    if !output.status.success() {
        return Err(format!(
            "rustc --version failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    let meta = String::from_utf8_lossy(&output.stdout).trim().to_string();
    let mut out = String::new();
    out.push_str(&format!(
        "# rrrdb create/update performance baseline\n\n{}\n\n",
        meta
    ));
    out.push_str("| scenario | op | description | file | median | p95 | min | max | peak RSS | peak growth | minor faults | I/O read | I/O write |\n");
    out.push_str("|---|---|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n");
    for r in rows {
        out.push_str(&r.markdown_row());
    }
    let path = dir.join("perf.md");
    fs::write(&path, out).map_err(|e| format!("cannot write {}: {e}", path.display()))
}
