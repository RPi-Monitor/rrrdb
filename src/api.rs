//! Typed public API of rrrdb (ADR-0008): specifications for `create` and
//! values for `update`.
//!
//! No RRDtool-style string parsing is exposed: every input is a Rust type.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;

use crate::error::Error;

/// Maximum length in bytes of a data source name (`ds_nam[20]` minus the NUL terminator).
pub const DS_NAME_MAX_LEN: usize = 19;

/// Maximum total size of an RRD file produced by `create`, in bytes (1 GiB).
///
/// Guard rail against absurd specifications (P34): the largest RPi-Monitor
/// profile is ~70 KiB of data; 1 GiB leaves four orders
/// of magnitude of headroom while preventing multi-exabyte allocations on
/// 64-bit targets where the u64 overflow checks alone would not trigger.
pub const MAX_FILE_SIZE: u64 = 1 << 30; // 1 GiB

/// Data source type (ADR-0003): all seven RRDtool DS types are supported.
///
/// The PDP semantics below are frozen against the RRDtool 1.11.0 oracle; the
/// full per-type specification (storage, parsers, edge cases and the
/// `javascriptrrd` reader behaviour) is in
/// [`docs/ds-types.md`](../docs/ds-types.md). Every type can be created, read,
/// updated and re-read with differential proof against the oracle.
///
/// | Type | PDP formula | First value | Decreasing / reset | `U` handling |
/// |---|---|---|---|---|
/// | `GAUGE` | `v` | `v` | `v` | `U` |
/// | `DERIVE` | `(v − v_prev) / Δt` (integer readings) | `U`, baseline set | negative rate allowed (mixed signs → `U`) | breaks baseline chain |
/// | `ABSOLUTE` | `v / Δt` | `v / Δt` | `v / Δt` | `U` |
/// | `DDERIVE` | `(v − v_prev) / Δt` in double precision | `U`, baseline set | negative rate allowed | breaks baseline chain |
/// | `COUNTER` | `(v − v_prev) / Δt`, sequential 32/64-bit overflow addends | `U`, baseline set | overflow addends (negative remainder kept) | breaks baseline chain |
/// | `DCOUNTER` | `(v − v_prev) / Δt` in double precision | `U`, baseline set | direction reversal → `U` (no addend) | breaks baseline chain |
/// | `COMPUTE` | typed RPN expression over earlier DS PDPs | computed from operands | n/a | operator-specific RPN semantics |
///
/// `min`/`max` bounds are checked on the computed rate (on the raw value for
/// `GAUGE`); a heartbeat-exceeded gap yields `U`. `COMPUTE` has no heartbeat
/// or bounds and is built with [`DataSourceSpec::compute`] and a typed
/// [`ComputeExpression`] program. All variants round-trip through
/// [`DsType::as_str`] and [`std::str::FromStr`]; unknown names are rejected
/// with [`Error::UnsupportedDsType`].
///
/// # Examples
///
/// ```
/// use rrrdb::{DsType, Error};
///
/// assert_eq!("GAUGE".parse::<DsType>()?, DsType::Gauge);
/// assert_eq!("DERIVE".parse::<DsType>()?, DsType::Derive);
/// assert_eq!("ABSOLUTE".parse::<DsType>()?, DsType::Absolute);
/// assert_eq!("DDERIVE".parse::<DsType>()?, DsType::DDerive);
/// assert_eq!("COUNTER".parse::<DsType>()?, DsType::Counter);
/// assert_eq!("DCOUNTER".parse::<DsType>()?, DsType::DCounter);
/// assert_eq!("COMPUTE".parse::<DsType>()?, DsType::Compute);
/// assert_eq!(DsType::Counter.as_str(), "COUNTER");
///
/// assert!(DsType::Gauge.is_supported());
/// assert!(DsType::Derive.is_supported());
/// assert!(DsType::Absolute.is_supported());
/// assert!(DsType::Counter.is_supported());
/// assert!(DsType::DCounter.is_supported());
/// assert!(DsType::DDerive.is_supported());
/// assert!(DsType::Compute.is_supported());
/// # Ok::<(), Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DsType {
    /// Raw value stored as-is (`GAUGE`).
    Gauge,
    /// Signed difference between consecutive integer readings divided by
    /// elapsed time (`DERIVE`).
    Derive,
    /// Absolute value divided by elapsed time (`ABSOLUTE`).
    Absolute,
    /// Signed double-precision difference between consecutive readings
    /// divided by elapsed time (`DDERIVE`).
    DDerive,
    /// Counter with sequential 32/64-bit overflow addends (`COUNTER`).
    Counter,
    /// Signed double-precision counter; direction reversal yields unknown
    /// (`DCOUNTER`).
    DCounter,
    /// RPN expression over other DS PDPs (`COMPUTE`).
    Compute,
}

impl DsType {
    /// Name as stored in the RRD file (`dst[20]`).
    pub fn as_str(&self) -> &'static str {
        match self {
            DsType::Gauge => "GAUGE",
            DsType::Derive => "DERIVE",
            DsType::Absolute => "ABSOLUTE",
            DsType::DDerive => "DDERIVE",
            DsType::Counter => "COUNTER",
            DsType::DCounter => "DCOUNTER",
            DsType::Compute => "COMPUTE",
        }
    }

    /// Whether this DS type is supported by the crate.
    ///
    /// Every variant is supported and returns `true`; all seven RRDtool
    /// types have PDP computation implemented. Unknown type names fail in
    /// [`std::str::FromStr`] with [`Error::UnsupportedDsType`].
    pub fn is_supported(&self) -> bool {
        matches!(
            self,
            DsType::Gauge
                | DsType::Derive
                | DsType::Absolute
                | DsType::Counter
                | DsType::DCounter
                | DsType::DDerive
                | DsType::Compute
        )
    }
}

impl std::str::FromStr for DsType {
    type Err = Error;

    /// Parses a DS type name as stored in the RRD file (`dst[20]`).
    ///
    /// Accepts all seven supported RRDtool types; unknown names are rejected
    /// with [`Error::UnsupportedDsType`].
    fn from_str(s: &str) -> Result<DsType, Error> {
        match s {
            "GAUGE" => Ok(DsType::Gauge),
            "DERIVE" => Ok(DsType::Derive),
            "ABSOLUTE" => Ok(DsType::Absolute),
            "DDERIVE" => Ok(DsType::DDerive),
            "COUNTER" => Ok(DsType::Counter),
            "DCOUNTER" => Ok(DsType::DCounter),
            "COMPUTE" => Ok(DsType::Compute),
            other => Err(Error::UnsupportedDsType(other.to_string())),
        }
    }
}

/// Consolidation function of an RRA (the four functions read by javascriptrrd).
///
/// # Examples
///
/// ```
/// use rrrdb::ConsolidationFunction;
///
/// assert_eq!(
///     "AVERAGE".parse::<ConsolidationFunction>()?,
///     ConsolidationFunction::Average
/// );
/// assert_eq!(ConsolidationFunction::Maximum.as_str(), "MAX");
/// assert!("BOGUS".parse::<ConsolidationFunction>().is_err());
/// # Ok::<(), rrrdb::Error>(())
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConsolidationFunction {
    /// Average of the PDPs in the consolidation interval.
    Average,
    /// Maximum of the PDPs in the consolidation interval.
    Maximum,
    /// Minimum of the PDPs in the consolidation interval.
    Minimum,
    /// Last PDP of the consolidation interval.
    Last,
}

impl ConsolidationFunction {
    /// Name as stored in the RRD file (`cf_nam[20]`): rrdtool writes
    /// `AVERAGE`/`MAX`/`MIN`/`LAST` (not `MAXIMUM`/`MINIMUM`).
    pub fn as_str(&self) -> &'static str {
        match self {
            ConsolidationFunction::Average => "AVERAGE",
            ConsolidationFunction::Maximum => "MAX",
            ConsolidationFunction::Minimum => "MIN",
            ConsolidationFunction::Last => "LAST",
        }
    }
}

impl std::str::FromStr for ConsolidationFunction {
    type Err = Error;

    /// Parses a CF name as stored in the RRD file (`cf_nam[20]`).
    ///
    /// Unknown functions are rejected (the rrdtool oracle rejects them with
    /// "Unrecognized consolidation function").
    fn from_str(s: &str) -> Result<Self, Error> {
        match s {
            "AVERAGE" => Ok(Self::Average),
            "MAX" => Ok(Self::Maximum),
            "MIN" => Ok(Self::Minimum),
            "LAST" => Ok(Self::Last),
            other => Err(Error::InvalidSpec(format!(
                "unknown consolidation function: {other}"
            ))),
        }
    }
}

/// Specification of one data source (DS).
#[derive(Debug, Clone, PartialEq)]
pub enum DataSourceSpec {
    /// Data source updated by the caller.
    Input {
        /// DS name (1..=19 bytes, no NUL).
        name: String,
        /// Input DS type; [`DsType::Compute`] is rejected with
        /// [`Error::UnsupportedDsType`] (use [`DataSourceSpec::Compute`]).
        ds_type: DsType,
        /// Heartbeat in seconds.
        heartbeat: u64,
        /// Optional lower bound (`None` = unknown/unbounded).
        min: Option<f64>,
        /// Optional upper bound (`None` = unknown/unbounded).
        max: Option<f64>,
    },
    /// Data source computed from earlier DS PDPs using a typed RPN program.
    Compute {
        /// DS name (1..=19 bytes, no NUL).
        name: String,
        /// RPN expression (at most 19 instructions).
        expression: Vec<ComputeExpression>,
    },
}

/// One typed RPN instruction for a `COMPUTE` data source.
///
/// A program contains 1..=19 instructions, is evaluated from left to right
/// with a stack, must leave exactly one value on the stack, and may reference
/// only data sources defined earlier in the same file (never itself; the
/// referenced on-disk DS index must fit `i16::MAX`). Constants are `i16`.
/// RRDtool stores at most 19 instructions plus its terminator in the fixed
/// `ds_def.par` area.
#[derive(Debug, Clone, PartialEq)]
pub enum ComputeExpression {
    /// Push the current PDP for the named data source.
    DataSource(String),
    /// Push a signed integer constant (the on-disk RPN node stores an `i16`).
    Constant(i16),
    /// Add the top two stack values.
    Add,
    /// Subtract the top stack value from the value below it.
    Subtract,
    /// Multiply the top two stack values.
    Multiply,
    /// Divide the value below the top by the top value.
    Divide,
    /// Push 1 when the top stack value is unknown, otherwise 0.
    IsUnknown,
    /// Push 1 when the second-to-top value is greater than the top value.
    GreaterThan,
    /// Pop false value, true value, then condition; push the selected value.
    If,
}

impl DataSourceSpec {
    /// Builds an input data source with a type, heartbeat and optional bounds.
    pub fn input(
        name: impl Into<String>,
        ds_type: DsType,
        heartbeat: u64,
        min: Option<f64>,
        max: Option<f64>,
    ) -> Self {
        Self::Input {
            name: name.into(),
            ds_type,
            heartbeat,
            min,
            max,
        }
    }

    /// Builds a computed data source with a typed RPN expression.
    pub fn compute(name: impl Into<String>, expression: Vec<ComputeExpression>) -> Self {
        Self::Compute {
            name: name.into(),
            expression,
        }
    }

    /// Name of this data source.
    pub fn name(&self) -> &str {
        match self {
            Self::Input { name, .. } | Self::Compute { name, .. } => name,
        }
    }

    /// Data source type represented on disk.
    pub fn ds_type(&self) -> DsType {
        match self {
            Self::Input { ds_type, .. } => *ds_type,
            Self::Compute { .. } => DsType::Compute,
        }
    }

    /// Heartbeat for input data sources; COMPUTE has no heartbeat.
    pub fn heartbeat(&self) -> Option<u64> {
        match self {
            Self::Input { heartbeat, .. } => Some(*heartbeat),
            Self::Compute { .. } => None,
        }
    }

    /// Lower bound for input data sources.
    pub fn min(&self) -> Option<f64> {
        match self {
            Self::Input { min, .. } => *min,
            Self::Compute { .. } => None,
        }
    }

    /// Upper bound for input data sources.
    pub fn max(&self) -> Option<f64> {
        match self {
            Self::Input { max, .. } => *max,
            Self::Compute { .. } => None,
        }
    }

    /// RPN expression for a COMPUTE data source.
    pub fn expression(&self) -> Option<&[ComputeExpression]> {
        match self {
            Self::Input { .. } => None,
            Self::Compute { expression, .. } => Some(expression),
        }
    }

    pub(crate) fn validate_expression(
        name: &str,
        program: &[ComputeExpression],
    ) -> Result<(), Error> {
        if program.is_empty() || program.len() > 19 {
            return Err(Error::InvalidSpec(format!(
                "COMPUTE expression for '{}' must contain 1..=19 RPN instructions",
                name
            )));
        }
        let mut depth = 0usize;
        for instruction in program {
            match instruction {
                ComputeExpression::DataSource(_) | ComputeExpression::Constant(_) => {
                    depth += 1;
                }
                ComputeExpression::IsUnknown => {
                    if depth < 1 {
                        return Err(Error::InvalidSpec(format!(
                            "COMPUTE expression for '{}' has an RPN stack underflow",
                            name
                        )));
                    }
                }
                ComputeExpression::Add
                | ComputeExpression::Subtract
                | ComputeExpression::Multiply
                | ComputeExpression::Divide
                | ComputeExpression::GreaterThan => {
                    if depth < 2 {
                        return Err(Error::InvalidSpec(format!(
                            "COMPUTE expression for '{}' has an RPN stack underflow",
                            name
                        )));
                    }
                    depth -= 1;
                }
                ComputeExpression::If => {
                    if depth < 3 {
                        return Err(Error::InvalidSpec(format!(
                            "COMPUTE expression for '{}' has an RPN stack underflow",
                            name
                        )));
                    }
                    depth -= 2;
                }
            }
        }
        if depth != 1 {
            return Err(Error::InvalidSpec(format!(
                "COMPUTE expression for '{}' leaves {depth} values on the RPN stack",
                name
            )));
        }
        Ok(())
    }
}

/// Returns why `name` is not a valid data source name, or `None` when it is.
///
/// The rule is shared with the file reader so that a file accepted by
/// [`crate::RrdState`] cannot expose a DS name that `create` would reject.
pub(crate) fn ds_name_error(name: &str) -> Option<String> {
    if name.is_empty() {
        return Some("data source name is empty".into());
    }
    if name.len() > DS_NAME_MAX_LEN {
        return Some(format!(
            "data source name too long ({} > {DS_NAME_MAX_LEN} bytes)",
            name.len()
        ));
    }
    // Character set observed on the rrdtool oracle: [a-zA-Z0-9_-] only
    // (space, '.', ':', '/', '@', non-ASCII are rejected by rrdtool create).
    if !name
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
    {
        return Some(format!(
            "data source name '{name}' must use only [a-zA-Z0-9_-]"
        ));
    }
    None
}

impl DataSourceSpec {
    /// Validates the invariants of a DS specification.
    ///
    /// Returns [`Error::InvalidSpec`] when the name is empty, longer than
    /// [`DS_NAME_MAX_LEN`] bytes or contains a byte outside `[A-Za-z0-9_-]`;
    /// when `heartbeat` is zero or exceeds the native `unsigned long` range;
    /// when a bound is NaN; when both bounds are set and `min >= max`; or when
    /// a `COMPUTE` expression is empty, has more than 19 instructions, or
    /// underflows/leaves values on the RPN stack.
    /// Returns [`Error::UnsupportedDsType`] when a [`DataSourceSpec::Input`]
    /// carries [`DsType::Compute`]; construct computed sources with
    /// [`DataSourceSpec::compute`].
    ///
    /// # Example
    ///
    /// ```
    /// use rrrdb::{DataSourceSpec, DsType};
    ///
    /// let ds = DataSourceSpec::Input {
    ///     name: "temperature".into(),
    ///     ds_type: DsType::Gauge,
    ///     heartbeat: 600,
    ///     min: Some(-40.0),
    ///     max: Some(125.0),
    /// };
    /// ds.validate()?;
    /// # Ok::<(), rrrdb::Error>(())
    /// ```
    pub fn validate(&self) -> Result<(), Error> {
        if let Some(msg) = ds_name_error(self.name()) {
            return Err(Error::InvalidSpec(msg));
        }
        match self {
            Self::Input {
                name,
                ds_type,
                heartbeat,
                min,
                max,
            } => {
                if *ds_type == DsType::Compute {
                    return Err(Error::UnsupportedDsType(ds_type.as_str().to_string()));
                }
                if *heartbeat == 0 {
                    return Err(Error::InvalidSpec(format!(
                        "heartbeat must be > 0 for data source '{name}'"
                    )));
                }
                if !crate::fits_ulong(*heartbeat, crate::ULONG_SIZE) {
                    return Err(Error::InvalidSpec(format!(
                        "heartbeat ({heartbeat}) exceeds the native unsigned long range for data source '{name}'"
                    )));
                }
                for v in [*min, *max].into_iter().flatten() {
                    if v.is_nan() {
                        return Err(Error::InvalidSpec(format!(
                            "bound of data source '{name}' must not be NaN"
                        )));
                    }
                }
                if let (Some(min), Some(max)) = (min, max) {
                    if min >= max {
                        return Err(Error::InvalidSpec(format!(
                            "min ({min}) must be < max ({max}) for data source '{name}'"
                        )));
                    }
                }
            }
            Self::Compute { name, expression } => {
                Self::validate_expression(name, expression)?;
            }
        }
        Ok(())
    }
}
/// Specification of one round robin archive (RRA).
#[derive(Debug, Clone, PartialEq)]
pub struct ArchiveSpec {
    /// Consolidation function.
    pub cf: ConsolidationFunction,
    /// Fraction of unknown PDPs allowed in a consolidated point, in [0, 1).
    pub xff: f64,
    /// Number of PDPs consolidated into one CDP (`steps`).
    pub pdp_per_cdp: u64,
    /// Number of rows kept in the ring buffer.
    pub rows: u64,
}

impl ArchiveSpec {
    /// Validates the invariants of an RRA specification.
    ///
    /// Returns [`Error::InvalidSpec`] unless `0 <= xff < 1`,
    /// `pdp_per_cdp > 0` and `rows > 0`.
    ///
    /// # Example
    ///
    /// ```
    /// use rrrdb::{ArchiveSpec, ConsolidationFunction};
    ///
    /// let rra = ArchiveSpec {
    ///     cf: ConsolidationFunction::Average,
    ///     xff: 0.5,
    ///     pdp_per_cdp: 6,
    ///     rows: 240,
    /// };
    /// rra.validate()?;
    /// # Ok::<(), rrrdb::Error>(())
    /// ```
    pub fn validate(&self) -> Result<(), Error> {
        if !(0.0..1.0).contains(&self.xff) {
            return Err(Error::InvalidSpec(format!(
                "xff must be in [0, 1), got {}",
                self.xff
            )));
        }
        if self.pdp_per_cdp == 0 {
            return Err(Error::InvalidSpec("pdp_per_cdp must be > 0".into()));
        }
        if self.rows == 0 {
            return Err(Error::InvalidSpec("rows must be > 0".into()));
        }
        Ok(())
    }
}

/// A value submitted to `update`: either a known measurement or unknown (`U`).
///
/// A `Value(f64)` for a `DERIVE` or `COUNTER` data source must be a finite
/// integer whose signed decimal form fits in 29 characters, like the oracle
/// CLI's "simple signed integer" readings; `update` rejects the other cases
/// with [`Error::InvalidSpec`] (P102). `DCOUNTER` and `DDERIVE` readings may
/// be fractional or non-finite, but their canonical decimal form must also
/// fit in 29 characters. `GAUGE` and `ABSOLUTE` readings are not restricted.
/// `COMPUTE` data sources take no update value: `update` expects one value per
/// non-`COMPUTE` data source, in file order.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum UpdateValue {
    /// Known measurement.
    Value(f64),
    /// Unknown value (`U` in RRDtool terms): never silently treated as zero.
    Unknown,
}

/// Timestamp of an operation: either the current time or an explicit one.
///
/// On `create`, [`Timestamp::Now`] and a non-positive [`Timestamp::At`] value
/// resolve to the current whole-second system time, matching the oracle CLI.
/// On `update`, the timestamp must be strictly after the file's `last_up`
/// (see [`crate::RrdState::resolve_time`]); sub-second updates are outside the
/// supported perimeter.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Timestamp {
    /// Use the current time when the operation runs.
    Now,
    /// Explicit Unix timestamp (seconds).
    At(i64),
}

/// Specification of a `create` operation.
///
/// Call [`CreateSpec::validate`] (or [`crate::create`], which validates first)
/// to check all invariants, including the [`MAX_FILE_SIZE`] limit.
#[derive(Debug, Clone, PartialEq)]
pub struct CreateSpec {
    /// Target file path.
    pub path: PathBuf,
    /// Timestamp used to initialize the file (`last_up`). `Timestamp::Now` and
    /// a non-positive `Timestamp::At(t)` use the current whole-second system
    /// time.
    pub start: Timestamp,
    /// Base step in seconds (`pdp_step`).
    pub step: u64,
    /// Data sources (at least one, unique names).
    pub data_sources: Vec<DataSourceSpec>,
    /// Archives (at least one).
    pub archives: Vec<ArchiveSpec>,
    /// Explicit replacement policy: when `false`, creating over an existing
    /// file fails with [`Error::FileExists`] (ADR-0005).
    pub overwrite: bool,
}

impl CreateSpec {
    /// Validates the whole specification: base invariants plus every DS and RRA.
    ///
    /// Returns [`Error::InvalidSpec`] when `step` is zero, outside the native
    /// `unsigned long` / `i64` range, or when `start` does not fit the native
    /// `time_t` range; when no data source or no archive is present; when a DS
    /// or RRA fails [`DataSourceSpec::validate`] / [`ArchiveSpec::validate`];
    /// when a `COMPUTE` expression references itself, a DS that is not defined
    /// earlier, or a DS whose on-disk index exceeds `i16::MAX`; when a count or
    /// size overflows; or when the computed layout exceeds
    /// [`MAX_FILE_SIZE`] (1 GiB). Returns [`Error::DuplicateDataSource`] when
    /// two data sources share a name.
    ///
    /// # Example
    ///
    /// ```
    /// use rrrdb::{
    ///     ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp,
    /// };
    ///
    /// let spec = CreateSpec {
    ///     path: "example.rrd".into(),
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
    /// spec.validate()?;
    /// # Ok::<(), rrrdb::Error>(())
    /// ```
    pub fn validate(&self) -> Result<(), Error> {
        if self.step == 0 {
            return Err(Error::InvalidSpec("step must be > 0".into()));
        }
        // The RRD format stores step/rows/pdp_cnt as native `unsigned long`
        // and last_up as native `time_t` (ADR-007): on 32-bit targets, values
        // above u32::MAX would not fit and must be rejected upfront.
        if !crate::fits_ulong(self.step, crate::ULONG_SIZE) {
            return Err(Error::InvalidSpec(format!(
                "step ({}) exceeds the native unsigned long range",
                self.step
            )));
        }
        // The oracle treats pdp_step within a signed-long range; bound step
        // accordingly (CA-13). `time_seq::resolve_update_time` independently
        // rejects `pdp_step > i64::MAX` with InvalidTimestamp.
        if self.step > i64::MAX as u64 {
            return Err(Error::InvalidSpec(format!(
                "step ({}) exceeds i64::MAX (pdp_step is used as a signed long)",
                self.step
            )));
        }
        if let Timestamp::At(t) = self.start {
            if !crate::fits_time_t(t, crate::TIME_T_SIZE) {
                return Err(Error::InvalidSpec(format!(
                    "start timestamp {t} exceeds the native time_t range"
                )));
            }
        }
        if self.data_sources.is_empty() {
            return Err(Error::InvalidSpec(
                "at least one data source is required".into(),
            ));
        }
        if self.archives.is_empty() {
            return Err(Error::InvalidSpec(
                "at least one archive is required".into(),
            ));
        }
        for ds in &self.data_sources {
            ds.validate()?;
        }
        let mut names = HashSet::new();
        for ds in &self.data_sources {
            if !names.insert(ds.name()) {
                return Err(Error::DuplicateDataSource(ds.name().to_string()));
            }
        }
        let mut available = HashMap::new();
        for (index, ds) in self.data_sources.iter().enumerate() {
            if let Some(program) = ds.expression() {
                for node in program {
                    if let ComputeExpression::DataSource(name) = node {
                        if name == ds.name() {
                            return Err(Error::InvalidSpec(format!(
                                "COMPUTE data source '{}' cannot reference itself",
                                ds.name()
                            )));
                        }
                        let Some(source_index) = available.get(name.as_str()) else {
                            return Err(Error::InvalidSpec(format!(
                                "COMPUTE data source '{}' may reference only earlier data sources; '{}' is unavailable",
                                ds.name(), name
                            )));
                        };
                        if *source_index > i16::MAX as usize {
                            return Err(Error::InvalidSpec(format!(
                                "COMPUTE reference '{name}' exceeds the RRDtool on-disk DS index range"
                            )));
                        }
                    }
                }
            }
            available.insert(ds.name(), index);
        }
        for rra in &self.archives {
            rra.validate()?;
            if !crate::fits_ulong(rra.pdp_per_cdp, crate::ULONG_SIZE) {
                return Err(Error::InvalidSpec(format!(
                    "pdp_per_cdp ({}) exceeds the native unsigned long range",
                    rra.pdp_per_cdp
                )));
            }
            if !crate::fits_ulong(rra.rows, crate::ULONG_SIZE) {
                return Err(Error::InvalidSpec(format!(
                    "rows ({}) exceeds the native unsigned long range",
                    rra.rows
                )));
            }
        }
        // Data size of each RRA (rows * ds_cnt * 8 bytes) and their total must
        // not overflow: the rrdtool oracle fails with "cannot allocate memory"
        // on huge row counts, we reject them upfront with a structured error.
        let ds_cnt = self.data_sources.len() as u64;
        let mut total_data_bytes: u64 = 0;
        for rra in &self.archives {
            let bytes = rra
                .rows
                .checked_mul(ds_cnt)
                .and_then(|v| v.checked_mul(8))
                .ok_or_else(|| Error::InvalidSpec("archive data size overflows u64".into()))?;
            total_data_bytes = total_data_bytes.checked_add(bytes).ok_or_else(|| {
                Error::InvalidSpec("total archive data size overflows u64".into())
            })?;
        }
        // P34: total file size (header + data) must fit in the target address
        // space and stay below MAX_FILE_SIZE. compute_layout does checked
        // arithmetic and returns None on any overflow.
        let rows: Vec<u64> = self.archives.iter().map(|r| r.rows).collect();
        let layout = crate::format::compute_layout(ds_cnt, self.archives.len() as u64, &rows)
            .ok_or_else(|| {
                Error::InvalidSpec("file layout overflows the target address space".into())
            })?;
        if layout.total_len as u64 > MAX_FILE_SIZE {
            return Err(Error::InvalidSpec(format!(
                "total file size ({} bytes) exceeds the maximum allowed ({MAX_FILE_SIZE} bytes)",
                layout.total_len
            )));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ds(name: &str) -> DataSourceSpec {
        DataSourceSpec::input(name, DsType::Gauge, 600, None, None)
    }

    fn ds_with_type(name: &str, ds_type: DsType) -> DataSourceSpec {
        DataSourceSpec::input(name, ds_type, 600, None, None)
    }

    fn rra() -> ArchiveSpec {
        ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 10,
        }
    }

    fn create_spec() -> CreateSpec {
        CreateSpec {
            path: PathBuf::from("/tmp/rrrdb_test.rrd"),
            start: Timestamp::At(0),
            step: 10,
            data_sources: vec![ds("value")],
            archives: vec![rra()],
            overwrite: false,
        }
    }

    #[test]
    fn ds_type_and_cf_names_match_rrd_file_strings() {
        assert_eq!(DsType::Gauge.as_str(), "GAUGE");
        assert_eq!(DsType::Derive.as_str(), "DERIVE");
        assert_eq!(DsType::Absolute.as_str(), "ABSOLUTE");
        assert_eq!(DsType::DDerive.as_str(), "DDERIVE");
        assert_eq!(DsType::Counter.as_str(), "COUNTER");
        assert_eq!(DsType::DCounter.as_str(), "DCOUNTER");
        assert_eq!(DsType::Compute.as_str(), "COMPUTE");
        assert_eq!(ConsolidationFunction::Average.as_str(), "AVERAGE");
        assert_eq!(ConsolidationFunction::Maximum.as_str(), "MAX");
        assert_eq!(ConsolidationFunction::Minimum.as_str(), "MIN");
        assert_eq!(ConsolidationFunction::Last.as_str(), "LAST");
    }

    #[test]
    fn valid_specs_pass_validation() {
        assert!(ds("value").validate().is_ok());
        assert!(rra().validate().is_ok());
        assert!(create_spec().validate().is_ok());
    }

    #[test]
    fn ds_name_must_be_non_empty_and_short_enough() {
        assert!(matches!(ds("").validate(), Err(Error::InvalidSpec(_))));
        let too_long = "x".repeat(DS_NAME_MAX_LEN + 1);
        assert!(matches!(
            ds(&too_long).validate(),
            Err(Error::InvalidSpec(_))
        ));
        let max_len = "x".repeat(DS_NAME_MAX_LEN);
        assert!(ds(&max_len).validate().is_ok());
    }

    #[test]
    fn ds_name_charset_is_restricted() {
        // Accepted by the rrdtool oracle: [a-zA-Z0-9_-]
        assert!(ds("a-b_c9").validate().is_ok());
        // Rejected by the rrdtool oracle: space, '.', ':', '/', '@', non-ASCII, NUL
        for bad in ["a b", "a.b", "a:b", "a/b", "a@b", "é", "a\0b"] {
            assert!(
                matches!(ds(bad).validate(), Err(Error::InvalidSpec(_))),
                "name {bad:?} must be rejected"
            );
        }
    }

    #[test]
    fn ds_type_from_str_accepts_all_rrdtool_types() {
        // All seven documented RRDtool types parse (round-trip with as_str).
        assert_eq!("GAUGE".parse::<DsType>().unwrap(), DsType::Gauge);
        assert_eq!("DERIVE".parse::<DsType>().unwrap(), DsType::Derive);
        assert_eq!("ABSOLUTE".parse::<DsType>().unwrap(), DsType::Absolute);
        assert_eq!("DDERIVE".parse::<DsType>().unwrap(), DsType::DDerive);
        assert_eq!("COUNTER".parse::<DsType>().unwrap(), DsType::Counter);
        assert_eq!("DCOUNTER".parse::<DsType>().unwrap(), DsType::DCounter);
        assert_eq!("COMPUTE".parse::<DsType>().unwrap(), DsType::Compute);
        // Unknown names are still rejected.
        for unknown in ["gauge", "BOGUS", ""] {
            let err = unknown.parse::<DsType>().unwrap_err();
            assert!(
                matches!(err, Error::UnsupportedDsType(_)),
                "type {unknown:?} must be rejected"
            );
        }
    }

    #[test]
    fn ds_type_as_str_round_trips() {
        for (name, variant) in [
            ("GAUGE", DsType::Gauge),
            ("DERIVE", DsType::Derive),
            ("ABSOLUTE", DsType::Absolute),
            ("DDERIVE", DsType::DDerive),
            ("COUNTER", DsType::Counter),
            ("DCOUNTER", DsType::DCounter),
            ("COMPUTE", DsType::Compute),
        ] {
            assert_eq!(variant.as_str(), name);
            assert_eq!(name.parse::<DsType>().unwrap(), variant);
        }
    }

    #[test]
    fn compute_cannot_be_submitted_as_an_input_data_source() {
        let spec = DataSourceSpec::input("value", DsType::Compute, 600, None, None);
        let err = spec.validate().unwrap_err();
        assert!(matches!(err, Error::UnsupportedDsType(ref name) if name == "COMPUTE"));
    }

    #[test]
    fn compute_expression_validation_rejects_bad_rpn_and_references() {
        let mut spec = create_spec();
        spec.data_sources.push(DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::DataSource("missing".into())],
        ));
        assert!(
            matches!(spec.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("unavailable"))
        );
        spec.data_sources[1] = DataSourceSpec::compute("derived", vec![ComputeExpression::Add]);
        assert!(
            matches!(spec.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("underflow"))
        );
        spec.data_sources[1] =
            DataSourceSpec::compute("derived", vec![ComputeExpression::IsUnknown]);
        assert!(
            matches!(spec.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("underflow"))
        );
        spec.data_sources[1] = DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::Constant(1), ComputeExpression::If],
        );
        assert!(
            matches!(spec.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("underflow"))
        );
        spec.data_sources[1] = DataSourceSpec::compute(
            "derived",
            vec![
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
                ComputeExpression::Constant(3),
                ComputeExpression::If,
            ],
        );
        assert!(spec.validate().is_ok());
        let mut deep_if = vec![ComputeExpression::Constant(1); 6];
        deep_if.push(ComputeExpression::If);
        deep_if.extend([
            ComputeExpression::Add,
            ComputeExpression::Add,
            ComputeExpression::Add,
        ]);
        spec.data_sources[1] = DataSourceSpec::compute("derived", deep_if);
        assert!(spec.validate().is_ok());
        spec.data_sources[1] = DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::DataSource("derived".into())],
        );
        assert!(
            matches!(spec.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("cannot reference itself"))
        );
        spec.data_sources[1] = DataSourceSpec::compute(
            "derived",
            vec![
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
            ],
        );
        assert!(
            matches!(spec.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("leaves 2 values"))
        );
    }

    #[test]
    fn compute_expressions_are_limited_to_nineteen_rpn_instructions() {
        let empty = DataSourceSpec::compute("derived", Vec::new());
        assert!(matches!(
            empty.validate(),
            Err(Error::InvalidSpec(ref m)) if m.contains("1..=19")
        ));
        let ds = DataSourceSpec::compute("derived", vec![ComputeExpression::Constant(1); 20]);
        assert!(matches!(ds.validate(), Err(Error::InvalidSpec(ref m)) if m.contains("1..=19")));
        let mut valid = vec![ComputeExpression::Constant(1)];
        for _ in 0..9 {
            valid.push(ComputeExpression::Constant(1));
            valid.push(ComputeExpression::Add);
        }
        let ds = DataSourceSpec::compute("derived", valid);
        assert_eq!(ds.expression().unwrap().len(), 19);
        assert!(ds.validate().is_ok());
    }

    #[test]
    fn compute_references_must_fit_the_rrd_index_field() {
        let mut spec = create_spec();
        spec.data_sources.clear();
        for index in 0..=i16::MAX as usize + 1 {
            spec.data_sources.push(DataSourceSpec::input(
                format!("d{index}"),
                DsType::Gauge,
                600,
                None,
                None,
            ));
        }
        spec.data_sources.push(DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::DataSource(format!(
                "d{}",
                i16::MAX as usize + 1
            ))],
        ));
        assert!(matches!(
            spec.validate(),
            Err(Error::InvalidSpec(ref message)) if message.contains("on-disk DS index range")
        ));
        *spec.data_sources.last_mut().unwrap() = DataSourceSpec::compute(
            "derived",
            vec![ComputeExpression::DataSource(format!("d{}", i16::MAX))],
        );
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn supported_ds_types_pass_validation() {
        for variant in [
            DsType::Gauge,
            DsType::Derive,
            DsType::Absolute,
            DsType::Counter,
            DsType::DCounter,
            DsType::DDerive,
        ] {
            let spec = ds_with_type("value", variant);
            assert!(
                spec.validate().is_ok(),
                "{} should be supported",
                variant.as_str()
            );
        }
        assert!(DsType::Compute.is_supported());
    }

    #[test]
    fn ds_heartbeat_must_be_positive() {
        let spec = DataSourceSpec::input("value", DsType::Gauge, 0, None, None);
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    #[test]
    #[cfg(target_pointer_width = "32")]
    fn heartbeat_above_the_native_ulong_range_is_rejected_on_32_bit() {
        let mut spec =
            DataSourceSpec::input("value", DsType::Gauge, u64::from(u32::MAX) + 1, None, None);
        let err = spec.validate().unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref msg) if msg.contains("heartbeat") && msg.contains("native unsigned long")),
            "got {err:?}"
        );
        spec = DataSourceSpec::input("value", DsType::Gauge, u64::from(u32::MAX), None, None);
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn ds_bounds_must_be_ordered_and_not_nan() {
        let mut spec = DataSourceSpec::input("value", DsType::Gauge, 600, Some(f64::NAN), None);
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec = DataSourceSpec::input("value", DsType::Gauge, 600, Some(10.0), Some(5.0));
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec = DataSourceSpec::input("value", DsType::Gauge, 600, Some(10.0), Some(10.0));
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec = DataSourceSpec::input("value", DsType::Gauge, 600, Some(10.0), Some(20.0));
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn rra_xff_must_be_in_zero_one() {
        let mut spec = rra();
        spec.xff = -0.1;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.xff = 1.0;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.xff = 0.0;
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn rra_counts_must_be_positive() {
        let mut spec = rra();
        spec.pdp_per_cdp = 0;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.pdp_per_cdp = 1;
        spec.rows = 0;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    #[test]
    fn create_spec_accepts_timestamp_now() {
        // Covers the `Timestamp::Now` branch of the start validation.
        let mut spec = create_spec();
        spec.start = Timestamp::Now;
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn create_spec_requires_step_ds_and_archives() {
        let mut spec = create_spec();
        spec.step = 0;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.step = 10;
        spec.data_sources.clear();
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.data_sources = vec![ds("value")];
        spec.archives.clear();
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    // 64-bit only: on 32-bit targets the native-ulong check already rejects
    // anything above u32::MAX, which is far below i64::MAX (CA-13).
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn step_above_i64_max_is_rejected() {
        let mut spec = create_spec();
        spec.step = i64::MAX as u64 + 1;
        let err = spec.validate().unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref msg) if msg.contains("i64::MAX")),
            "got {err:?}"
        );
        // Boundary: exactly i64::MAX stays accepted.
        spec.step = i64::MAX as u64;
        assert!(spec.validate().is_ok());
    }

    #[test]
    fn create_spec_rejects_duplicate_ds_names() {
        let mut spec = create_spec();
        spec.data_sources.push(ds("value"));
        let err = spec.validate().unwrap_err();
        assert!(matches!(err, Error::DuplicateDataSource(_)));
    }

    #[test]
    fn cf_from_str_accepts_rrd_file_names() {
        assert_eq!(
            "AVERAGE".parse::<ConsolidationFunction>().unwrap(),
            ConsolidationFunction::Average
        );
        assert_eq!(
            "MAX".parse::<ConsolidationFunction>().unwrap(),
            ConsolidationFunction::Maximum
        );
        assert_eq!(
            "MIN".parse::<ConsolidationFunction>().unwrap(),
            ConsolidationFunction::Minimum
        );
        assert_eq!(
            "LAST".parse::<ConsolidationFunction>().unwrap(),
            ConsolidationFunction::Last
        );
        // Rejected by the rrdtool oracle ("Unrecognized consolidation function")
        for bad in ["FOO", "MAXIMUM", "MINIMUM", "average"] {
            assert!(
                matches!(
                    bad.parse::<ConsolidationFunction>(),
                    Err(Error::InvalidSpec(_))
                ),
                "cf {bad:?}"
            );
        }
    }

    #[test]
    fn rra_xff_nan_is_rejected() {
        // The rrdtool oracle accepts NaN here, but a NaN xff has no valid
        // semantics: we deliberately reject it (documented divergence).
        let mut spec = rra();
        spec.xff = f64::NAN;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    #[test]
    fn archive_data_size_must_not_overflow() {
        // rows * ds_cnt * 8 overflows u64 with a single DS.
        // The accepted boundary just below MAX_FILE_SIZE is covered by
        // `create_spec_accepts_total_size_just_below_max_file_size` (P64 A10/TA-6).
        let mut spec = create_spec();
        spec.archives[0].rows = u64::MAX;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    // Only reachable on 64-bit targets: on 32-bit, rows is bounded by the
    // native ulong range (u32::MAX), so two archives can never overflow u64.
    #[cfg(target_pointer_width = "64")]
    #[test]
    fn two_archives_whose_data_sizes_sum_past_u64_max_are_rejected() {
        let mut spec = create_spec();
        spec.archives[0].rows = u64::MAX / 8;
        spec.archives.push(rra());
        spec.archives[1].rows = u64::MAX / 8;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    // 32-bit-only path (docs/testing-strategy.md): covered by the armhf docker tests (P62).
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn rows_above_the_native_ulong_range_are_rejected_on_32_bit() {
        let mut spec = create_spec();
        spec.archives[0].rows = u64::from(u32::MAX) + 1;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    // 32-bit-only (P34): rows = u32::MAX passes the fits_ulong and u64 data
    // size checks, but the total file size (~34 GiB) exceeds the 32-bit
    // usize range, so compute_layout returns None and validate rejects with
    // InvalidSpec. This covers the ok_or_else branch of compute_layout in
    // CreateSpec::validate on the 32-bit target (docs/testing-strategy.md).
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn rows_at_native_max_overflows_layout_on_32_bit() {
        let mut spec = create_spec();
        spec.archives[0].rows = u64::from(u32::MAX);
        let err = spec.validate().unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref msg) if msg.contains("overflows")),
            "got {err:?}"
        );
    }

    // 32-bit-only paths (docs/testing-strategy.md): step/start/pdp_per_cdp above the native
    // range are rejected; covered by the i686/armhf coverage runs (P62).
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn step_start_and_pdp_per_cdp_above_the_native_range_are_rejected_on_32_bit() {
        let mut spec = create_spec();
        spec.step = u64::from(u32::MAX) + 1;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.step = 10;
        spec.start = Timestamp::At(i64::from(i32::MAX) + 1);
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
        spec.start = Timestamp::At(0);
        spec.archives[0].pdp_per_cdp = u64::from(u32::MAX) + 1;
        assert!(matches!(spec.validate(), Err(Error::InvalidSpec(_))));
    }

    #[test]
    fn native_long_and_time_t_range_helpers_are_size_checked() {
        // Exercised with explicit sizes so the 32-bit rule is tested on every host.
        assert!(crate::fits_ulong(u64::MAX, 8));
        assert!(crate::fits_ulong(u32::MAX as u64, 4));
        assert!(!crate::fits_ulong(u32::MAX as u64 + 1, 4));
        assert!(crate::fits_time_t(i64::MAX, 8));
        assert!(crate::fits_time_t(i64::from(i32::MAX), 4));
        assert!(!crate::fits_time_t(i64::from(i32::MAX) + 1, 4));
        assert!(!crate::fits_time_t(i64::from(i32::MIN) - 1, 4));
    }

    #[test]
    fn update_value_and_timestamp_are_plain_data() {
        assert_eq!(UpdateValue::Value(1.5), UpdateValue::Value(1.5));
        assert_ne!(UpdateValue::Value(1.5), UpdateValue::Unknown);
        assert_eq!(Timestamp::Now, Timestamp::Now);
        assert_eq!(Timestamp::At(42), Timestamp::At(42));
    }

    #[test]
    fn create_spec_rejects_total_size_above_max_file_size() {
        // P34: a spec whose computed total file size exceeds MAX_FILE_SIZE
        // is rejected during validation.
        let mut spec = create_spec();
        // With 1 DS, 1 RRA: total = header + rows * 8. Force rows so that
        // total > MAX_FILE_SIZE (1 GiB).
        spec.archives[0].rows = MAX_FILE_SIZE / 8 + 1;
        let err = spec.validate().unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref msg) if msg.contains("exceeds the maximum")),
            "got {err:?}"
        );
    }

    #[test]
    fn create_spec_accepts_total_size_just_below_max_file_size() {
        // Boundary: the largest rows value that keeps total <= MAX_FILE_SIZE
        // passes validation.
        let mut spec = create_spec();
        let header = crate::format::compute_layout(1, 1, &[0]).unwrap().total_len as u64;
        let max_rows = (MAX_FILE_SIZE - header) / 8;
        spec.archives[0].rows = max_rows;
        assert!(spec.validate().is_ok());
    }
}
