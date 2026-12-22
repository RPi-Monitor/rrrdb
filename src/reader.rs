//! Reading and validating an existing RRD file (P40).
//!
//! [`RrdState::open`] loads a file from disk and [`RrdState::from_bytes`]
//! parses an in-memory image. Both accept version `0003` and foreign version
//! `0005` files (RRDtool's `DCOUNTER`/`DDERIVE` header; the layout is
//! identical) and fully validate the structure — magic, version,
//! `float_cookie`, section counts, every header structure, DS names
//! (same rules as `create`), `last_up_usec` range, ring buffer indices and
//! the exact input length against the computed layout — and reject anything
//! inconsistent with [`Error::CorruptFile`] (read failures surface as
//! [`Error::Io`]).

use std::collections::HashSet;
use std::io::Read;
use std::path::Path;

use crate::api::{
    ds_name_error, ComputeExpression, ConsolidationFunction, DataSourceSpec, DsType, Timestamp,
    MAX_FILE_SIZE,
};
use crate::error::Error;
use crate::format::{
    self, AlignedReader, CdpPrep, DsDef, FileLayout, LiveHead, PdpPrep, RraDef, RraPtr, StatHead,
};
use crate::time_seq::{resolve_update_time, ResolvedTime};

/// Number of doubles in a `scratch[10]` / `par[10]` array of the RRD format.
pub const SCRATCH_LEN: usize = format::PAR_COUNT;

/// Microseconds in one second: upper bound (exclusive) of `last_up_usec`.
const USEC_PER_SECOND: u64 = 1_000_000;

/// One data source definition read from an RRD file.
#[derive(Debug, Clone, PartialEq)]
pub struct DsDefInfo {
    /// DS name (`ds_nam[20]`), validated like `create`: 1..=19 bytes from
    /// `[A-Za-z0-9_-]`.
    pub name: String,
    /// DS type as stored in the file (`dst[20]`).
    pub ds_type: DsType,
    /// Heartbeat in seconds.
    pub heartbeat: u64,
    /// Lower bound (`None` = unknown `U`, stored as NaN in the file).
    pub min: Option<f64>,
    /// Upper bound (`None` = unknown `U`, stored as NaN in the file).
    pub max: Option<f64>,
    /// Validated RPN expression for a `COMPUTE` data source.
    pub expression: Option<Vec<ComputeExpression>>,
}

/// One round robin archive definition read from an RRD file.
#[derive(Debug, Clone, PartialEq)]
pub struct RraDefInfo {
    /// Consolidation function.
    pub cf: ConsolidationFunction,
    /// Number of rows in the ring buffer.
    pub row_cnt: u64,
    /// Number of PDPs consolidated into one CDP (`steps`).
    pub pdp_cnt: u64,
    /// Fraction of unknown PDPs allowed in a consolidated point (`xff`).
    pub xff: f64,
}

/// Per-DS preparation state (`pdp_prep`) read from an RRD file.
#[derive(Debug, Clone, PartialEq)]
pub struct PdpPrepState {
    /// Last raw value as a string (`last_ds[30]`).
    pub last_ds: String,
    /// Scratch values (`scratch[10]`): index 0 = unknown seconds, index 1 = value.
    pub scratch: [f64; SCRATCH_LEN],
}

/// Per-(DS, RRA) consolidation preparation state (`cdp_prep`) read from an RRD file.
#[derive(Debug, Clone, PartialEq)]
pub struct CdpPrepState {
    /// Scratch values (`scratch[10]`): index 0 = value.
    pub scratch: [f64; SCRATCH_LEN],
}

/// Validated state of an RRD file: everything a future `update` needs (P40).
#[derive(Debug, Clone)]
pub struct RrdState {
    /// Number of data sources (`ds_cnt`).
    pub ds_cnt: u64,
    /// Number of round robin archives (`rra_cnt`).
    pub rra_cnt: u64,
    /// Base step in seconds (`pdp_step`).
    pub pdp_step: u64,
    /// Timestamp of the last update, in seconds (`last_up`).
    pub last_up: i64,
    /// Microsecond part of the last update (`last_up_usec`), in
    /// `0..USEC_PER_SECOND`.
    pub last_up_usec: u64,
    /// Data source definitions, in file order.
    pub ds_defs: Vec<DsDefInfo>,
    /// Archive definitions, in file order.
    pub rra_defs: Vec<RraDefInfo>,
    /// Per-DS preparation state, in DS order.
    pub pdp_preps: Vec<PdpPrepState>,
    /// Per-(RRA, DS) consolidation state, **RRA-major** file order
    /// (`cdp_idx = rra_idx * ds_cnt + ds_idx`, rrdtool 1.11.0).
    pub cdp_preps: Vec<CdpPrepState>,
    /// Current row of each archive ring buffer (`rra_ptr.cur_row`), in RRA order.
    pub rra_ptrs: Vec<u64>,
    /// Layout (section offsets and total size) of the validated file.
    pub layout: FileLayout,
}

/// Maps a format decoding error to a public [`Error::CorruptFile`].
fn format_corrupt(e: format::FormatError) -> Error {
    Error::CorruptFile(e.to_string())
}

/// Builds a [`Error::CorruptFile`] with the given message.
fn corrupt(msg: impl Into<String>) -> Error {
    Error::CorruptFile(msg.into())
}

/// Reads a whole file, bounded to [`MAX_FILE_SIZE`] bytes (P101).
///
/// The metadata size is checked before any byte is read and the read
/// itself is capped at `MAX_FILE_SIZE + 1` bytes, so a file that grows
/// after the check is still rejected after reading at most one byte past
/// the limit. Non-regular files (directories, devices, FIFOs) are
/// rejected from the metadata, without opening them — opening a FIFO
/// for reading would block. A file over the limit is
/// [`Error::CorruptFile`]: `create` never produces one (ADR-015).
/// shortcut: a FIFO swapped in after the metadata check could still block
/// `File::open`; upgrade to `O_NONBLOCK` if that race ever matters.
pub(crate) fn read_bounded(path: &Path) -> Result<Vec<u8>, Error> {
    read_bounded_with_limit(path, MAX_FILE_SIZE)
}

fn read_bounded_with_limit(path: &Path, limit: u64) -> Result<Vec<u8>, Error> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(Error::Io(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!("not a regular file: {}", path.display()),
        )));
    }
    if meta.len() > limit {
        return Err(corrupt(format!(
            "file size {} exceeds maximum allowed ({limit} bytes)",
            meta.len()
        )));
    }
    let mut file = std::fs::File::open(path)?;
    read_bounded_from(&mut file, limit, meta.len())
}

/// Reads at most `limit + 1` bytes from `src`; more than `limit` is rejected.
/// `capacity_hint` (the metadata size, already checked against `limit`)
/// pre-sizes the buffer so a large read allocates once instead of growing
/// by doubling — which would transiently hold ~2x the file size (P107).
fn read_bounded_from<R: Read>(
    src: &mut R,
    limit: u64,
    capacity_hint: u64,
) -> Result<Vec<u8>, Error> {
    let mut bytes = Vec::with_capacity(capacity_hint.min(limit) as usize);
    src.take(limit + 1).read_to_end(&mut bytes)?;
    if bytes.len() as u64 > limit {
        return Err(corrupt(format!(
            "file size exceeds maximum allowed ({limit} bytes)"
        )));
    }
    Ok(bytes)
}

/// Converts a raw bound read from the file: NaN means unknown (`U`).
fn opt_bound(v: f64) -> Option<f64> {
    if v.is_nan() {
        None
    } else {
        Some(v)
    }
}

impl RrdState {
    /// Reads and validates an RRD file from disk.
    ///
    /// Returns [`Error::Io`] when the file cannot be read (missing file,
    /// non-regular path such as a directory or a FIFO) and
    /// [`Error::CorruptFile`] when its content is not a valid version-`0003`
    /// or foreign version-`0005` RRD file (ADR-0002, ADR-0005; version `0005`
    /// is RRDtool's `DCOUNTER`/`DDERIVE` header with the identical layout),
    /// including when it exceeds [`MAX_FILE_SIZE`] bytes (P101 — checked
    /// before reading).
    ///
    /// # Example
    ///
    /// ```
    /// use std::fs;
    /// use rrrdb::{
    ///     create, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    ///     RrdState, Timestamp,
    /// };
    ///
    /// # fn main() -> Result<(), rrrdb::Error> {
    /// let dir = std::env::temp_dir().join(format!("rrrdb-doc-open-{}", std::process::id()));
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
    /// create(&spec)?;
    ///
    /// let state = RrdState::open(&path)?;
    /// assert_eq!(state.ds_cnt, 1);
    /// assert_eq!(state.ds_defs[0].ds_type, DsType::Gauge);
    /// assert_eq!(state.rra_defs[0].cf, ConsolidationFunction::Average);
    /// assert_eq!(state.layout.total_len as u64, fs::metadata(&path)?.len());
    /// fs::remove_dir_all(&dir)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn open(path: &Path) -> Result<RrdState, Error> {
        let bytes = read_bounded(path)?;
        Self::from_bytes(&bytes)
    }

    /// Parses and validates an in-memory RRD file image.
    ///
    /// The whole structure is checked: magic/version (`0003` or foreign
    /// `0005`)/`float_cookie`, section counts, every header structure, DS
    /// names (non-empty, at most 19 bytes of `[A-Za-z0-9_-]`, NUL-padded),
    /// `last_up_usec` below one second, ring buffer indices and the exact
    /// input length against the computed layout. Any inconsistency is
    /// rejected with [`Error::CorruptFile`].
    ///
    /// # Example
    ///
    /// ```
    /// use std::fs;
    /// use rrrdb::{
    ///     create, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    ///     RrdState, Timestamp,
    /// };
    ///
    /// # fn main() -> Result<(), rrrdb::Error> {
    /// let dir = std::env::temp_dir().join(format!("rrrdb-doc-bytes-{}", std::process::id()));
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
    /// create(&spec)?;
    ///
    /// let bytes = fs::read(&path)?;
    /// let state = RrdState::from_bytes(&bytes)?;
    /// assert_eq!(state.ds_cnt, 1);
    /// assert_eq!(state.pdp_step, 10);
    /// fs::remove_dir_all(&dir)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn from_bytes(bytes: &[u8]) -> Result<RrdState, Error> {
        let mut r = AlignedReader::new(bytes);
        format::read_magic(&mut r).map_err(format_corrupt)?;
        let head = StatHead::read_from(&mut r).map_err(format_corrupt)?;

        if head.ds_cnt == 0 || head.rra_cnt == 0 {
            return Err(corrupt("stat_head: ds_cnt and rra_cnt must be > 0"));
        }
        if head.pdp_step == 0 {
            return Err(corrupt("stat_head: pdp_step must be > 0"));
        }
        if head.pdp_step > i64::MAX as u64 {
            return Err(corrupt(format!(
                "stat_head: pdp_step {} exceeds i64::MAX",
                head.pdp_step
            )));
        }
        // Each section entry occupies at least ENCODED_LEN bytes, so counts
        // larger than the input can hold are rejected before any allocation.
        // The values were read as native ulongs, so they always fit in usize;
        // unwrap_or(usize::MAX) keeps the check total on any target.
        let ds_cnt = usize::try_from(head.ds_cnt).unwrap_or(usize::MAX);
        let rra_cnt = usize::try_from(head.rra_cnt).unwrap_or(usize::MAX);
        if ds_cnt > bytes.len() / DsDef::ENCODED_LEN || rra_cnt > bytes.len() / RraDef::ENCODED_LEN
        {
            return Err(corrupt("stat_head: section counts exceed the file size"));
        }

        let mut ds_raw = Vec::with_capacity(ds_cnt);
        for _ in 0..ds_cnt {
            ds_raw.push(DsDef::read_from(&mut r).map_err(format_corrupt)?);
        }
        let mut rra_raw = Vec::with_capacity(rra_cnt);
        for _ in 0..rra_cnt {
            rra_raw.push(RraDef::read_from(&mut r).map_err(format_corrupt)?);
        }
        for (i, rra) in rra_raw.iter().enumerate() {
            if rra.row_cnt == 0 || rra.pdp_cnt == 0 {
                return Err(corrupt(format!(
                    "rra_def[{i}]: row_cnt and pdp_cnt must be > 0"
                )));
            }
            if !(0.0..1.0).contains(&rra.xff) {
                return Err(corrupt(format!(
                    "rra_def[{i}]: xff must be in [0, 1), got {}",
                    rra.xff
                )));
            }
        }

        let rows: Vec<u64> = rra_raw.iter().map(|rra| rra.row_cnt).collect();
        let layout = format::compute_layout(head.ds_cnt, head.rra_cnt, &rows)
            .ok_or_else(|| corrupt("file layout overflows the target address space"))?;
        if bytes.len() != layout.total_len {
            return Err(corrupt(format!(
                "file length mismatch: layout expects {} bytes, input has {}",
                layout.total_len,
                bytes.len()
            )));
        }

        let live = LiveHead::read_from(&mut r).map_err(format_corrupt)?;
        if live.last_up_usec >= USEC_PER_SECOND {
            return Err(corrupt(format!(
                "live_head: last_up_usec {} must be < {USEC_PER_SECOND}",
                live.last_up_usec
            )));
        }
        let mut pdp_raw = Vec::with_capacity(ds_cnt);
        for _ in 0..ds_cnt {
            pdp_raw.push(PdpPrep::read_from(&mut r).map_err(format_corrupt)?);
        }
        // compute_layout above already checked that ds_cnt * rra_cnt (and its
        // byte size) fits in usize on this target, so this cannot overflow.
        let cdp_cnt = ds_cnt * rra_cnt;
        let mut cdp_raw = Vec::with_capacity(cdp_cnt);
        for _ in 0..cdp_cnt {
            cdp_raw.push(CdpPrep::read_from(&mut r).map_err(format_corrupt)?);
        }
        let mut ptr_raw = Vec::with_capacity(rra_cnt);
        for _ in 0..rra_cnt {
            ptr_raw.push(RraPtr::read_from(&mut r).map_err(format_corrupt)?);
        }
        for (i, ptr) in ptr_raw.iter().enumerate() {
            if ptr.cur_row >= rra_raw[i].row_cnt {
                return Err(corrupt(format!(
                    "rra_ptr[{i}]: cur_row {} >= row_cnt {}",
                    ptr.cur_row, rra_raw[i].row_cnt
                )));
            }
        }

        // Convert the raw structures to the public types.
        let mut names = HashSet::with_capacity(ds_cnt);
        let mut ds_names: Vec<String> = Vec::with_capacity(ds_cnt);
        let mut ds_defs = Vec::with_capacity(ds_cnt);
        for (i, d) in ds_raw.iter().enumerate() {
            let name_bytes = d.name.as_bytes();
            let name_end = name_bytes
                .iter()
                .position(|&b| b == 0)
                .unwrap_or(name_bytes.len());
            if name_bytes[name_end..].iter().any(|&b| b != 0) {
                return Err(corrupt(format!(
                    "ds_def[{i}]: name has non-zero bytes after NUL"
                )));
            }
            let name = d
                .name
                .as_str()
                .ok_or_else(|| corrupt(format!("ds_def[{i}]: name is not valid UTF-8")))?
                .to_string();
            if let Some(msg) = ds_name_error(&name) {
                return Err(corrupt(format!("ds_def[{i}]: {msg}")));
            }
            if !names.insert(name.clone()) {
                return Err(corrupt(format!(
                    "ds_def[{i}]: duplicate data source name '{name}'"
                )));
            }
            let type_str = d
                .dst
                .as_str()
                .ok_or_else(|| corrupt(format!("ds_def[{i}]: type is not valid UTF-8")))?;
            // DsType::from_str fails only for unrecognized type names;
            // propagate it as-is, never treat an unknown type as GAUGE.
            let ds_type = type_str.parse::<DsType>()?;
            if d.heartbeat == 0 {
                return Err(corrupt(format!("ds_def[{i}]: heartbeat must be > 0")));
            }
            let (min, max) = (opt_bound(d.min), opt_bound(d.max));
            if let (Some(lo), Some(hi)) = (min, max) {
                if lo >= hi {
                    return Err(corrupt(format!(
                        "ds_def[{i}]: min ({lo}) must be < max ({hi})"
                    )));
                }
            }
            let expression = if let Some(nodes) = &d.rpn {
                let mut expression = Vec::new();
                for node in nodes {
                    let value = match node.op {
                        0 => ComputeExpression::Constant(node.value),
                        1 => {
                            let index = usize::try_from(node.value).map_err(|_| {
                                corrupt(format!("ds_def[{i}]: negative COMPUTE DS index"))
                            })?;
                            if index >= i {
                                return Err(corrupt(format!(
                                    "ds_def[{i}]: COMPUTE may reference only earlier data sources"
                                )));
                            }
                            ComputeExpression::DataSource(ds_names[index].clone())
                        }
                        8 => ComputeExpression::Add,
                        10 => ComputeExpression::Subtract,
                        11 => ComputeExpression::Multiply,
                        12 => ComputeExpression::Divide,
                        22 => ComputeExpression::GreaterThan,
                        25 => ComputeExpression::If,
                        31 => ComputeExpression::IsUnknown,
                        other => {
                            return Err(corrupt(format!(
                                "ds_def[{i}]: unsupported COMPUTE RPN opcode {other}"
                            )))
                        }
                    };
                    expression.push(value);
                }
                Some(expression)
            } else {
                None
            };
            if let Some(program) = &expression {
                DataSourceSpec::validate_expression(&name, program).map_err(|e| {
                    corrupt(format!("ds_def[{i}]: invalid COMPUTE expression: {e}"))
                })?;
            }
            ds_names.push(name.clone());
            ds_defs.push(DsDefInfo {
                name,
                ds_type,
                heartbeat: d.heartbeat,
                min,
                max,
                expression,
            });
        }

        let mut rra_defs = Vec::with_capacity(rra_cnt);
        for (i, rra) in rra_raw.iter().enumerate() {
            let cf_str = rra
                .cf
                .as_str()
                .ok_or_else(|| corrupt(format!("rra_def[{i}]: cf is not valid UTF-8")))?;
            let cf = cf_str.parse::<ConsolidationFunction>().map_err(|_| {
                corrupt(format!(
                    "rra_def[{i}]: unknown consolidation function '{cf_str}'"
                ))
            })?;
            rra_defs.push(RraDefInfo {
                cf,
                row_cnt: rra.row_cnt,
                pdp_cnt: rra.pdp_cnt,
                xff: rra.xff,
            });
        }

        let mut pdp_preps = Vec::with_capacity(ds_cnt);
        for (i, p) in pdp_raw.iter().enumerate() {
            let last_ds = p
                .last_ds
                .as_str()
                .ok_or_else(|| corrupt(format!("pdp_prep[{i}]: last_ds is not valid UTF-8")))?
                .to_string();
            pdp_preps.push(PdpPrepState {
                last_ds,
                scratch: p.scratch,
            });
        }
        let cdp_preps = cdp_raw
            .iter()
            .map(|c| CdpPrepState { scratch: c.scratch })
            .collect();

        Ok(RrdState {
            ds_cnt: head.ds_cnt,
            rra_cnt: head.rra_cnt,
            pdp_step: head.pdp_step,
            last_up: live.last_up,
            last_up_usec: live.last_up_usec,
            ds_defs,
            rra_defs,
            pdp_preps,
            cdp_preps,
            rra_ptrs: ptr_raw.iter().map(|p| p.cur_row).collect(),
            layout,
        })
    }

    /// Resolves and validates an update timestamp against this file's
    /// `last_up` and `pdp_step` (P41).
    ///
    /// Returns [`Error::InvalidTimestamp`] when the timestamp is not strictly
    /// after `last_up`, does not fit in a native `time_t`, or the elapsed
    /// time overflows.
    ///
    /// # Example
    ///
    /// ```
    /// use std::fs;
    /// use rrrdb::{
    ///     create, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    ///     RrdState, Timestamp,
    /// };
    ///
    /// # fn main() -> Result<(), rrrdb::Error> {
    /// let dir = std::env::temp_dir().join(format!("rrrdb-doc-time-{}", std::process::id()));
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
    /// create(&spec)?;
    ///
    /// let state = RrdState::open(&path)?;
    /// let resolved = state.resolve_time(Timestamp::At(1_700_000_010))?;
    /// assert_eq!(resolved.at, 1_700_000_010);
    /// assert_eq!(resolved.elapsed, 10);
    /// assert_eq!(resolved.steps_elapsed, 1);
    /// assert!(matches!(
    ///     state.resolve_time(Timestamp::At(1_700_000_000)),
    ///     Err(rrrdb::Error::InvalidTimestamp(_))
    /// ));
    /// fs::remove_dir_all(&dir)?;
    /// # Ok(())
    /// # }
    /// ```
    pub fn resolve_time(&self, ts: Timestamp) -> Result<ResolvedTime, Error> {
        resolve_update_time(self.last_up, self.pdp_step, ts)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::atomic::testkit::TempDir;
    use crate::format::{
        align_up, AlignedWriter, FixedStr, RrdFile, CF_NAM_LEN, DOUBLE_ALIGN, DST_LEN, DS_NAM_LEN,
        LAST_DS_LEN, NAN_UNKNOWN, RRD_MAGIC, RRD_VERSION, ULONG_SIZE,
    };

    struct Parts {
        head: StatHead,
        ds: Vec<DsDef>,
        rras: Vec<RraDef>,
        live: LiveHead,
        pdps: Vec<PdpPrep>,
        cdps: Vec<CdpPrep>,
        ptrs: Vec<RraPtr>,
    }

    fn build_parts(ds_cnt: u64, rra_cnt: u64, rows: &[u64]) -> Parts {
        let head = StatHead {
            ds_cnt,
            rra_cnt,
            pdp_step: 10,
        };
        let ds = (0..ds_cnt)
            .map(|i| DsDef::new(&format!("ds{i}"), "GAUGE", 600, NAN_UNKNOWN, NAN_UNKNOWN).unwrap())
            .collect();
        let rras = (0..rra_cnt)
            .map(|i| RraDef {
                cf: FixedStr::new("AVERAGE").unwrap(),
                row_cnt: rows[i as usize],
                pdp_cnt: i + 1,
                xff: 0.5,
            })
            .collect();
        let live = LiveHead {
            last_up: 1_700_000_000,
            last_up_usec: 42,
        };
        let pdps = (0..ds_cnt).map(|_| PdpPrep::unknown()).collect();
        let cdps = (0..ds_cnt * rra_cnt).map(|_| CdpPrep::unknown()).collect();
        let ptrs = (0..rra_cnt).map(|i| RraPtr { cur_row: i }).collect();
        Parts {
            head,
            ds,
            rras,
            live,
            pdps,
            cdps,
            ptrs,
        }
    }

    fn encode_file(p: &Parts, rows: &[u64]) -> Vec<u8> {
        let file = RrdFile {
            head: p.head.clone(),
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: &p.ptrs,
            rows,
        };
        let mut w = AlignedWriter::new(Vec::new());
        file.write_to(&mut w).unwrap();
        w.into_inner()
    }

    fn valid_1x1() -> (Parts, Vec<u64>, Vec<u8>) {
        let rows = vec![10u64];
        let p = build_parts(1, 1, &rows);
        let buf = encode_file(&p, &rows);
        (p, rows, buf)
    }

    /// Absolute offset of `ds_cnt` inside `stat_head`.
    fn stat_head_off() -> usize {
        align_up(RRD_MAGIC.len() + RRD_VERSION.len(), DOUBLE_ALIGN) + format::DOUBLE_SIZE
    }

    /// Writes `v` as a native ulong at absolute offset `off` in `buf`.
    fn poke_ulong(buf: &mut [u8], off: usize, v: u64) {
        buf[off..off + ULONG_SIZE].copy_from_slice(&v.to_le_bytes()[..ULONG_SIZE]);
    }

    #[test]
    fn from_bytes_accepts_a_valid_file_and_exposes_every_field() {
        let (p, rows, buf) = valid_1x1();
        let st = RrdState::from_bytes(&buf).unwrap();
        assert_eq!(st.ds_cnt, 1);
        assert_eq!(st.rra_cnt, 1);
        assert_eq!(st.pdp_step, 10);
        assert_eq!(st.last_up, 1_700_000_000);
        assert_eq!(st.last_up_usec, 42);
        assert_eq!(st.ds_defs.len(), 1);
        assert_eq!(st.ds_defs[0].name, "ds0");
        assert_eq!(st.ds_defs[0].ds_type, DsType::Gauge);
        assert_eq!(st.ds_defs[0].heartbeat, 600);
        assert_eq!(st.ds_defs[0].min, None);
        assert_eq!(st.ds_defs[0].max, None);
        assert_eq!(st.rra_defs.len(), 1);
        assert_eq!(st.rra_defs[0].cf, ConsolidationFunction::Average);
        assert_eq!(st.rra_defs[0].row_cnt, 10);
        assert_eq!(st.rra_defs[0].pdp_cnt, 1);
        assert_eq!(st.rra_defs[0].xff, 0.5);
        assert_eq!(st.rra_ptrs, vec![0]);
        assert_eq!(st.pdp_preps.len(), 1);
        assert_eq!(st.pdp_preps[0].last_ds, "U");
        assert_eq!(st.pdp_preps[0].scratch[0], 0.0);
        assert!(st.pdp_preps[0].scratch[1].is_nan());
        assert_eq!(st.cdp_preps.len(), 1);
        assert!(st.cdp_preps[0].scratch[0].is_nan());
        let layout = format::compute_layout(1, 1, &rows).unwrap();
        assert_eq!(st.layout, layout);
        assert_eq!(buf.len(), layout.total_len);
        // Silence unused warning for p (kept for symmetry with other tests).
        let _ = &p;
    }

    #[test]
    fn from_bytes_accepts_a_multi_ds_rra_file_with_bounds() {
        let rows = vec![10u64, 20, 30];
        let mut p = build_parts(2, 3, &rows);
        // Give the first DS known bounds and a DERIVE type.
        p.ds[0] = DsDef::new("cpu", "DERIVE", 300, 0.0, 100.0).unwrap();
        let buf = encode_file(&p, &rows);
        let st = RrdState::from_bytes(&buf).unwrap();
        assert_eq!(st.ds_cnt, 2);
        assert_eq!(st.rra_cnt, 3);
        assert_eq!(st.ds_defs[0].name, "cpu");
        assert_eq!(st.ds_defs[0].ds_type, DsType::Derive);
        assert_eq!(st.ds_defs[0].min, Some(0.0));
        assert_eq!(st.ds_defs[0].max, Some(100.0));
        assert_eq!(st.ds_defs[1].name, "ds1");
        assert_eq!(st.rra_defs[2].pdp_cnt, 3);
        assert_eq!(st.rra_ptrs, vec![0, 1, 2]);
        assert_eq!(st.pdp_preps.len(), 2);
        assert_eq!(st.cdp_preps.len(), 6);
        assert_eq!(st.layout.total_len, buf.len());
    }

    #[test]
    fn from_bytes_rejects_bad_magic() {
        let (_p, _rows, mut buf) = valid_1x1();
        buf[0..4].copy_from_slice(b"XXX\0");
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    }

    #[test]
    fn from_bytes_rejects_bad_version() {
        let (_p, _rows, mut buf) = valid_1x1();
        buf[4..9].copy_from_slice(b"0004\0");
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    }

    #[test]
    fn from_bytes_rejects_bad_float_cookie() {
        let (_p, _rows, mut buf) = valid_1x1();
        let off = align_up(RRD_MAGIC.len() + RRD_VERSION.len(), DOUBLE_ALIGN);
        buf[off..off + 8].copy_from_slice(&1.0f64.to_le_bytes());
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    }

    #[test]
    fn from_bytes_rejects_truncation_at_every_length() {
        let (_p, _rows, buf) = valid_1x1();
        for len in 0..buf.len() {
            assert!(
                RrdState::from_bytes(&buf[..len]).is_err(),
                "len={len} must be rejected"
            );
        }
        assert!(RrdState::from_bytes(&buf).is_ok());
    }

    #[test]
    fn from_bytes_rejects_trailing_bytes() {
        let (_p, _rows, mut buf) = valid_1x1();
        buf.push(0);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("length mismatch")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_zero_ds_cnt() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.head.ds_cnt = 0;
        p.ds.clear();
        p.pdps.clear();
        p.cdps.clear();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("ds_cnt")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_zero_rra_cnt() {
        let rows: Vec<u64> = vec![];
        let mut p = build_parts(1, 0, &rows);
        p.rras.clear();
        p.cdps.clear();
        p.ptrs.clear();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("rra_cnt")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_zero_pdp_step() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.head.pdp_step = 0;
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("pdp_step")),
            "got {err:?}"
        );
    }

    // 64-bit only: on 32-bit targets pdp_step is a 4-byte native ulong, so
    // a value above i64::MAX cannot be encoded in a file at all (the check
    // in `from_bytes` is unreachable there). The combined coverage metric
    // (docs/testing-strategy.md) covers the branch via the x86_64 run.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn from_bytes_rejects_pdp_step_above_i64_max() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.head.pdp_step = i64::MAX as u64 + 1;
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("i64::MAX")),
            "got {err:?}"
        );
    }

    // Boundary of the check above: exactly i64::MAX is accepted. Kills the
    // `>` -> `>=` mutant of that check (found by the P101 mutation campaign).
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn from_bytes_accepts_pdp_step_at_i64_max() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.head.pdp_step = i64::MAX as u64;
        let buf = encode_file(&p, &rows);
        let st = RrdState::from_bytes(&buf).unwrap();
        assert_eq!(st.pdp_step, i64::MAX as u64);
    }

    #[test]
    fn from_bytes_rejects_ds_cnt_exceeding_the_file_size() {
        let (_p, _rows, mut buf) = valid_1x1();
        poke_ulong(&mut buf, stat_head_off(), u64::MAX);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("counts exceed")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_rra_cnt_exceeding_the_file_size() {
        let (_p, _rows, mut buf) = valid_1x1();
        poke_ulong(&mut buf, stat_head_off() + ULONG_SIZE, u64::MAX);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("counts exceed")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_count_check_boundary_is_exact_division_and_strict_inequality() {
        // Guards the `count > len / ENCODED_LEN` check against off-by-one and
        // wrong-operator mutations: at exactly len / ENCODED_LEN the count is
        // NOT rejected as "counts exceed" (strict >), one above it is.
        let (_p, _rows, mut buf) = valid_1x1();
        let len = buf.len();
        let ds_edge = (len / DsDef::ENCODED_LEN) as u64;
        poke_ulong(&mut buf, stat_head_off(), ds_edge);
        match RrdState::from_bytes(&buf) {
            Err(Error::CorruptFile(m)) => assert!(!m.contains("counts exceed"), "got {m}"),
            other => panic!("expected CorruptFile, got {other:?}"),
        }
        poke_ulong(&mut buf, stat_head_off(), ds_edge + 1);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("counts exceed")),
            "got {err:?}"
        );
        // Restore a valid ds_cnt before exercising the rra_cnt boundary.
        poke_ulong(&mut buf, stat_head_off(), 1);
        let rra_edge = (len / RraDef::ENCODED_LEN) as u64;
        poke_ulong(&mut buf, stat_head_off() + ULONG_SIZE, rra_edge);
        match RrdState::from_bytes(&buf) {
            Err(Error::CorruptFile(m)) => assert!(!m.contains("counts exceed"), "got {m}"),
            other => panic!("expected CorruptFile, got {other:?}"),
        }
        poke_ulong(&mut buf, stat_head_off() + ULONG_SIZE, rra_edge + 1);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("counts exceed")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_zero_row_cnt() {
        let rows = vec![0u64];
        let p = build_parts(1, 1, &rows);
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("row_cnt")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_zero_pdp_cnt() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.rras[0].pdp_cnt = 0;
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("pdp_cnt")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_xff_out_of_range() {
        for bad_xff in [1.0f64, -0.5, f64::NAN] {
            let rows = vec![10u64];
            let mut p = build_parts(1, 1, &rows);
            p.rras[0].xff = bad_xff;
            let buf = encode_file(&p, &rows);
            let err = RrdState::from_bytes(&buf).unwrap_err();
            assert!(
                matches!(err, Error::CorruptFile(ref m) if m.contains("xff")),
                "xff={bad_xff}: got {err:?}"
            );
        }
    }

    #[test]
    fn from_bytes_rejects_layout_overflow() {
        let (_p, _rows, mut buf) = valid_1x1();
        // Overwrite row_cnt inside rra_def[0] with u64::MAX: compute_layout
        // must then fail (rows * ds_cnt * 8 overflows).
        let layout = format::compute_layout(1, 1, &[10]).unwrap();
        let row_cnt_off = layout.rra_def_off + align_up(CF_NAM_LEN, format::ULONG_ALIGN);
        poke_ulong(&mut buf, row_cnt_off, u64::MAX);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("overflows")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_cur_row_out_of_range() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.ptrs[0].cur_row = 10; // == row_cnt, must be rejected
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("cur_row")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_accepts_all_ds_types_in_versions_0003_and_0005() {
        for version in [None, Some(*b"0005\0")] {
            for type_name in [
                "GAUGE", "DERIVE", "ABSOLUTE", "DDERIVE", "COUNTER", "DCOUNTER", "COMPUTE",
            ] {
                let rows = vec![10u64];
                let mut p = build_parts(1, 1, &rows);
                let mut def = DsDef::new("ds0", type_name, 600, NAN_UNKNOWN, NAN_UNKNOWN).unwrap();
                if type_name == "COMPUTE" {
                    def = def.with_rpn(vec![format::RpnNode { op: 0, value: 1 }]);
                }
                p.ds[0] = def;
                let mut buf = encode_file(&p, &rows);
                if let Some(v) = version {
                    buf[4..9].copy_from_slice(&v);
                }
                let state = RrdState::from_bytes(&buf).unwrap();
                assert_eq!(state.ds_defs[0].ds_type.as_str(), type_name);
            }
        }
    }

    #[test]
    fn from_bytes_rejects_compute_rpn_without_terminator() {
        let rows = vec![10u64];
        let mut parts = build_parts(1, 1, &rows);
        parts.ds[0] = DsDef::new("derived", "COMPUTE", 1, NAN_UNKNOWN, NAN_UNKNOWN)
            .unwrap()
            .with_rpn(vec![format::RpnNode { op: 0, value: 1 }]);
        let mut bytes = encode_file(&parts, &rows);
        let layout = format::compute_layout(1, 1, &rows).unwrap();
        let terminator_offset = layout.ds_def_off + 40 + 4;
        bytes[terminator_offset] = 0;
        let err = RrdState::from_bytes(&bytes).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref message) if message.contains("no terminator")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_invalid_compute_opcodes_indexes_and_stack_programs() {
        let rows = vec![10u64];
        for (node, expected) in [
            (
                format::RpnNode { op: 1, value: -1 },
                "negative COMPUTE DS index",
            ),
            (format::RpnNode { op: 1, value: 0 }, "earlier data sources"),
            (
                format::RpnNode { op: 99, value: 0 },
                "unsupported COMPUTE RPN opcode",
            ),
            (
                format::RpnNode { op: 8, value: 0 },
                "invalid COMPUTE expression",
            ),
        ] {
            let mut parts = build_parts(1, 1, &rows);
            parts.ds[0] = DsDef::new("derived", "COMPUTE", 1, NAN_UNKNOWN, NAN_UNKNOWN)
                .unwrap()
                .with_rpn(vec![node]);
            let err = RrdState::from_bytes(&encode_file(&parts, &rows)).unwrap_err();
            assert!(
                matches!(err, Error::CorruptFile(ref message) if message.contains(expected)),
                "expected {expected}, got {err:?}"
            );
        }
    }

    #[test]
    fn from_bytes_rejects_unknown_ds_type() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.ds[0] = DsDef::new("ds0", "BOGUS", 600, NAN_UNKNOWN, NAN_UNKNOWN).unwrap();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::UnsupportedDsType(ref t) if t == "BOGUS"),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_unknown_consolidation_function() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.rras[0].cf = FixedStr::new("FOO").unwrap();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("consolidation function")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_duplicate_ds_names() {
        let rows = vec![10u64, 20];
        let mut p = build_parts(2, 2, &rows);
        p.ds[1] = DsDef::new("ds0", "GAUGE", 600, NAN_UNKNOWN, NAN_UNKNOWN).unwrap();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("duplicate")),
            "got {err:?}"
        );
    }

    fn fixed_name(content: &[u8]) -> FixedStr<DS_NAM_LEN> {
        let mut bytes = [0u8; DS_NAM_LEN];
        bytes[..content.len()].copy_from_slice(content);
        FixedStr::from_bytes(bytes)
    }

    #[test]
    fn from_bytes_rejects_empty_or_too_long_ds_names() {
        let rows = vec![10u64];
        for (content, expected) in [(&b""[..], "empty"), (&[b'a'; DS_NAM_LEN][..], "too long")] {
            let mut p = build_parts(1, 1, &rows);
            p.ds[0].name = fixed_name(content);
            let buf = encode_file(&p, &rows);
            let err = RrdState::from_bytes(&buf).unwrap_err();
            assert!(
                matches!(err, Error::CorruptFile(ref m) if m.contains(expected)),
                "content={content:?}: got {err:?}"
            );
        }
    }

    #[test]
    fn from_bytes_accepts_ds_name_at_max_length() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        let max_name = vec![b'a'; crate::DS_NAME_MAX_LEN];
        p.ds[0].name = fixed_name(&max_name);
        let buf = encode_file(&p, &rows);
        let st = RrdState::from_bytes(&buf).unwrap();
        assert_eq!(st.ds_defs[0].name.len(), crate::DS_NAME_MAX_LEN);
    }

    #[test]
    fn from_bytes_rejects_ds_name_with_invalid_charset() {
        let rows = vec![10u64];
        for bad in ["a b", "a.b", "a:b", "a/b", "a@b", "é"] {
            let mut p = build_parts(1, 1, &rows);
            p.ds[0].name = fixed_name(bad.as_bytes());
            let buf = encode_file(&p, &rows);
            let err = RrdState::from_bytes(&buf).unwrap_err();
            assert!(
                matches!(err, Error::CorruptFile(ref m) if m.contains("must use only")),
                "name={bad:?}: got {err:?}"
            );
        }
    }

    #[test]
    fn from_bytes_rejects_ds_name_with_data_after_nul() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.ds[0].name = fixed_name(b"a\0b");
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("after NUL")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_last_up_usec_at_or_above_one_second() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.live.last_up_usec = USEC_PER_SECOND;
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("last_up_usec")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_accepts_last_up_usec_below_one_second() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.live.last_up_usec = USEC_PER_SECOND - 1;
        let buf = encode_file(&p, &rows);
        let st = RrdState::from_bytes(&buf).unwrap();
        assert_eq!(st.last_up_usec, USEC_PER_SECOND - 1);
    }

    #[test]
    fn from_bytes_rejects_zero_heartbeat() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.ds[0] = DsDef::new("ds0", "GAUGE", 0, NAN_UNKNOWN, NAN_UNKNOWN).unwrap();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("heartbeat")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_min_not_below_max() {
        let rows = vec![10u64];
        let mut p = build_parts(1, 1, &rows);
        p.ds[0] = DsDef::new("ds0", "GAUGE", 600, 10.0, 5.0).unwrap();
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("min")),
            "got {err:?}"
        );
    }

    #[test]
    fn from_bytes_rejects_non_utf8_fields() {
        let rows = vec![10u64];
        // Non-UTF-8 DS name.
        let mut p = build_parts(1, 1, &rows);
        p.ds[0].name = FixedStr::from_bytes([0xFFu8; DS_NAM_LEN]);
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("name")),
            "got {err:?}"
        );
        // Non-UTF-8 DS type.
        let mut p = build_parts(1, 1, &rows);
        p.ds[0].dst = FixedStr::from_bytes([0xFFu8; DST_LEN]);
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("type")),
            "got {err:?}"
        );
        // Non-UTF-8 CF name.
        let mut p = build_parts(1, 1, &rows);
        p.rras[0].cf = FixedStr::from_bytes([0xFFu8; CF_NAM_LEN]);
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("cf")),
            "got {err:?}"
        );
        // Non-UTF-8 last_ds in pdp_prep.
        let mut p = build_parts(1, 1, &rows);
        p.pdps[0].last_ds = FixedStr::from_bytes([0xFFu8; LAST_DS_LEN]);
        let buf = encode_file(&p, &rows);
        let err = RrdState::from_bytes(&buf).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("last_ds")),
            "got {err:?}"
        );
    }

    #[test]
    fn open_reads_a_real_file_from_disk() {
        let dir = test_dir("p40_open");
        let path = dir.join("x.rrd");
        let spec = crate::CreateSpec {
            path: path.clone(),
            start: crate::Timestamp::At(10),
            step: 10,
            data_sources: vec![crate::DataSourceSpec::Input {
                name: "value".into(),
                ds_type: DsType::Gauge,
                heartbeat: 600,
                min: None,
                max: None,
            }],
            archives: vec![crate::ArchiveSpec {
                cf: ConsolidationFunction::Average,
                xff: 0.5,
                pdp_per_cdp: 1,
                rows: 10,
            }],
            overwrite: false,
        };
        crate::create_with_cur_row(&spec, &[0]).unwrap();

        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.ds_cnt, 1);
        assert_eq!(st.rra_cnt, 1);
        assert_eq!(st.pdp_step, 10);
        assert_eq!(st.last_up, 10);
        assert_eq!(st.ds_defs[0].name, "value");
        assert_eq!(st.ds_defs[0].ds_type, DsType::Gauge);
        assert_eq!(st.rra_defs[0].row_cnt, 10);
        assert_eq!(st.rra_ptrs, vec![0]);
        assert_eq!(
            st.layout.total_len,
            std::fs::metadata(&path).unwrap().len() as usize
        );
    }

    #[test]
    fn open_missing_file_is_an_io_error() {
        let dir = test_dir("p40_missing");
        let path = dir.join("nope.rrd");
        let err = RrdState::open(&path).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
    }

    // --- P101: bounded reads for `open` / `update` ---

    fn test_dir(tag: &str) -> TempDir {
        TempDir::new(&format!("reader_{tag}"))
    }

    #[test]
    fn read_bounded_with_limit_accepts_below_and_exactly_at_the_limit() {
        let dir = test_dir("p101_exact");
        for (name, content) in [("empty.rrd", &b""[..]), ("exact.rrd", &b"12345678"[..])] {
            let path = dir.join(name);
            std::fs::write(&path, content).unwrap();
            assert_eq!(read_bounded_with_limit(&path, 8).unwrap(), content);
        }
    }

    #[test]
    fn read_bounded_with_limit_rejects_above_the_limit() {
        let dir = test_dir("p101_over");
        let path = dir.join("big.rrd");
        std::fs::write(&path, b"123456789").unwrap();
        let err = read_bounded_with_limit(&path, 8).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("file size 9 exceeds maximum allowed (8 bytes)")),
            "got {err:?}"
        );
    }

    #[test]
    fn read_bounded_from_rejects_a_source_that_grows_past_the_limit() {
        // Simulates a file growing between the metadata check and the read:
        // the source yields more than the limit in spite of it.
        let mut src = std::io::Cursor::new(vec![0u8; 100]);
        let err = read_bounded_from(&mut src, 8, 0).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("file size exceeds maximum allowed (8 bytes)")),
            "got {err:?}"
        );
        // At most one byte past the limit was pulled from the source.
        assert_eq!(src.position(), 9);
        // Exactly the limit is accepted (strict `>`).
        let mut src = std::io::Cursor::new(vec![0u8; 8]);
        assert_eq!(read_bounded_from(&mut src, 8, 0).unwrap().len(), 8);
        assert_eq!(src.position(), 8);
    }

    #[test]
    fn read_bounded_from_propagates_read_errors() {
        struct Failing;
        impl Read for Failing {
            fn read(&mut self, _buf: &mut [u8]) -> std::io::Result<usize> {
                Err(std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    "boom",
                ))
            }
        }
        let err = read_bounded_from(&mut Failing, 8, 0).unwrap_err();
        assert!(
            matches!(err, Error::Io(ref e) if e.kind() == std::io::ErrorKind::PermissionDenied),
            "got {err:?}"
        );
    }

    #[test]
    fn open_rejects_non_regular_and_oversized_files() {
        let dir = test_dir("p101_special");
        // Directory: Io/InvalidInput, rejected from metadata, never opened.
        let err = RrdState::open(&dir).unwrap_err();
        assert!(
            matches!(err, Error::Io(ref e) if e.kind() == std::io::ErrorKind::InvalidInput && e.to_string().contains("not a regular file")),
            "got {err:?}"
        );
        // Sparse file just over MAX_FILE_SIZE: rejected from the metadata,
        // so the test reads nothing and allocates no giant buffer.
        let path = dir.join("huge.rrd");
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(MAX_FILE_SIZE + 1).unwrap();
        drop(f);
        let err = RrdState::open(&path).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("exceeds maximum allowed")),
            "got {err:?}"
        );
    }

    // Opening must fail (not be skipped) when the file lacks read permission.
    // Skipped as root (root bypasses permission checks), probed like the
    // read-only-directory test in `lib.rs`.
    #[cfg(unix)]
    #[test]
    fn read_bounded_with_limit_unreadable_file_is_an_io_error() {
        use std::os::unix::fs::PermissionsExt;
        let dir = test_dir("p101_unreadable");
        let path = dir.join("nope.rrd");
        std::fs::write(&path, b"1234").unwrap();
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        PermissionsExt::set_mode(&mut perms, 0o000);
        std::fs::set_permissions(&path, perms).unwrap();
        if std::fs::read(&path).is_ok() {
            // Running as root: permissions do not block the open.
            let mut perms = std::fs::metadata(&path).unwrap().permissions();
            PermissionsExt::set_mode(&mut perms, 0o644);
            std::fs::set_permissions(&path, perms).unwrap();
            return;
        }
        let err = read_bounded_with_limit(&path, 8).unwrap_err();
        assert!(
            matches!(err, Error::Io(ref e) if e.kind() == std::io::ErrorKind::PermissionDenied),
            "got {err:?}"
        );
        let mut perms = std::fs::metadata(&path).unwrap().permissions();
        PermissionsExt::set_mode(&mut perms, 0o644);
        std::fs::set_permissions(&path, perms).unwrap();
    }

    // --- P41: temporal sequence validation via RrdState::resolve_time ---

    #[test]
    fn resolve_time_accepts_a_time_after_last_up() {
        let dir = test_dir("p41_rt");
        let path = dir.join("x.rrd");
        let spec = crate::CreateSpec {
            path: path.clone(),
            start: Timestamp::At(1_000),
            step: 10,
            data_sources: vec![crate::DataSourceSpec::Input {
                name: "value".into(),
                ds_type: DsType::Gauge,
                heartbeat: 600,
                min: None,
                max: None,
            }],
            archives: vec![crate::ArchiveSpec {
                cf: ConsolidationFunction::Average,
                xff: 0.5,
                pdp_per_cdp: 1,
                rows: 10,
            }],
            overwrite: false,
        };
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        let st = RrdState::open(&path).unwrap();

        // After last_up: accepted, with correct step alignment.
        let r = st.resolve_time(Timestamp::At(1_020)).unwrap();
        assert_eq!(r.at, 1_020);
        assert_eq!(r.elapsed, 20);
        assert_eq!(r.steps_elapsed, 2);
        assert_eq!(r.step_offset, 0);

        // Equal to last_up: rejected.
        let err = st.resolve_time(Timestamp::At(1_000)).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

        // Before last_up: rejected.
        let err = st.resolve_time(Timestamp::At(999)).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

        // Now: accepted (current time is way past 1000).
        let r = st.resolve_time(Timestamp::Now).unwrap();
        assert!(r.at > 1_000);
    }
}
