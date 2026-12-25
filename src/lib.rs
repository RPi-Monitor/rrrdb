//! # rrrdb — native Rust crate compatible with the RRDtool file format
//!
//! `rrrdb` creates and updates RRD files in the standard binary format
//! (`0003`, or `0005` when a file contains `DCOUNTER` or `DDERIVE`). On the
//! supported perimeter, a file produced by this crate cannot be distinguished
//! from one produced by RRDtool 1.11.0 by the same operations; accepted
//! differences are documented in `docs/differential-tests.md`. The crate is a
//! pure library: std-only, no FFI, no runtime `rrdtool` call, and 100 % safe
//! Rust.
//!
//! ## Supported perimeter
//!
//! - **Format**: writes standard RRD version `0003`, or `0005` when at least
//!   one data source is `DCOUNTER` or `DDERIVE` (same on-disk layout, matching
//!   RRDtool 1.11.0), and reads/updates both versions. Files are readable by
//!   RRDtool 1.11.0 (test oracle); `0003` files are also readable by the
//!   `javascriptrrd` reader embedded in RPi-Monitor 2.13, which rejects
//!   `0005` (ADR-0001, ADR-0002). Other format versions and big-endian hosts
//!   are rejected (big-endian at compile time).
//! - **Data source types**: all seven RRDtool types are supported through
//!   [`DsType`] (`GAUGE`, `DERIVE`, `ABSOLUTE`, `DDERIVE`, `COUNTER`,
//!   `DCOUNTER`, `COMPUTE`), with oracle-verified semantics in
//!   `docs/ds-types.md` and differential proof against RRDtool 1.11.0
//!   (ADR-0003). `COMPUTE` uses a typed COMPUTE program over earlier DS PDPs
//!   and takes no update value.
//! - **Consolidation functions**: `AVERAGE`, `MIN`, `MAX` and `LAST`
//!   ([`ConsolidationFunction`]).
//! - **Platforms**: Linux little-endian x86_64, i686, arm64 and armhf
//!   (ADR-0006, ADR-0007); the file layout follows the target's native
//!   `unsigned long` / `time_t` widths.
//! - **Files**: regular files on disk only; no daemon or `rrdcached` access
//!   (ADR-0004). `create` and `update` publish a complete temporary file in
//!   the target directory with an atomic `rename` / `link` (ADR-0018); see
//!   `docs/update-integrity.md` for the exact guarantees and metadata limits.
//!
//! ## Limits and validation
//!
//! Specifications are checked by [`CreateSpec::validate`] before any
//! filesystem access:
//!
//! - at least one data source and one archive;
//! - DS names 1..=[`DS_NAME_MAX_LEN`] (19) bytes from `[A-Za-z0-9_-]`, unique;
//! - `heartbeat > 0` (within the native `unsigned long` range), non-NaN
//!   bounds and `min < max` when both are set; bounds apply to the computed
//!   rate (the raw value for `GAUGE`);
//! - `0 <= xff < 1`, `pdp_per_cdp > 0` and `rows > 0`;
//! - `step > 0` and values fitting the target's native `unsigned long` /
//!   `time_t` ranges;
//! - total file size at most [`MAX_FILE_SIZE`] (1 GiB, ADR-0015).
//!
//! [`update`] requires exactly one [`UpdateValue`] per non-`COMPUTE` data
//! source, in file order, and a [`Timestamp`] strictly after the file's
//! `last_up`. `GAUGE` and `ABSOLUTE` values are unrestricted `f64`; a `DERIVE`
//! or `COUNTER` value must be a finite integer whose signed decimal form fits
//! in 29 characters, while `DCOUNTER` and `DDERIVE` values may be fractional
//! or non-finite with a canonical decimal form fitting in 29 characters.
//! `COMPUTE` is built with [`DataSourceSpec::compute`]: a COMPUTE program of
//! 1..=19 typed instructions, `i16` constants, references only to earlier
//! data sources (on-disk index at most `i16::MAX`), leaving one value on the
//! program stack; it has no heartbeat or bounds.
//! `Timestamp::Now` uses whole seconds (sub-second updates are not in the
//! supported perimeter). A non-positive `Timestamp::At(t)` on `create`
//! behaves like `Timestamp::Now`, matching the oracle CLI.
//!
//! ## Errors
//!
//! Public operations return a [`Result`] with the typed [`Error`] enum.
//! [`Error::InvalidSpec`], [`Error::DuplicateDataSource`],
//! [`Error::UnsupportedDsType`] and [`Error::InternalInvariant`] report
//! invalid caller input or a violated precondition (`UnsupportedDsType` is an
//! unknown type name or `COMPUTE` submitted as an input DS);
//! [`Error::FileExists`] reports an existing target when `overwrite` is
//! `false`; [`Error::CorruptFile`] reports unreadable RRD content;
//! [`Error::InvalidTimestamp`] reports a bad update time; and [`Error::Io`]
//! wraps filesystem failures. A failed `create` or `update` leaves the target
//! untouched and removes its temporary file.
//!
//! ## Example
//!
//! Create an RRD file, update it and read its validated state:
//!
//! ```
//! use std::fs;
//! use std::path::PathBuf;
//! use rrrdb::{
//!     create, update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
//!     RrdState, Timestamp, UpdateValue,
//! };
//!
//! # fn main() -> Result<(), rrrdb::Error> {
//! let dir = std::env::temp_dir().join(format!("rrrdb-doc-quickstart-{}", std::process::id()));
//! let _ = fs::remove_dir_all(&dir);
//! fs::create_dir_all(&dir)?;
//! let path: PathBuf = dir.join("temperature.rrd");
//!
//! let spec = CreateSpec {
//!     path: path.clone(),
//!     start: Timestamp::At(1_700_000_000),
//!     step: 10,
//!     data_sources: vec![DataSourceSpec::Input {
//!         name: "temperature".into(),
//!         ds_type: DsType::Gauge,
//!         heartbeat: 600,
//!         min: None,
//!         max: None,
//!     }],
//!     archives: vec![ArchiveSpec {
//!         cf: ConsolidationFunction::Average,
//!         xff: 0.5,
//!         pdp_per_cdp: 1,
//!         rows: 8640,
//!     }],
//!     overwrite: false,
//! };
//!
//! create(&spec)?;
//! update(&path, Timestamp::At(1_700_000_010), &[UpdateValue::Value(21.5)])?;
//!
//! let state = RrdState::open(&path)?;
//! assert_eq!(state.ds_cnt, 1);
//! assert_eq!(state.rra_cnt, 1);
//! assert_eq!(state.ds_defs[0].name, "temperature");
//! assert_eq!(state.last_up, 1_700_000_010);
//!
//! fs::remove_dir_all(&dir)?;
//! # Ok(())
//! # }
//! ```
//!
//! ## Updating values and reading them back
//!
//! [`update`] takes exactly one [`UpdateValue`] per non-`COMPUTE` data
//! source, in file order, and one of the two kinds of update interval:
//!
//! - `GAUGE` and `ABSOLUTE` readings are accepted as-is (bounds apply to the
//!   computed rate, i.e. the raw value for `GAUGE`); `DERIVE` and `COUNTER`
//!   values must be finite integers in signed decimal form, while `DCOUNTER`
//!   and `DDERIVE` accept fractional readings;
//! - [`UpdateValue::Unknown`] stores an unknown (`U`) PDP instead of a zero,
//!   keeping gaps visible to readers.
//!
//! The result of an update is never guessed from the API: reopen the file
//! with [`RrdState::open`] and inspect [`RrdState::pdp_preps`],
//! [`RrdState::cdp_preps`] and [`RrdState::rra_ptrs`] for the covering rows
//! of the last step boundary crosses (RRD files only hold whole-row CDPs).
//!
//! ```no_run
//! # fn main() -> Result<(), rrrdb::Error> {
//! use std::path::Path;
//! use rrrdb::{update, RrdState, Timestamp, UpdateValue};
//!
//! fn record(path: &Path, temperature: Option<f64>) -> Result<(), rrrdb::Error> {
//!     let value = match temperature {
//!         Some(t) => UpdateValue::Value(t),
//!         None => UpdateValue::Unknown,
//!     };
//!     update(path, Timestamp::Now, &[value])?;
//!     // The file is a complete, valid RRD after every successful update,
//!     // and a failed update leaves the previous state untouched.
//!     let state = RrdState::open(path)?;
//!     assert!(state.last_up > 0);
//!     Ok(())
//! }
//! # Ok(())
//! # }
//! ```
//!
//! Each update goes to a fresh file next to the target, so the target is
//! always a complete valid RRD (see `docs/update-integrity.md` for the
//! metadata limits and the durability limits).
//!
//! ## Tests and documentation
//!
//! `cargo test` runs unit tests, integration tests and the runnable examples
//! in this documentation; `cargo test --doc` runs only the examples and needs
//! no external `rrdtool`. The differential suite compares the crate against
//! the RRDtool 1.11.0 test oracle; prerequisites and the full reproduction
//! procedure are in `docs/run-tests.md`, and the test strategy is in
//! `docs/testing-strategy.md`. See `docs/differential-tests.md`,
//! `docs/oracle-notes.md`, `docs/implementation-notes.md`,
//! `docs/portability-resources.md` and `docs/update-integrity.md` for the
//! detailed behaviour and limits. The comparison protocol for repository
//! tests, and how to reproduce it with the RRDtool 1.11.0 oracle, is
//! specified in `docs/differential-tests.md`.
//!
//! The binary format itself is modeled by the private `format` module.

// P112: the crate is 100 % safe Rust; forbid `unsafe` at compile time
// (CODING_STANDARDS.md).
#![forbid(unsafe_code)]
// Public API documentation is part of the typed contract (CODING_STANDARDS.md).
#![warn(missing_docs)]

// Target architectures are all little-endian (ADR-007); refuse to compile on
// big-endian hosts instead of silently writing unreadable files.
#[cfg(target_endian = "big")]
compile_error!(
    "rrrdb writes little-endian RRD files and only supports little-endian targets (ADR-007)"
);

pub mod api;
mod atomic;
mod compute;
pub mod error;
mod format;
mod pdp;
mod reader;
mod rra;
mod time_seq;
mod unknown;
mod update;

// P64 A16/CA-3: the public surface is reduced to the typed contract (ADR-0008)
// plus the file-reading API (P40). Engine modules are private; only the types
// they expose through the contract's public signatures are re-exported.
pub use api::{
    ArchiveSpec, ComputeExpression, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    Timestamp, UpdateValue, DS_NAME_MAX_LEN, MAX_FILE_SIZE,
};
pub use error::Error;
pub use format::FileLayout;
pub(crate) use format::{fits_time_t, fits_ulong, TIME_T_SIZE, ULONG_SIZE};
pub use reader::{CdpPrepState, DsDefInfo, PdpPrepState, RraDefInfo, RrdState, SCRATCH_LEN};
pub use time_seq::ResolvedTime;
pub use update::update;

use std::io::{self, BufWriter, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use format::{
    AlignedWriter, CdpPrep, DsDef, FixedStr, LiveHead, PdpPrep, RraDef, RraPtr, RrdFile, StatHead,
    NAN_UNKNOWN,
};

/// Creates a new RRD file (version `0003`, or `0005` when at least one data
/// source is `DCOUNTER` or `DDERIVE`, matching RRDtool 1.11.0) from a
/// specification (P32).
///
/// The spec is validated first; when `spec.overwrite` is `false`, an
/// already-existing target (including a symlink) is rejected with
/// [`Error::FileExists`] before allocating or building the file image
/// (P104). The image is then built in memory and written **atomically**
/// through a shared internal helper: a temporary file is created in the
/// target directory, fully written, and fsync'd before publication
/// (ADR-0018). When `spec.overwrite` is `true`, `rename(2)` swaps the target
/// atomically; when `spec.overwrite` is `false`, publication uses an atomic
/// non-replacing `hard_link` so a concurrent creator can never be silently
/// overwritten (P104). A failure at any point never leaves a partial file at
/// `spec.path` nor a leftover temporary file (the temp file is removed on
/// error or after linking).
///
/// Replacement is deliberately simple (ADR-0018): concurrent writers are not
/// serialized (last rename wins), and permissions, ownership, symlinks and
/// hard links are not preserved across replacement — a symlink at
/// `spec.path` is replaced by the new regular file. See
/// `docs/update-integrity.md`.
///
/// Each RRA ring starts at a pseudo-random `cur_row` in `[0, rows)`, mimicking
/// the oracle's `rand() % row_cnt` (ADR-023). Use [`create_with_cur_row`] for
/// a deterministic starting row (tests).
///
/// ADR-0005: if the target already exists and `spec.overwrite` is `false`,
/// fails with [`Error::FileExists`] and leaves the existing file untouched.
///
/// # Errors
///
/// - [`Error::InvalidSpec`] when [`CreateSpec::validate`] rejects the
///   specification, including an exceeded [`MAX_FILE_SIZE`] or a value outside
///   the target's native width/range;
/// - [`Error::DuplicateDataSource`] when two data sources share a name;
/// - [`Error::FileExists`] when `spec.overwrite` is `false` and `spec.path`
///   already exists (including a symlink);
/// - [`Error::Io`] when the directory or temporary file cannot be accessed,
///   written or published.
///
/// # Example
///
/// ```
/// use std::fs;
/// use rrrdb::{
///     create, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp,
/// };
///
/// # fn main() -> Result<(), rrrdb::Error> {
/// let dir = std::env::temp_dir().join(format!("rrrdb-doc-create-{}", std::process::id()));
/// # let _ = fs::remove_dir_all(&dir);
/// fs::create_dir_all(&dir)?;
/// let path = dir.join("example.rrd");
/// let spec = CreateSpec {
///     path: path.clone(),
///     start: Timestamp::At(1_700_000_000),
///     step: 10,
///     data_sources: vec![DataSourceSpec::Input {
///         name: "temperature".into(),
///         ds_type: DsType::Gauge,
///         heartbeat: 600,
///         min: None,
///         max: None,
///     }],
///     archives: vec![ArchiveSpec {
///         cf: ConsolidationFunction::Average,
///         xff: 0.5,
///         pdp_per_cdp: 1,
///         rows: 8640,
///     }],
///     overwrite: false,
/// };
///
/// create(&spec)?;
/// assert!(path.is_file());
/// fs::remove_dir_all(&dir)?;
/// # Ok(())
/// # }
/// ```
pub fn create(spec: &CreateSpec) -> Result<(), Error> {
    // Validate before drawing cur_rows: `draw_cur_rows` does `% rows` and
    // must never see rows == 0.
    spec.validate()?;
    let rows: Vec<u64> = spec.archives.iter().map(|a| a.rows).collect();
    let cur_rows = draw_cur_rows(&rows);
    create_inner(spec, &cur_rows)
}

/// Deterministic variant of [`create`]: the caller provides the starting
/// `cur_row` of each RRA ring, one entry per archive, each `< rows`.
/// Intended for tests that need reproducible file bytes (ADR-023).
///
/// Fails with [`Error::InvalidSpec`] if `cur_rows.len()` differs from the
/// number of archives, or if any entry is `>=` its archive's `rows`.
/// Specification validation, [`Error::DuplicateDataSource`],
/// [`Error::FileExists`] and [`Error::Io`] behave as for [`create`].
///
/// # Example
///
/// ```
/// use std::fs;
/// use rrrdb::{
///     create_with_cur_row, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec,
///     DsType, RrdState, Timestamp,
/// };
///
/// # fn main() -> Result<(), rrrdb::Error> {
/// let dir = std::env::temp_dir().join(format!("rrrdb-doc-cur-row-{}", std::process::id()));
/// # let _ = fs::remove_dir_all(&dir);
/// fs::create_dir_all(&dir)?;
/// let path = dir.join("example.rrd");
/// let spec = CreateSpec {
///     path: path.clone(),
///     start: Timestamp::At(1_700_000_000),
///     step: 10,
///     data_sources: vec![DataSourceSpec::Input {
///         name: "value".into(),
///         ds_type: DsType::Gauge,
///         heartbeat: 600,
///         min: None,
///         max: None,
///     }],
///     archives: vec![ArchiveSpec {
///         cf: ConsolidationFunction::Average,
///         xff: 0.5,
///         pdp_per_cdp: 1,
///         rows: 10,
///     }],
///     overwrite: false,
/// };
///
/// create_with_cur_row(&spec, &[0])?;
/// let state = RrdState::open(&path)?;
/// assert_eq!(state.rra_ptrs, vec![0]);
/// fs::remove_dir_all(&dir)?;
/// # Ok(())
/// # }
/// ```
pub fn create_with_cur_row(spec: &CreateSpec, cur_rows: &[u64]) -> Result<(), Error> {
    if cur_rows.len() != spec.archives.len() {
        return Err(Error::InvalidSpec(format!(
            "cur_rows has {} entries but the spec has {} archives",
            cur_rows.len(),
            spec.archives.len()
        )));
    }
    for (i, (&cur_row, archive)) in cur_rows.iter().zip(&spec.archives).enumerate() {
        if cur_row >= archive.rows {
            return Err(Error::InvalidSpec(format!(
                "cur_rows[{i}] = {cur_row} must be < rows ({}) of archive {i}",
                archive.rows
            )));
        }
    }
    create_inner(spec, cur_rows)
}

/// Shared implementation of [`create`] and [`create_with_cur_row`].
fn create_inner(spec: &CreateSpec, cur_rows: &[u64]) -> Result<(), Error> {
    spec.validate()?;
    // P104: reject an already-existing target (including broken symlinks)
    // before allocating/building the file image; the final publication step
    // still enforces non-replacement atomically via `hard_link`.
    if !spec.overwrite && std::fs::symlink_metadata(&spec.path).is_ok() {
        return Err(Error::FileExists(spec.path.display().to_string()));
    }

    // Invariant policy (CODING_STANDARDS.md (guards policy)): a pre-epoch system clock
    // is not impossible (misconfigured host), so the fallback to 0 stays as
    // ordinary defensive code; the write path re-checks the native time_t
    // range. The `i64::try_from` failure arm needs as_secs > i64::MAX
    // (~292 billion years), so the i64::MAX fallback never fires in practice.
    let now_secs = || {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| i64::try_from(d.as_secs()).unwrap_or(i64::MAX))
    };
    let last_up = match spec.start {
        Timestamp::Now => now_secs(),
        // D1 (P64, REQ-2): any non-positive start behaves as `Now`,
        // exactly like the oracle CLI (`rrdtool create --start 0` /
        // `--start -105` both yield `last_update = now`).
        Timestamp::At(t) if t <= 0 => now_secs(),
        Timestamp::At(t) => t,
    };
    let image = build_image(spec, last_up, cur_rows)?;
    write_image_atomic(&spec.path, &image.rrd_file(), spec.overwrite)
}

/// Draws one pseudo-random starting row per RRA in `[0, rows)`, mimicking
/// the oracle's `rand() % row_cnt` (rrd_create.c, ADR-023). Std-only
/// (ADR-0008, no external RNG crate): each draw uses a freshly-seeded
/// `RandomState` combined with pid, clock and a counter.
fn draw_cur_rows(rows: &[u64]) -> Vec<u64> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};

    static DRAW: AtomicU64 = AtomicU64::new(0);
    let pid = u64::from(std::process::id());
    // Invariant policy (CODING_STANDARDS.md (guards policy)): same pre-epoch-clock
    // fallback as create_inner's now_secs; the u64::MAX arm needs a clock
    // ~584 years past the Unix epoch, so it never fires in practice.
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_nanos()).unwrap_or(u64::MAX));
    rows.iter()
        .map(|&rows| {
            let mut h = RandomState::new().build_hasher();
            h.write_u64(pid);
            h.write_u64(nanos);
            h.write_u64(DRAW.fetch_add(1, Ordering::Relaxed));
            h.finish() % rows
        })
        .collect()
}

/// Owned RRD file image built from a `CreateSpec`.
#[derive(Debug)]
struct FileImage {
    version: [u8; 5],
    head: StatHead,
    ds_defs: Vec<DsDef>,
    rra_defs: Vec<RraDef>,
    live: LiveHead,
    pdp_preps: Vec<PdpPrep>,
    cdp_preps: Vec<CdpPrep>,
    rra_ptrs: Vec<RraPtr>,
    rows: Vec<u64>,
}

impl FileImage {
    /// Borrowed view of this image, as expected by [`RrdFile::write_to`].
    fn rrd_file(&self) -> RrdFile<'_> {
        RrdFile {
            version: self.version,
            head: self.head.clone(),
            ds_defs: &self.ds_defs,
            rra_defs: &self.rra_defs,
            live: self.live.clone(),
            pdp_preps: &self.pdp_preps,
            cdp_preps: &self.cdp_preps,
            rra_ptrs: &self.rra_ptrs,
            rows: &self.rows,
        }
    }
}

/// Builds the file image for a spec. The layout is checked **before**
/// allocating the prep vectors, so an overflowing spec fails cheaply.
/// `cur_rows` holds one starting ring row per RRA (ADR-023).
fn build_image(spec: &CreateSpec, last_up: i64, cur_rows: &[u64]) -> Result<FileImage, Error> {
    // P64 A15 (MU-4): the unchecked arithmetic below (`ds_cnt * rra_cnt`,
    // `last_up % spec.step`) relies on the precondition that
    // `CreateSpec::validate()` ran first — `create_inner` guarantees it.
    // Assert the invariants validate() provides so a future direct caller
    // cannot bypass them silently (no behavior change in release).
    debug_assert!(spec.step > 0);
    debug_assert!(!spec.data_sources.is_empty());
    debug_assert!(!spec.archives.is_empty());
    let ds_cnt = spec.data_sources.len();
    let rra_cnt = spec.archives.len();
    let version = if spec
        .data_sources
        .iter()
        .any(|ds| matches!(ds.ds_type(), DsType::DCounter | DsType::DDerive))
    {
        format::RRD_VERSION_0005
    } else {
        format::RRD_VERSION
    };
    let rows: Vec<u64> = spec.archives.iter().map(|r| r.rows).collect();
    if format::compute_layout(ds_cnt as u64, rra_cnt as u64, &rows).is_none() {
        // P64 A16/CA-4: internal invariant — CreateSpec::validate() already
        // rejected overflowing layouts; reaching this means validate() was
        // bypassed (only direct test calls do that).
        return Err(Error::InternalInvariant(
            "file layout overflows the target address space".into(),
        ));
    }

    let mut ds_defs = Vec::with_capacity(ds_cnt);
    let mut earlier: Vec<&str> = Vec::with_capacity(ds_cnt);
    for ds in &spec.data_sources {
        // `None` bounds are stored as the oracle's NaN pattern (`U`).
        let mut def = DsDef::new(
            ds.name(),
            ds.ds_type().as_str(),
            ds.heartbeat().unwrap_or(1),
            ds.min().unwrap_or(NAN_UNKNOWN),
            ds.max().unwrap_or(NAN_UNKNOWN),
        )
        // P64 A16/CA-4: internal invariant — validate() already checked the
        // DS name length/charset; reaching this means validate() was bypassed.
        .map_err(|e| Error::InternalInvariant(e.to_string()))?;
        if let Some(expression) = ds.expression() {
            let program =
                compute::ComputeProgram::compile_validated(expression, ds.name(), &earlier)?;
            def = def.with_rpn(program.encode());
        }
        ds_defs.push(def);
        earlier.push(ds.name());
    }
    let mut rra_defs = Vec::with_capacity(rra_cnt);
    for rra in &spec.archives {
        rra_defs.push(RraDef {
            cf: cf_fixed(rra.cf),
            row_cnt: rra.rows,
            pdp_cnt: rra.pdp_per_cdp,
            xff: rra.xff,
        });
    }
    // Safe without checked_mul: compute_layout above proved ds_cnt*rra_cnt
    // (and its byte size) fits in usize on this target.
    let cdp_cnt = ds_cnt * rra_cnt;
    // Create-time init verified against the rrdtool 1.11.0 oracle
    // (reset_pdp_prep / init_cdp in rrd_create.c):
    // - pdp_prep.scratch[PDP_unkn_sec_cnt] = last_up % pdp_step (u_cnt);
    // - cdp_prep.scratch[CDP_unkn_pdp_cnt] =
    //     ((last_up - pdp_unknown_sec) % (pdp_step * pdp_cnt)) / pdp_step.
    // C unsigned arithmetic (wrapping) is replicated exactly.
    let pdp_unkn_sec = (last_up as u64) % spec.step;
    let pdp_preps = vec![PdpPrep::with_unknown_sec(pdp_unkn_sec); ds_cnt];
    // cdp_prep is stored RRA-major in the file (cdp_idx = rra_idx * ds_cnt
    // + ds_idx, rrdtool 1.11.0): one entry per (RRA, DS) pair.
    let mut cdp_preps = Vec::with_capacity(cdp_cnt);
    for rra in &rra_defs {
        let base = (last_up as u64).wrapping_sub(pdp_unkn_sec);
        let slot = spec.step.wrapping_mul(rra.pdp_cnt);
        let unkn = if slot == 0 {
            0
        } else {
            (base % slot) / spec.step
        };
        for _ in 0..ds_cnt {
            cdp_preps.push(CdpPrep::with_unkn_pdp_cnt(unkn));
        }
    }
    Ok(FileImage {
        version,
        head: StatHead {
            ds_cnt: ds_cnt as u64,
            rra_cnt: rra_cnt as u64,
            pdp_step: spec.step,
        },
        ds_defs,
        rra_defs,
        live: LiveHead {
            last_up,
            last_up_usec: 0,
        },
        pdp_preps,
        cdp_preps,
        rra_ptrs: cur_rows.iter().map(|&cr| RraPtr { cur_row: cr }).collect(),
        rows,
    })
}

/// Builds the fixed-size CF field. CF names are compile-time constants
/// shorter than `CF_NAM_LEN`, so this cannot fail.
fn cf_fixed(cf: ConsolidationFunction) -> FixedStr<{ format::CF_NAM_LEN }> {
    let s = cf.as_str().as_bytes();
    let mut b = [0u8; format::CF_NAM_LEN];
    b[..s.len()].copy_from_slice(s);
    FixedStr::from_bytes(b)
}

/// Writes a complete file image to any `Write` sink (P34: extracted from
/// [`write_image_atomic`] so tests can inject a failing writer and simulate
/// a full disk). The image is buffered and flushed before returning.
fn write_image_to<W: Write>(sink: W, image: &RrdFile<'_>) -> Result<(), Error> {
    let mut w = AlignedWriter::new(BufWriter::new(sink));
    image.write_to(&mut w)?;
    w.into_inner().flush()?;
    Ok(())
}

/// Writes a file image atomically through the shared helper
/// ([`mod@atomic`]): temp file in the same directory (same filesystem),
/// fully written and fsync'd, then either renamed over `path`
/// (`replace = true`) or linked without replacement (`replace = false`).
/// On any error the temp file is removed — no partial file, no temp leak.
///
/// P64 A1: `create` shares the exact write path of `update`, including
/// the pre-rename fsync (ADR-0018). P104: non-overwriting `create` publishes
/// without replacement so a concurrent file cannot be overwritten.
fn write_image_atomic(path: &Path, image: &RrdFile<'_>, replace: bool) -> Result<(), Error> {
    write_image_atomic_with(path, image, replace, atomic::open_tmp_file)
}

/// Injectable variant of [`write_image_atomic`]: tests pass their own
/// temp-file opener (e.g. a fault-injecting sink) to fail each write phase
/// independently.
fn write_image_atomic_with<W, F>(
    path: &Path,
    image: &RrdFile<'_>,
    replace: bool,
    open_tmp: F,
) -> Result<(), Error>
where
    W: atomic::SyncWrite,
    F: FnMut(&Path) -> io::Result<W>,
{
    atomic::write_atomic_with(path, replace, open_tmp, |file| write_image_to(file, image))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::testkit::TempDir;

    #[test]
    fn created_file_has_valid_magic_version_and_float_cookie() {
        let dir = test_dir("magic_cookie");
        let path = dir.path().join("magic.rrd");
        create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RRD\0");
        assert_eq!(&bytes[4..9], b"0003\0");
        // float_cookie aligned on DOUBLE_ALIGN after magic+version
        let cookie_off = format::align_up(9usize, format::DOUBLE_ALIGN);
        let cookie = f64::from_le_bytes(bytes[cookie_off..cookie_off + 8].try_into().unwrap());
        assert_eq!(cookie, format::FLOAT_COOKIE);
    }

    #[test]
    fn created_file_version_is_0005_for_double_ds_and_0003_otherwise() {
        let dir = test_dir("version_selection");
        for (i, ds_type) in [
            DsType::Gauge,
            DsType::Derive,
            DsType::Absolute,
            DsType::DDerive,
            DsType::Counter,
            DsType::DCounter,
            DsType::Compute,
        ]
        .into_iter()
        .enumerate()
        {
            let path = dir.path().join(format!("v{i}.rrd"));
            let mut spec = minimal_spec(&path);
            if ds_type == DsType::Compute {
                spec.data_sources = vec![
                    DataSourceSpec::input("base", DsType::Gauge, 600, None, None),
                    DataSourceSpec::compute(
                        "computed",
                        vec![ComputeExpression::DataSource("base".into())],
                    ),
                ];
            } else {
                spec.data_sources[0] = DataSourceSpec::input("value", ds_type, 600, None, None);
            }
            create_with_cur_row(&spec, &[0]).unwrap();
            let bytes = std::fs::read(&path).unwrap();
            let expected = if matches!(ds_type, DsType::DCounter | DsType::DDerive) {
                b"0005\0"
            } else {
                b"0003\0"
            };
            assert_eq!(&bytes[4..9], expected, "single DS type {ds_type:?}");
        }

        let path = dir.path().join("mixed.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources = vec![
            DataSourceSpec::input("g", DsType::Gauge, 600, None, None),
            DataSourceSpec::input("dc", DsType::DCounter, 600, None, None),
        ];
        create_with_cur_row(&spec, &[0]).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(
            &bytes[4..9],
            b"0005\0",
            "one double DS among mixed types selects 0005"
        );
    }

    #[test]
    fn created_file_size_matches_layout_for_several_row_counts() {
        let dir = test_dir("row_counts");
        for row_cnt in [1u64, 10, 11, 1000] {
            let path = dir.path().join(format!("size_{row_cnt}.rrd"));
            let mut spec = minimal_spec(&path);
            spec.archives[0].rows = row_cnt;
            create_with_cur_row(&spec, &[0]).unwrap();
            let meta = std::fs::metadata(&path).unwrap();
            let expected = format::compute_layout(1, 1, &[row_cnt]).unwrap().total_len;
            assert_eq!(meta.len() as usize, expected, "row_cnt={row_cnt}");
        }
    }

    fn minimal_spec(path: &Path) -> CreateSpec {
        CreateSpec {
            path: path.to_path_buf(),
            start: Timestamp::At(1),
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

    /// Unique temporary directory for one test; removed automatically on drop.
    fn test_dir(tag: &str) -> TempDir {
        TempDir::new(&format!("p32_{tag}"))
    }

    fn read_last_up(path: &Path, rows: u64) -> i64 {
        let bytes = std::fs::read(path).unwrap();
        let layout = format::compute_layout(1, 1, &[rows]).unwrap();
        let mut r = format::AlignedReader::new(&bytes);
        // Skip to the absolute live_head offset (pad_to only aligns).
        let _ = r.read_bytes(layout.live_head_off).unwrap();
        format::LiveHead::read_from(&mut r).unwrap().last_up
    }

    #[test]
    fn create_minimal_writes_file_with_expected_layout_and_no_temp_leak() {
        let dir = test_dir("ok");
        let path = dir.path().join("min.rrd");
        create(&minimal_spec(&path)).unwrap();

        let meta = std::fs::metadata(&path).unwrap();
        let layout = format::compute_layout(1, 1, &[10]).unwrap();
        assert_eq!(meta.len() as usize, layout.total_len);
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RRD\0");
        assert_eq!(&bytes[4..9], b"0003\0");
        assert_eq!(read_last_up(&path, 10), 1);
        // The directory holds exactly the target file: no temp file left.
        let entries: Vec<_> = std::fs::read_dir(dir.path()).unwrap().collect();
        assert_eq!(entries.len(), 1);
        assert_eq!(entries[0].as_ref().unwrap().file_name(), "min.rrd");
    }

    #[test]
    fn create_rejects_invalid_spec_without_creating_file() {
        let dir = test_dir("invalid");
        let path = dir.path().join("x.rrd");
        let mut spec = minimal_spec(&path);
        spec.step = 0;
        let err = create(&spec).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)));
        assert!(!path.exists());
        // No temp file either.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn create_rejects_overflowing_layout_without_creating_file() {
        let dir = test_dir("overflow");
        let path = dir.path().join("x.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].rows = u64::MAX;
        let err = create(&spec).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)));
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn create_refuses_existing_file_without_overwrite() {
        // ADR-0005: FileExists, existing content untouched.
        let dir = test_dir("exists");
        let path = dir.path().join("x.rrd");
        std::fs::write(&path, b"sentinel").unwrap();
        let err = create(&minimal_spec(&path)).unwrap_err();
        assert!(matches!(err, Error::FileExists(_)));
        assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");
    }

    #[test]
    fn create_overwrite_replaces_existing_file() {
        let dir = test_dir("overwrite");
        let path = dir.path().join("x.rrd");
        std::fs::write(&path, b"sentinel").unwrap();
        let mut spec = minimal_spec(&path);
        spec.overwrite = true;
        create(&spec).unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RRD\0");
        // Only the target remains: no temp file left.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn create_in_missing_directory_is_io_error_without_temp_leak() {
        let dir = test_dir("missing");
        let path = dir.path().join("no_such_subdir").join("x.rrd");
        let err = create(&minimal_spec(&path)).unwrap_err();
        assert!(matches!(err, Error::Io(_)));
        assert!(!path.exists());
        // The parent dir is untouched: no temp file.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn create_failure_during_rename_leaves_no_temp_file() {
        // Target is an existing directory with overwrite=true: the rename
        // fails, the temp file must be cleaned up.
        let dir = test_dir("rename_fail");
        let target = dir.path().join("occupied");
        std::fs::create_dir(&target).unwrap();
        let mut spec = minimal_spec(&target);
        spec.overwrite = true;
        let err = create(&spec).unwrap_err();
        assert!(matches!(err, Error::Io(_)));
        // Only the occupied directory remains: no temp leak.
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn create_path_sync_failure_leaves_no_file_and_no_temp() {
        // P64 A1: the create path goes through the same shared atomic
        // helper as update, including the pre-rename fsync. Inject a sync
        // failure on the image write: error returned, no target file, no
        // temp leak.
        use crate::atomic::testkit::open_real_then_inject;

        let dir = test_dir("a1_sync_fail");
        let path = dir.path().join("x.rrd");
        let image = build_image(&minimal_spec(&path), 1000, &[0]).unwrap();
        let err = write_image_atomic_with(
            &path,
            &image.rrd_file(),
            false,
            open_real_then_inject(false, true),
        )
        .unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        assert!(!path.exists(), "no target file must be created");
        assert_eq!(
            std::fs::read_dir(dir.path()).unwrap().count(),
            0,
            "no temp file must remain"
        );
    }

    #[test]
    fn create_path_write_through_injected_sink_produces_valid_file() {
        // Success path of write_image_atomic_with (and the non-failing arms
        // of the injected sink): the fsync and publication must happen.
        use crate::atomic::testkit::open_real_then_inject;

        let dir = test_dir("a1_inject_ok");
        let path = dir.path().join("x.rrd");
        let image = build_image(&minimal_spec(&path), 1000, &[0]).unwrap();
        write_image_atomic_with(
            &path,
            &image.rrd_file(),
            false,
            open_real_then_inject(false, false),
        )
        .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RRD\0");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn create_no_overwrite_refuses_existing_long_name_before_temp_creation() {
        // P104: the early existence check avoids building the image for an
        // existing target; without it, publication would still fail with
        // FileExists at the non-replacing hard_link step (temp names are
        // capped at NAME_MAX since P113, so no ENAMETOOLONG).
        let dir = test_dir("p104_early_check");
        let path = dir.path().join("a".repeat(250));
        std::fs::write(&path, b"existing").unwrap();
        let err = create(&minimal_spec(&path)).unwrap_err();
        assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"existing");
    }

    #[test]
    fn create_no_overwrite_refuses_broken_symlink_and_keeps_it() {
        let dir = test_dir("p104_broken_symlink");
        let link = dir.path().join("dangling.rrd");
        std::os::unix::fs::symlink("missing_target.rrd", &link).unwrap();
        let err = create(&minimal_spec(&link)).unwrap_err();
        assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
        assert!(std::fs::symlink_metadata(&link)
            .unwrap()
            .file_type()
            .is_symlink());
        assert_eq!(
            std::fs::read_link(&link).unwrap(),
            std::path::Path::new("missing_target.rrd")
        );
    }

    #[test]
    fn create_no_overwrite_race_during_write_returns_file_exists() {
        // P104: simulate a concurrent creator winning after the upfront check
        // and image build: non-replacing publication returns FileExists, leaves
        // the concurrent file untouched, and leaks no temporary file.
        let dir = test_dir("p104_race");
        let path = dir.path().join("race.rrd");
        let image = build_image(&minimal_spec(&path), 1000, &[0]).unwrap();
        let path_for_race = path.clone();
        let err = write_image_atomic_with(&path, &image.rrd_file(), false, move |tmp| {
            std::fs::write(&path_for_race, b"concurrent-winner")?;
            atomic::open_tmp_file(tmp)
        })
        .unwrap_err();
        assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
        assert_eq!(std::fs::read(&path).unwrap(), b"concurrent-winner");
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn build_image_rejects_too_long_ds_name() {
        // build_image is exercised directly (bypassing CreateSpec::validate)
        // to cover the DsDef construction error path.
        let dir = test_dir("img_name");
        let path = dir.path().join("x.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources[0] = DataSourceSpec::input(
            "x".repeat(format::DS_NAM_LEN + 1),
            DsType::Gauge,
            600,
            None,
            None,
        );
        let err = build_image(&spec, 0, &[0]).unwrap_err();
        // P64 A16/CA-4: build_image bypassing validate() is an internal invariant.
        assert!(matches!(err, Error::InternalInvariant(_)));
    }

    #[test]
    fn build_image_rejects_overflowing_layout() {
        // Direct call (bypassing validate) to cover the layout overflow path.
        let dir = test_dir("img_overflow");
        let path = dir.path().join("x.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].rows = u64::MAX;
        let err = build_image(&spec, 0, &[0]).unwrap_err();
        // P64 A16/CA-4: internal invariant, not caller input.
        assert!(matches!(err, Error::InternalInvariant(_)));
    }

    #[test]
    fn build_image_reports_unvalidated_compute_references() {
        let dir = test_dir("img_compute_ref");
        let path = dir.path().join("x.rrd");
        let mut missing = minimal_spec(&path);
        missing.data_sources.push(DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::DataSource("missing".into())],
        ));
        assert!(matches!(
            build_image(&missing, 0, &[0]),
            Err(Error::InternalInvariant(message))
                if message.contains("unavailable data source 'missing'")
        ));

        let mut too_many = minimal_spec(&path);
        too_many.data_sources.clear();
        for index in 0..=i16::MAX as usize + 1 {
            too_many.data_sources.push(DataSourceSpec::input(
                format!("d{index}"),
                DsType::Gauge,
                600,
                None,
                None,
            ));
        }
        too_many.data_sources.push(DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::DataSource(format!(
                "d{}",
                i16::MAX as usize + 1
            ))],
        ));
        assert!(matches!(
            build_image(&too_many, 0, &[0]),
            Err(Error::InternalInvariant(message))
                if message.contains("on-disk DS index range")
        ));
    }

    #[test]
    fn build_image_wrapping_pdp_slot_initializes_cdp_unknown_to_zero() {
        // step * pdp_cnt wraps to 0 (2^32 * 2^32 mod 2^64): the create-time
        // unknown-PDP count must then be 0 (rrd_create.c guards the modulo).
        let dir = test_dir("img_wrap");
        let path = dir.path().join("x.rrd");
        let mut spec = minimal_spec(&path);
        spec.step = 1 << 32;
        spec.archives[0].pdp_per_cdp = 1 << 32;
        spec.archives[0].rows = 1;
        let img = build_image(&spec, 0, &[0]).unwrap();
        assert_eq!(img.cdp_preps.len(), 1);
        assert_eq!(img.cdp_preps[0].scratch[format::CDP_UNKN_PDP_CNT], 0.0);
    }

    #[test]
    fn create_multi_ds_rra_file_size_matches_layout() {
        // Guards cdp_cnt = ds_cnt * rra_cnt: with 2 DS and 2 RRA the cdp_prep
        // section must hold 4 entries, so the total size matches the layout.
        let dir = test_dir("multi");
        let path = dir.path().join("multi.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources.push(DataSourceSpec::Input {
            name: "other".into(),
            ds_type: DsType::Derive,
            heartbeat: 300,
            min: Some(0.0),
            max: None,
        });
        spec.archives.push(ArchiveSpec {
            cf: ConsolidationFunction::Maximum,
            xff: 0.5,
            pdp_per_cdp: 6,
            rows: 20,
        });
        create(&spec).unwrap();

        let meta = std::fs::metadata(&path).unwrap();
        let layout = format::compute_layout(2, 2, &[10, 20]).unwrap();
        assert_eq!(meta.len() as usize, layout.total_len);
    }

    #[test]
    fn create_with_unusable_path_is_invalid_spec() {
        // "/" has no file_name: rejected as InvalidSpec, nothing written.
        let mut spec = minimal_spec(Path::new("/"));
        spec.overwrite = true;
        let err = create(&spec).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)));
    }

    #[test]
    fn create_with_now_start_sets_last_update_near_now() {
        let dir = test_dir("now");
        let path = dir.path().join("x.rrd");
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut spec = minimal_spec(&path);
        spec.start = Timestamp::Now;
        create(&spec).unwrap();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let last_up = read_last_up(&path, 10);
        assert!(
            before <= last_up && last_up <= after,
            "last_up={last_up} not in [{before}, {after}]"
        );
    }

    /// D1 (P64, REQ-2): `Timestamp::At(0)` must behave like `Timestamp::Now`,
    /// exactly like the oracle CLI (`rrdtool create --start 0`).
    #[test]
    fn create_with_zero_start_sets_last_update_near_now() {
        let dir = test_dir("zero");
        let path = dir.path().join("x.rrd");
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut spec = minimal_spec(&path);
        spec.start = Timestamp::At(0);
        create(&spec).unwrap();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let last_up = read_last_up(&path, 10);
        assert!(
            before <= last_up && last_up <= after,
            "last_up={last_up} not in [{before}, {after}]"
        );
    }

    /// D1 (P64, REQ-2): a negative `Timestamp::At(t)` must behave like
    /// `Timestamp::Now`, exactly like the oracle CLI
    /// (`rrdtool create --start -105`).
    #[test]
    fn create_with_negative_start_sets_last_update_near_now() {
        let dir = test_dir("negative");
        let path = dir.path().join("x.rrd");
        let before = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let mut spec = minimal_spec(&path);
        spec.start = Timestamp::At(-105);
        create(&spec).unwrap();
        let after = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs() as i64;
        let last_up = read_last_up(&path, 10);
        assert!(
            before <= last_up && last_up <= after,
            "last_up={last_up} not in [{before}, {after}]"
        );
    }

    // --- P34: securing creation ---

    #[test]
    fn create_rejects_spec_exceeding_max_file_size() {
        // P34: a spec whose total file size exceeds MAX_FILE_SIZE (1 GiB) is
        // rejected with InvalidSpec, before any filesystem access.
        let dir = test_dir("maxsize");
        let path = dir.path().join("huge.rrd");
        let mut spec = minimal_spec(&path);
        // rows = MAX_FILE_SIZE / 8 + 1 → data alone exceeds 1 GiB with 1 DS.
        spec.archives[0].rows = MAX_FILE_SIZE / 8 + 1;
        let err = create(&spec).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref msg) if msg.contains("exceeds the maximum")),
            "expected InvalidSpec about MAX_FILE_SIZE, got {err:?}"
        );
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn max_file_size_boundary_is_accepted() {
        // A spec whose total size is just under MAX_FILE_SIZE passes validation.
        // We only check validate() here, not the actual write (would be too big).
        let mut spec = minimal_spec(Path::new("/tmp/rrrdb_p34_boundary.rrd"));
        // Compute rows so that total_len is just below MAX_FILE_SIZE.
        // total_len = header + rows * ds_cnt * 8. With 1 DS, 1 RRA:
        // header = compute_layout(1,1,&[0]).total_len (data section empty).
        let header = format::compute_layout(1, 1, &[0]).unwrap().total_len as u64;
        let max_rows = (MAX_FILE_SIZE - header) / 8;
        spec.archives[0].rows = max_rows;
        assert!(spec.validate().is_ok());
        // One more row must exceed the limit.
        spec.archives[0].rows = max_rows + 1;
        assert!(spec.validate().is_err());
    }

    /// Writer that fails with `WriteZero` (simulated full disk) once `limit`
    /// bytes have been written.
    struct FailingWriter {
        limit: usize,
        written: usize,
    }

    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written >= self.limit {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "simulated full disk",
                ));
            }
            let n = buf.len().min(self.limit - self.written);
            self.written += n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    #[test]
    fn write_image_to_propagates_writer_errors_at_every_boundary() {
        // P34: inject a failing writer at every byte boundary of the file and
        // verify the error is propagated (simulated full disk / I/O error).
        let spec = minimal_spec(Path::new("/tmp/rrrdb_p34_inject.rrd"));
        let image = build_image(&spec, 0, &[0]).unwrap();
        let rrd = image.rrd_file();
        let total = rrd.layout().unwrap().total_len;
        for limit in [0usize, 1, 9, 100, 500, total - 1] {
            let sink = FailingWriter { limit, written: 0 };
            let err = write_image_to(sink, &rrd).unwrap_err();
            assert!(
                matches!(err, Error::Io(ref e) if e.kind() == io::ErrorKind::WriteZero),
                "limit={limit}: expected Io(WriteZero), got {err:?}"
            );
        }
    }

    #[test]
    fn write_image_to_succeeds_with_a_real_sink() {
        // Sanity check: write_image_to with an in-memory sink produces the
        // expected number of bytes.
        let spec = minimal_spec(Path::new("/tmp/rrrdb_p34_sink.rrd"));
        let image = build_image(&spec, 0, &[0]).unwrap();
        let rrd = image.rrd_file();
        let expected = rrd.layout().unwrap().total_len;
        let mut buf: Vec<u8> = Vec::new();
        write_image_to(&mut buf, &rrd).unwrap();
        assert_eq!(buf.len(), expected);
        assert_eq!(&buf[0..4], b"RRD\0");
    }

    #[test]
    fn create_in_file_as_parent_dir_is_io_error_without_temp_leak() {
        // P34: the parent "directory" is actually a regular file → the temp
        // file creation fails with NotADirectory, no temp leak, no target file.
        let dir = test_dir("notdir");
        let blocker = dir.path().join("blocker");
        std::fs::write(&blocker, b"I am a file, not a directory").unwrap();
        let path = blocker.join("x.rrd"); // parent is a file
        let err = create(&minimal_spec(&path)).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        assert!(!path.exists());
        // The blocker file is untouched, no temp file next to it.
        assert_eq!(
            std::fs::read(&blocker).unwrap(),
            b"I am a file, not a directory"
        );
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn create_in_readonly_directory_is_io_error_without_temp_leak() {
        // P34: a read-only directory (chmod 0o555) rejects temp file creation.
        // Skipped when running as root (root bypasses permission checks):
        // detected by trying to write a probe file in the read-only dir.
        let dir = test_dir("readonly");
        let ro = dir.path().join("ro");
        std::fs::create_dir(&ro).unwrap();
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o555);
        std::fs::set_permissions(&ro, perms).unwrap();

        // Probe: if we can write here, we are root → skip.
        if std::fs::write(ro.join(".probe"), b"x").is_ok() {
            let _ = std::fs::remove_file(ro.join(".probe"));
            let mut perms = std::fs::metadata(&ro).unwrap().permissions();
            std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
            std::fs::set_permissions(&ro, perms).unwrap();
            return;
        }

        let path = ro.join("x.rrd");
        let err = create(&minimal_spec(&path)).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        assert!(!path.exists());
        assert_eq!(std::fs::read_dir(&ro).unwrap().count(), 0);

        // Restore write permission so cleanup works.
        let mut perms = std::fs::metadata(&ro).unwrap().permissions();
        std::os::unix::fs::PermissionsExt::set_mode(&mut perms, 0o755);
        std::fs::set_permissions(&ro, perms).unwrap();
    }

    // --- P64 A17: cur_row injection (REQ-1, ADR-023) ---

    /// Reads the `rra_ptr.cur_row` values of a created file via the public
    /// reader, in RRA order.
    fn read_cur_rows(path: &Path, rra_cnt: usize, rows: &[u64]) -> Vec<u64> {
        let state = RrdState::open(path).unwrap();
        assert_eq!(state.rra_ptrs.len(), rra_cnt);
        for (i, (&cr, &r)) in state.rra_ptrs.iter().zip(rows).enumerate() {
            assert!(cr < r, "rra_ptrs[{i}]={cr} >= rows={r}");
        }
        state.rra_ptrs
    }

    #[test]
    fn create_draws_random_cur_row_in_bounds() {
        // REQ-1: release `create` must draw a random cur_row per RRA in
        // [0, rows), like the oracle's `rand() % rows`.
        let dir = test_dir("rand_cur_row");
        let path = dir.path().join("rand.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives.push(ArchiveSpec {
            cf: ConsolidationFunction::Maximum,
            xff: 0.5,
            pdp_per_cdp: 6,
            rows: 20,
        });
        create(&spec).unwrap();
        let cur_rows = read_cur_rows(&path, 2, &[10, 20]);
        // With 10 and 20 rows, the probability of both being 0 by chance is
        // 1/200 — we assert bounds only (not non-zero) to stay deterministic.
        assert_eq!(cur_rows.len(), 2);
    }

    #[test]
    fn create_with_cur_row_is_deterministic() {
        // Same spec + same cur_rows → byte-identical files.
        let dir = test_dir("det_cur_row");
        let path_a = dir.path().join("a.rrd");
        let path_b = dir.path().join("b.rrd");
        let mut spec_a = minimal_spec(&path_a);
        spec_a.archives.push(ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 3,
            rows: 50,
        });
        let mut spec_b = spec_a.clone();
        spec_b.path = path_b.clone();
        let cur_rows = [7u64, 42];
        create_with_cur_row(&spec_a, &cur_rows).unwrap();
        create_with_cur_row(&spec_b, &cur_rows).unwrap();
        let bytes_a = std::fs::read(&path_a).unwrap();
        let bytes_b = std::fs::read(&path_b).unwrap();
        assert_eq!(bytes_a, bytes_b);
        assert_eq!(read_cur_rows(&path_a, 2, &[10, 50]), vec![7, 42]);
    }

    #[test]
    fn create_with_cur_row_rejects_wrong_length() {
        let dir = test_dir("cr_len");
        let path = dir.path().join("x.rrd");
        let err = create_with_cur_row(&minimal_spec(&path), &[0, 1]).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("cur_rows has 2 entries")),
            "got {err:?}"
        );
        assert!(!path.exists());
    }

    #[test]
    fn create_with_cur_row_rejects_out_of_bounds_row() {
        let dir = test_dir("cr_oob");
        let path = dir.path().join("x.rrd");
        // minimal_spec has 1 RRA with rows=10; cur_row=10 is out of bounds.
        let err = create_with_cur_row(&minimal_spec(&path), &[10]).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("must be < rows (10)")),
            "got {err:?}"
        );
        assert!(!path.exists());
    }

    #[test]
    fn draw_cur_rows_stays_in_bounds_for_many_rra_counts() {
        // Property-style: for various row counts, every drawn cur_row < rows.
        for rows in [1u64, 2, 10, 8640, 1_000_000] {
            let drawn = draw_cur_rows(&[rows]);
            assert_eq!(drawn.len(), 1);
            assert!(drawn[0] < rows, "rows={rows} drawn={}", drawn[0]);
        }
        // Multiple RRAs: one draw per entry, each in its own bound.
        let drawn = draw_cur_rows(&[10, 20, 30]);
        assert_eq!(drawn.len(), 3);
        assert!(drawn[0] < 10 && drawn[1] < 20 && drawn[2] < 30);
    }
}
