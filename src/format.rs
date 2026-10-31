//! Private Rust model of the RRD file format, version `0003` (ADR-002).
//!
//! Layout reference: `prompt-context/INVENTAIRE_P00.md` §2 (the fields actually
//! read by the target consumer `javascriptrrd`) and the `rrdcreate`
//! documentation. The format reuses the native C memory layout (ADR-007):
//! native `unsigned long` / `time_t` sizes, per-field alignment and
//! little-endian byte order (big-endian hosts are rejected at compile time in
//! `lib.rs`).
//!
//! File layout, in order:
//! `magic + version + float_cookie` (`stat_head` prefix), `stat_head`,
//! `ds_def[ds_cnt]`, `rra_def[rra_cnt]`, `live_head`, `pdp_prep[ds_cnt]`,
//! `cdp_prep[ds_cnt * rra_cnt]`, `rra_ptr[rra_cnt]`, then the data ring
//! buffers (`rows * ds_cnt` doubles per RRA).

use std::fmt;
use std::io::{self, Write};

/// RRD file magic (4 bytes: `RRD` + NUL).
pub const RRD_MAGIC: [u8; 4] = *b"RRD\0";

/// RRD format version written by this crate (ADR-002): 4 characters + NUL.
pub const RRD_VERSION: [u8; 5] = *b"0003\0";

/// RRD format magic float. Readers (rrdtool, javascriptrrd) use it to detect
/// the native integer size and the file endianness.
pub const FLOAT_COOKIE: f64 = 8.642135e+130;

/// Size in bytes of a native C `unsigned long` on the compilation target.
/// The RRD format reuses the native C layout (ADR-007): 8 bytes on x86_64/arm64,
/// 4 bytes on armhf.
#[cfg(target_pointer_width = "64")]
pub const ULONG_SIZE: usize = 8;
/// Size in bytes of a native C `unsigned long` on the compilation target (32-bit).
#[cfg(target_pointer_width = "32")]
pub const ULONG_SIZE: usize = 4;

/// Alignment of a native C `unsigned long` on the target.
#[cfg(target_pointer_width = "64")]
pub(crate) const ULONG_ALIGN: usize = 8;
/// Alignment of a native C `unsigned long` on the target (32-bit).
#[cfg(target_pointer_width = "32")]
pub(crate) const ULONG_ALIGN: usize = 4;

/// On Linux, C `time_t` has the same size/alignment as `long`.
pub(crate) const TIME_T_SIZE: usize = ULONG_SIZE;
pub(crate) const TIME_T_ALIGN: usize = ULONG_ALIGN;

/// Alignment of a native C `double` on the target (8 on x86_64, arm64 and armhf EABI).
pub(crate) const DOUBLE_ALIGN: usize = std::mem::align_of::<f64>();
/// Size in bytes of a native C `double`.
pub(crate) const DOUBLE_SIZE: usize = std::mem::size_of::<f64>();

/// Number of `par[10]` doubles in each header structure.
pub(crate) const PAR_COUNT: usize = 10;

/// Fixed length of a DS name (`ds_nam[20]`).
pub(crate) const DS_NAM_LEN: usize = 20;
/// Fixed length of a DS type (`dst[20]`).
pub(crate) const DST_LEN: usize = 20;
/// Fixed length of a CF name (`cf_nam[20]`).
pub(crate) const CF_NAM_LEN: usize = 20;
/// Fixed length of `last_ds[30]` in `pdp_prep`.
pub(crate) const LAST_DS_LEN: usize = 30;

/// Rounds `v` up to a multiple of `align` (C struct padding rule).
pub(crate) const fn align_up(v: usize, align: usize) -> usize {
    v.div_ceil(align) * align
}

/// Encodes `v` as a little-endian native `unsigned long` of `size` bytes.
/// Returns `None` if `v` does not fit in `size` bytes.
pub(crate) fn encode_ulong(v: u64, size: usize) -> Option<Vec<u8>> {
    match size {
        8 => Some(v.to_le_bytes().to_vec()),
        4 => u32::try_from(v).ok().map(|x| x.to_le_bytes().to_vec()),
        _ => None,
    }
}

/// Decodes a little-endian native `unsigned long` (4 or 8 bytes).
/// Returns `None` for any other length.
pub(crate) fn decode_ulong(bytes: &[u8]) -> Option<u64> {
    match bytes.len() {
        8 | 4 => {
            let mut acc = 0u64;
            for (i, &b) in bytes.iter().enumerate() {
                acc |= u64::from(b) << (8 * i);
            }
            Some(acc)
        }
        _ => None,
    }
}

/// Encodes `v` as a little-endian native `time_t` of `size` bytes (two's
/// complement). Returns `None` if `v` does not fit in `size` bytes.
pub(crate) fn encode_time_t(v: i64, size: usize) -> Option<Vec<u8>> {
    match size {
        8 => Some((v as u64).to_le_bytes().to_vec()),
        4 => i32::try_from(v)
            .ok()
            .map(|x| (x as u32).to_le_bytes().to_vec()),
        _ => None,
    }
}

/// Decodes a little-endian native `time_t` (4 or 8 bytes, two's complement,
/// sign-extended). Returns `None` for any other length.
pub(crate) fn decode_time_t(bytes: &[u8]) -> Option<i64> {
    match bytes.len() {
        8 | 4 => {
            let mut acc = 0u64;
            for (i, &b) in bytes.iter().enumerate() {
                acc |= u64::from(b) << (8 * i);
            }
            // Branchless sign extension: shift left then arithmetic shift right.
            let shift = 64 - bytes.len() * 8;
            Some(((acc << shift) as i64) >> shift)
        }
        _ => None,
    }
}

/// Returns true if `v` fits in a native `unsigned long` of `size` bytes.
pub(crate) fn fits_ulong(v: u64, size: usize) -> bool {
    encode_ulong(v, size).is_some()
}

/// Returns true if `v` fits in a native `time_t` of `size` bytes.
pub(crate) fn fits_time_t(v: i64, size: usize) -> bool {
    encode_time_t(v, size).is_some()
}

/// Errors produced when decoding RRD structures from bytes.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum FormatError {
    /// Not enough bytes left in the input buffer.
    UnexpectedEof {
        /// Number of bytes needed.
        needed: usize,
        /// Number of bytes actually remaining.
        remaining: usize,
    },
    /// The 4-byte magic is not `RRD\0`.
    BadMagic,
    /// The 5-byte version field is not `0003\0`.
    BadVersion([u8; 5]),
    /// The `float_cookie` double does not match [`FLOAT_COOKIE`].
    BadFloatCookie(f64),
    /// A fixed-length string field does not fit.
    StringTooLong {
        /// Length of the input string in bytes.
        len: usize,
        /// Capacity of the field in bytes.
        max: usize,
    },
}

impl fmt::Display for FormatError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            FormatError::UnexpectedEof { needed, remaining } => {
                write!(
                    f,
                    "unexpected end of file: needed {needed} bytes, {remaining} remaining"
                )
            }
            FormatError::BadMagic => write!(f, "bad RRD magic"),
            FormatError::BadVersion(v) => {
                write!(
                    f,
                    "unsupported RRD version: {:?}",
                    std::str::from_utf8(v).unwrap_or("?")
                )
            }
            FormatError::BadFloatCookie(c) => write!(f, "bad float cookie: {c}"),
            FormatError::StringTooLong { len, max } => {
                write!(f, "string too long: {len} > {max} bytes")
            }
        }
    }
}

impl std::error::Error for FormatError {}

/// Fixed-length NUL-padded C string field (`ds_nam[20]`, `dst[20]`,
/// `cf_nam[20]`, `last_ds[30]`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FixedStr<const N: usize> {
    bytes: [u8; N],
}

impl<const N: usize> FixedStr<N> {
    /// Builds a fixed string from a Rust `&str`, NUL-padding up to `N` bytes.
    /// Fails with [`FormatError::StringTooLong`] if the input is longer than `N`.
    pub(crate) fn new(s: &str) -> Result<Self, FormatError> {
        let b = s.as_bytes();
        if b.len() > N {
            return Err(FormatError::StringTooLong {
                len: b.len(),
                max: N,
            });
        }
        let mut bytes = [0u8; N];
        bytes[..b.len()].copy_from_slice(b);
        Ok(Self { bytes })
    }

    /// Wraps raw field bytes (exactly `N` bytes, as read from a file).
    pub(crate) fn from_bytes(bytes: [u8; N]) -> Self {
        Self { bytes }
    }

    /// The raw `N` bytes of the field, NUL-padded.
    pub(crate) fn as_bytes(&self) -> &[u8; N] {
        &self.bytes
    }

    /// The string content up to the first NUL byte, or `None` if it is not
    /// valid UTF-8 (a file may contain arbitrary bytes).
    pub(crate) fn as_str(&self) -> Option<&str> {
        let end = self.bytes.iter().position(|&b| b == 0).unwrap_or(N);
        std::str::from_utf8(&self.bytes[..end]).ok()
    }
}

/// Writer that tracks the current position and inserts C alignment padding
/// (the RRD format reuses the native memory layout, ADR-007).
pub(crate) struct AlignedWriter<W: Write> {
    inner: W,
    pos: usize,
}

impl<W: Write> AlignedWriter<W> {
    pub(crate) fn new(inner: W) -> Self {
        Self { inner, pos: 0 }
    }

    /// Current absolute position in bytes.
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// Returns the wrapped writer.
    pub(crate) fn into_inner(self) -> W {
        self.inner
    }

    /// Writes bytes and advances the position.
    pub(crate) fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.inner.write_all(bytes)?;
        self.pos += bytes.len();
        Ok(())
    }

    /// Inserts padding (zeros) up to the requested alignment, as a C compiler
    /// would for the next field of a `repr(C)` struct.
    pub(crate) fn pad_to(&mut self, align: usize) -> io::Result<()> {
        let rem = self.pos % align;
        if rem != 0 {
            let pad = align - rem;
            self.write_bytes(&vec![0u8; pad])?;
        }
        Ok(())
    }

    /// Writes a native `unsigned long` (little-endian, native size/alignment).
    ///
    /// Fails with `InvalidInput` if `v` does not fit in a native `unsigned
    /// long` on this target (e.g. > u32::MAX on 32-bit): silently truncating
    /// would corrupt the file layout (ADR-007).
    pub(crate) fn write_ulong(&mut self, v: u64) -> io::Result<()> {
        self.pad_to(ULONG_ALIGN)?;
        let bytes = encode_ulong(v, ULONG_SIZE).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("value {v} does not fit in a {ULONG_SIZE}-byte unsigned long"),
            )
        })?;
        self.write_bytes(&bytes)
    }

    /// Writes a native `time_t` (little-endian, native size/alignment).
    /// Fails with `InvalidInput` if `v` does not fit on this target.
    pub(crate) fn write_time_t(&mut self, v: i64) -> io::Result<()> {
        self.pad_to(TIME_T_ALIGN)?;
        let bytes = encode_time_t(v, TIME_T_SIZE).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("value {v} does not fit in a {TIME_T_SIZE}-byte time_t"),
            )
        })?;
        self.write_bytes(&bytes)
    }

    /// Writes a native `double` (little-endian, native alignment).
    pub(crate) fn write_double(&mut self, v: f64) -> io::Result<()> {
        self.pad_to(DOUBLE_ALIGN)?;
        self.write_bytes(&v.to_le_bytes())
    }

    /// Writes a `par[10]` array of doubles.
    pub(crate) fn write_par(&mut self, par: &[f64; PAR_COUNT]) -> io::Result<()> {
        for v in par {
            self.write_double(*v)?;
        }
        Ok(())
    }
}

/// Reader over a byte slice that tracks the current position and skips C
/// alignment padding, mirroring [`AlignedWriter`].
pub(crate) struct AlignedReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> AlignedReader<'a> {
    pub(crate) fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    /// Current absolute position in bytes.
    pub(crate) fn pos(&self) -> usize {
        self.pos
    }

    /// Number of bytes left in the buffer.
    pub(crate) fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    /// Reads `n` bytes and advances the position.
    pub(crate) fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], FormatError> {
        if self.remaining() < n {
            return Err(FormatError::UnexpectedEof {
                needed: n,
                remaining: self.remaining(),
            });
        }
        let s = &self.buf[self.pos..self.pos + n];
        self.pos += n;
        Ok(s)
    }

    /// Skips padding up to the requested alignment.
    pub(crate) fn pad_to(&mut self, align: usize) -> Result<(), FormatError> {
        let rem = self.pos % align;
        if rem != 0 {
            let pad = align - rem;
            self.read_bytes(pad)?;
        }
        Ok(())
    }

    /// Reads a native `unsigned long` (little-endian, native size/alignment).
    pub(crate) fn read_ulong(&mut self) -> Result<u64, FormatError> {
        self.pad_to(ULONG_ALIGN)?;
        let b = self.read_bytes(ULONG_SIZE)?;
        let mut acc = 0u64;
        for (i, &byte) in b.iter().enumerate() {
            acc |= u64::from(byte) << (8 * i);
        }
        Ok(acc)
    }

    /// Reads a native `time_t` (little-endian, native size/alignment).
    pub(crate) fn read_time_t(&mut self) -> Result<i64, FormatError> {
        self.pad_to(TIME_T_ALIGN)?;
        let b = self.read_bytes(TIME_T_SIZE)?;
        let mut acc = 0u64;
        for (i, &byte) in b.iter().enumerate() {
            acc |= u64::from(byte) << (8 * i);
        }
        let shift = 64 - b.len() * 8;
        Ok(((acc << shift) as i64) >> shift)
    }

    /// Reads a native `double` (little-endian, native alignment).
    pub(crate) fn read_double(&mut self) -> Result<f64, FormatError> {
        self.pad_to(DOUBLE_ALIGN)?;
        let b = self.read_bytes(DOUBLE_SIZE)?;
        let mut a = [0u8; DOUBLE_SIZE];
        a.copy_from_slice(b);
        Ok(f64::from_le_bytes(a))
    }

    /// Reads a `par[10]` array of doubles.
    pub(crate) fn read_par(&mut self) -> Result<[f64; PAR_COUNT], FormatError> {
        let mut par = [0.0; PAR_COUNT];
        for v in &mut par {
            *v = self.read_double()?;
        }
        Ok(par)
    }

    /// Reads a fixed-length NUL-padded string field of `N` bytes.
    pub(crate) fn read_fixed_str<const N: usize>(&mut self) -> Result<FixedStr<N>, FormatError> {
        let b = self.read_bytes(N)?;
        let mut a = [0u8; N];
        a.copy_from_slice(b);
        Ok(FixedStr::from_bytes(a))
    }
}

/// Writes the file prefix: magic, version and `float_cookie` (with alignment).
pub(crate) fn write_magic<W: Write>(w: &mut AlignedWriter<W>) -> io::Result<()> {
    w.write_bytes(&RRD_MAGIC)?;
    w.write_bytes(&RRD_VERSION)?;
    w.write_double(FLOAT_COOKIE) // implicit padding before the double
}

/// Reads and validates the file prefix: magic, version and `float_cookie`.
pub(crate) fn read_magic(r: &mut AlignedReader) -> Result<(), FormatError> {
    let magic = r.read_bytes(RRD_MAGIC.len())?;
    if magic != RRD_MAGIC.as_slice() {
        return Err(FormatError::BadMagic);
    }
    let version = r.read_bytes(RRD_VERSION.len())?;
    if version != RRD_VERSION.as_slice() {
        let mut v = [0u8; 5];
        v.copy_from_slice(version);
        return Err(FormatError::BadVersion(v));
    }
    let cookie = r.read_double()?;
    if cookie != FLOAT_COOKIE {
        return Err(FormatError::BadFloatCookie(cookie));
    }
    Ok(())
}

fn encode_with(
    f: impl FnOnce(&mut AlignedWriter<Vec<u8>>) -> io::Result<()>,
) -> io::Result<Vec<u8>> {
    let mut w = AlignedWriter::new(Vec::new());
    f(&mut w)?;
    Ok(w.into_inner())
}

fn decode_with<T>(
    buf: &[u8],
    f: impl FnOnce(&mut AlignedReader) -> Result<T, FormatError>,
) -> Result<T, FormatError> {
    let mut r = AlignedReader::new(buf);
    f(&mut r)
}

/// `stat_head` body: `ds_cnt`, `rra_cnt`, `pdp_step` (native ulongs) followed
/// by the unused `par[10]` doubles.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct StatHead {
    /// Number of data sources.
    pub ds_cnt: u64,
    /// Number of round robin archives.
    pub rra_cnt: u64,
    /// Base step in seconds (`pdp_step`).
    pub pdp_step: u64,
}

impl StatHead {
    pub(crate) const ALIGN: usize = DOUBLE_ALIGN;
    pub(crate) const ENCODED_LEN: usize =
        align_up(3 * ULONG_SIZE, DOUBLE_ALIGN) + PAR_COUNT * DOUBLE_SIZE;

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_ulong(self.ds_cnt)?;
        w.write_ulong(self.rra_cnt)?;
        w.write_ulong(self.pdp_step)?;
        w.write_par(&[0.0; PAR_COUNT])
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let ds_cnt = r.read_ulong()?;
        let rra_cnt = r.read_ulong()?;
        let pdp_step = r.read_ulong()?;
        r.read_par()?;
        Ok(Self {
            ds_cnt,
            rra_cnt,
            pdp_step,
        })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `ds_def`: one data source definition. `par[0]` = heartbeat, `par[1]` = min,
/// `par[2]` = max (NaN = unknown/`U`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DsDef {
    /// DS name (`ds_nam[20]`).
    pub name: FixedStr<DS_NAM_LEN>,
    /// DS type (`dst[20]`).
    pub dst: FixedStr<DST_LEN>,
    /// Heartbeat in seconds.
    pub heartbeat: f64,
    /// Lower bound (NaN = `U`).
    pub min: f64,
    /// Upper bound (NaN = `U`).
    pub max: f64,
}

impl DsDef {
    pub(crate) const ALIGN: usize = DOUBLE_ALIGN;
    pub(crate) const ENCODED_LEN: usize =
        align_up(DS_NAM_LEN + DST_LEN, DOUBLE_ALIGN) + PAR_COUNT * DOUBLE_SIZE;

    /// Builds a `ds_def` from strings, validating the fixed field lengths.
    pub(crate) fn new(
        name: &str,
        dst: &str,
        heartbeat: f64,
        min: f64,
        max: f64,
    ) -> Result<Self, FormatError> {
        Ok(Self {
            name: FixedStr::new(name)?,
            dst: FixedStr::new(dst)?,
            heartbeat,
            min,
            max,
        })
    }

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_bytes(self.name.as_bytes())?;
        w.write_bytes(self.dst.as_bytes())?;
        w.write_par(&[
            self.heartbeat,
            self.min,
            self.max,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
            0.0,
        ])
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let name = r.read_fixed_str::<DS_NAM_LEN>()?;
        let dst = r.read_fixed_str::<DST_LEN>()?;
        let par = r.read_par()?;
        Ok(Self {
            name,
            dst,
            heartbeat: par[0],
            min: par[1],
            max: par[2],
        })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `rra_def`: one archive definition. `row_cnt`/`pdp_cnt` are native ulongs,
/// `par[0]` = `xff`.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RraDef {
    /// Consolidation function name (`cf_nam[20]`).
    pub cf: FixedStr<CF_NAM_LEN>,
    /// Number of rows in the ring buffer.
    pub row_cnt: u64,
    /// Number of PDPs consolidated into one CDP (`steps`).
    pub pdp_cnt: u64,
    /// Fraction of unknown PDPs allowed in a consolidated point.
    pub xff: f64,
}

impl RraDef {
    pub(crate) const ALIGN: usize = DOUBLE_ALIGN;
    pub(crate) const ENCODED_LEN: usize = align_up(
        align_up(CF_NAM_LEN, ULONG_ALIGN) + 2 * ULONG_SIZE,
        DOUBLE_ALIGN,
    ) + PAR_COUNT * DOUBLE_SIZE;

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_bytes(self.cf.as_bytes())?;
        w.pad_to(ULONG_ALIGN)?;
        w.write_ulong(self.row_cnt)?;
        w.write_ulong(self.pdp_cnt)?;
        w.write_par(&[self.xff, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let cf = r.read_fixed_str::<CF_NAM_LEN>()?;
        r.pad_to(ULONG_ALIGN)?;
        let row_cnt = r.read_ulong()?;
        let pdp_cnt = r.read_ulong()?;
        let par = r.read_par()?;
        Ok(Self {
            cf,
            row_cnt,
            pdp_cnt,
            xff: par[0],
        })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `live_head` (version `0003`): `last_up` (time_t) + `last_up_usec` (long).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct LiveHead {
    /// Timestamp of the last update (seconds).
    pub last_up: i64,
    /// Microsecond part of the last update.
    pub last_up_usec: u64,
}

impl LiveHead {
    pub(crate) const ALIGN: usize = TIME_T_ALIGN;
    pub(crate) const ENCODED_LEN: usize = 2 * TIME_T_SIZE;

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_time_t(self.last_up)?;
        w.write_ulong(self.last_up_usec)
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let last_up = r.read_time_t()?;
        let last_up_usec = r.read_ulong()?;
        Ok(Self {
            last_up,
            last_up_usec,
        })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `pdp_prep`: per-DS preparation state. `last_ds[30]` holds the last raw
/// value as a string; `scratch[10]` holds the PDP accumulators (`scratch[0]` =
/// value, `scratch[1]` = unknown seconds).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct PdpPrep {
    /// Last raw value as a string (`last_ds[30]`).
    pub last_ds: FixedStr<LAST_DS_LEN>,
    /// PDP scratch values (`scratch[10]`).
    pub scratch: [f64; PAR_COUNT],
}

impl PdpPrep {
    pub(crate) const ALIGN: usize = DOUBLE_ALIGN;
    pub(crate) const ENCODED_LEN: usize =
        align_up(LAST_DS_LEN, DOUBLE_ALIGN) + PAR_COUNT * DOUBLE_SIZE;

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_bytes(self.last_ds.as_bytes())?;
        w.write_par(&self.scratch)
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let last_ds = r.read_fixed_str::<LAST_DS_LEN>()?;
        let scratch = r.read_par()?;
        Ok(Self { last_ds, scratch })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `cdp_prep`: per-(DS, RRA) consolidation preparation state (`scratch[10]`).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct CdpPrep {
    /// CDP scratch values (`scratch[10]`).
    pub scratch: [f64; PAR_COUNT],
}

impl CdpPrep {
    pub(crate) const ALIGN: usize = DOUBLE_ALIGN;
    pub(crate) const ENCODED_LEN: usize = PAR_COUNT * DOUBLE_SIZE;

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_par(&self.scratch)
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let scratch = r.read_par()?;
        Ok(Self { scratch })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `rra_ptr`: circular pointer of one archive (`cur_row`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct RraPtr {
    /// Current row index in the ring buffer.
    pub cur_row: u64,
}

impl RraPtr {
    pub(crate) const ALIGN: usize = ULONG_ALIGN;
    pub(crate) const ENCODED_LEN: usize = ULONG_SIZE;

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> io::Result<()> {
        w.pad_to(Self::ALIGN)?;
        w.write_ulong(self.cur_row)
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let cur_row = r.read_ulong()?;
        Ok(Self { cur_row })
    }

    pub(crate) fn encode(&self) -> io::Result<Vec<u8>> {
        encode_with(|w| self.write_to(w))
    }

    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// Absolute offsets of every section of an RRD file, plus its total size.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FileLayout {
    /// Offset of `ds_def[ds_cnt]`.
    pub ds_def_off: usize,
    /// Offset of `rra_def[rra_cnt]`.
    pub rra_def_off: usize,
    /// Offset of `live_head`.
    pub live_head_off: usize,
    /// Offset of `pdp_prep[ds_cnt]`.
    pub pdp_prep_off: usize,
    /// Offset of `cdp_prep[ds_cnt * rra_cnt]`.
    pub cdp_prep_off: usize,
    /// Offset of `rra_ptr[rra_cnt]`.
    pub rra_ptr_off: usize,
    /// Offset of the data ring buffers.
    pub data_off: usize,
    /// Total file size in bytes.
    pub total_len: usize,
}

fn align_up_u64(v: u64, align: u64) -> Option<u64> {
    let rem = v % align;
    if rem == 0 {
        Some(v)
    } else {
        v.checked_add(align - rem)
    }
}

/// Computes the absolute offset of every section of an RRD file for the given
/// dimensions, applying the same C alignment rules as the writers.
/// Returns `None` if any offset or the total size overflows.
pub(crate) fn compute_layout(ds_cnt: u64, rra_cnt: u64, rows: &[u64]) -> Option<FileLayout> {
    // All arithmetic in u64 with checked operations; conversion to usize at
    // the end (on 32-bit targets the `try_from` failure path is the guard
    // against offsets that do not fit in a 32-bit usize, ADR-007/ADR-009).
    let mut pos = 0u64;
    pos = pos.checked_add((RRD_MAGIC.len() + RRD_VERSION.len()) as u64)?;
    pos = align_up_u64(pos, DOUBLE_ALIGN as u64)?.checked_add(DOUBLE_SIZE as u64)?;
    pos = align_up_u64(pos, StatHead::ALIGN as u64)?.checked_add(StatHead::ENCODED_LEN as u64)?;
    let ds_def_off = pos;
    pos = pos.checked_add(ds_cnt.checked_mul(DsDef::ENCODED_LEN as u64)?)?;
    let rra_def_off = pos;
    pos = pos.checked_add(rra_cnt.checked_mul(RraDef::ENCODED_LEN as u64)?)?;
    let live_head_off = align_up_u64(pos, LiveHead::ALIGN as u64)?;
    pos = live_head_off.checked_add(LiveHead::ENCODED_LEN as u64)?;
    let pdp_prep_off = pos;
    pos = pos.checked_add(ds_cnt.checked_mul(PdpPrep::ENCODED_LEN as u64)?)?;
    let cdp_prep_off = pos;
    let cdp_cnt = ds_cnt.checked_mul(rra_cnt)?;
    let cdp_bytes = cdp_cnt.checked_mul(CdpPrep::ENCODED_LEN as u64)?;
    pos = pos.checked_add(cdp_bytes)?;
    let rra_ptr_off = align_up_u64(pos, RraPtr::ALIGN as u64)?;
    pos = rra_ptr_off.checked_add(rra_cnt.checked_mul(RraPtr::ENCODED_LEN as u64)?)?;
    let data_off = align_up_u64(pos, DOUBLE_ALIGN as u64)?;
    let mut data = 0u64;
    for &r in rows {
        data = data.checked_add(r.checked_mul(ds_cnt)?.checked_mul(DOUBLE_SIZE as u64)?)?;
    }
    let total_len = data_off.checked_add(data)?;
    Some(FileLayout {
        ds_def_off: usize::try_from(ds_def_off).ok()?,
        rra_def_off: usize::try_from(rra_def_off).ok()?,
        live_head_off: usize::try_from(live_head_off).ok()?,
        pdp_prep_off: usize::try_from(pdp_prep_off).ok()?,
        cdp_prep_off: usize::try_from(cdp_prep_off).ok()?,
        rra_ptr_off: usize::try_from(rra_ptr_off).ok()?,
        data_off: usize::try_from(data_off).ok()?,
        total_len: usize::try_from(total_len).ok()?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn align_up_rounds_to_multiple() {
        assert_eq!(align_up(0, 8), 0);
        assert_eq!(align_up(1, 8), 8);
        assert_eq!(align_up(8, 8), 8);
        assert_eq!(align_up(9, 4), 12);
    }

    #[test]
    fn encode_decode_ulong_round_trip() {
        assert_eq!(decode_ulong(&encode_ulong(42, 8).unwrap()).unwrap(), 42);
        assert_eq!(
            decode_ulong(&encode_ulong(u64::MAX, 8).unwrap()).unwrap(),
            u64::MAX
        );
        assert_eq!(
            decode_ulong(&encode_ulong(u64::from(u32::MAX), 4).unwrap()).unwrap(),
            u64::from(u32::MAX)
        );
        assert_eq!(encode_ulong(42, 8).unwrap(), 42u64.to_le_bytes().to_vec());
        assert_eq!(encode_ulong(42, 4).unwrap(), 42u32.to_le_bytes().to_vec());
    }

    #[test]
    fn encode_ulong_rejects_out_of_range_and_bad_sizes() {
        // 32-bit size: anything above u32::MAX must be rejected, not truncated.
        assert!(encode_ulong(u64::from(u32::MAX) + 1, 4).is_none());
        assert!(encode_ulong(u64::MAX, 4).is_none());
        // Unsupported sizes are rejected too.
        assert!(encode_ulong(0, 3).is_none());
        assert!(encode_ulong(0, 0).is_none());
    }

    #[test]
    fn decode_ulong_rejects_bad_lengths() {
        assert!(decode_ulong(&[]).is_none());
        assert!(decode_ulong(&[0u8; 3]).is_none());
        assert!(decode_ulong(&[0u8; 5]).is_none());
        assert!(decode_ulong(&[0u8; 16]).is_none());
    }

    #[test]
    fn encode_decode_time_t_round_trip() {
        for v in [0i64, -1, 42, i64::MAX, i64::MIN] {
            assert_eq!(decode_time_t(&encode_time_t(v, 8).unwrap()).unwrap(), v);
        }
        for v in [0i64, -1, i64::from(i32::MAX), i64::from(i32::MIN)] {
            assert_eq!(decode_time_t(&encode_time_t(v, 4).unwrap()).unwrap(), v);
        }
        assert_eq!(
            encode_time_t(-1, 8).unwrap(),
            (-1i64 as u64).to_le_bytes().to_vec()
        );
        assert_eq!(
            encode_time_t(i64::from(i32::MIN), 4).unwrap(),
            (i32::MIN as u32).to_le_bytes().to_vec()
        );
    }

    #[test]
    fn encode_time_t_rejects_out_of_range_and_bad_sizes() {
        assert!(encode_time_t(i64::from(i32::MAX) + 1, 4).is_none());
        assert!(encode_time_t(i64::from(i32::MIN) - 1, 4).is_none());
        assert!(encode_time_t(0, 2).is_none());
    }

    #[test]
    fn decode_time_t_rejects_bad_lengths() {
        assert!(decode_time_t(&[]).is_none());
        assert!(decode_time_t(&[0u8; 7]).is_none());
    }

    #[test]
    fn fits_helpers_match_the_requested_native_size() {
        // Exercised with explicit sizes so the 32-bit rule is tested on every host.
        assert!(fits_ulong(u64::MAX, 8));
        assert!(fits_ulong(u64::from(u32::MAX), 4));
        assert!(!fits_ulong(u64::from(u32::MAX) + 1, 4));
        assert!(fits_time_t(i64::MAX, 8));
        assert!(fits_time_t(i64::from(i32::MAX), 4));
        assert!(!fits_time_t(i64::from(i32::MAX) + 1, 4));
        assert!(!fits_time_t(i64::from(i32::MIN) - 1, 4));
    }

    #[test]
    fn fixed_str_pads_with_nul() {
        let s = FixedStr::<5>::new("ab").unwrap();
        assert_eq!(s.as_bytes(), b"ab\0\0\0");
        assert_eq!(s.as_str(), Some("ab"));
    }

    #[test]
    fn fixed_str_accepts_exact_length_and_empty() {
        let s = FixedStr::<20>::new(&"x".repeat(20)).unwrap();
        assert_eq!(s.as_bytes(), &[b'x'; 20]);
        assert_eq!(s.as_str(), Some("x".repeat(20).as_str()));
        let empty = FixedStr::<20>::new("").unwrap();
        assert_eq!(empty.as_bytes(), &[0u8; 20]);
        assert_eq!(empty.as_str(), Some(""));
    }

    #[test]
    fn fixed_str_rejects_too_long_input() {
        let err = FixedStr::<20>::new(&"x".repeat(21)).unwrap_err();
        assert_eq!(err, FormatError::StringTooLong { len: 21, max: 20 });
    }

    #[test]
    fn fixed_str_as_str_is_none_on_invalid_utf8() {
        let s = FixedStr::<4>::from_bytes([0xFF, b'a', 0, 0]);
        assert_eq!(s.as_str(), None);
        assert_eq!(&s.as_bytes()[..2], &[0xFF, b'a']);
    }

    #[test]
    fn writer_tracks_position_and_pads() {
        let mut w = AlignedWriter::new(Vec::new());
        w.write_bytes(&[1, 2, 3]).unwrap();
        assert_eq!(w.pos(), 3);
        w.pad_to(8).unwrap();
        assert_eq!(w.pos(), 8);
        assert_eq!(w.into_inner(), vec![1, 2, 3, 0, 0, 0, 0, 0]);
    }

    #[test]
    fn writer_pad_to_is_noop_when_aligned() {
        let mut w = AlignedWriter::new(Vec::new());
        w.pad_to(8).unwrap();
        assert_eq!(w.pos(), 0);
        w.write_bytes(&[0u8; 8]).unwrap();
        w.pad_to(8).unwrap();
        assert_eq!(w.pos(), 8);
    }

    #[test]
    fn writer_write_ulong_uses_native_size_and_alignment() {
        let mut w = AlignedWriter::new(Vec::new());
        w.write_bytes(&[0xAA]).unwrap(); // pos = 1
                                         // Largest value that fits a native unsigned long on this target.
        let max = u64::MAX >> (64 - 8 * ULONG_SIZE);
        w.write_ulong(max).unwrap();
        let pad = ULONG_ALIGN - 1;
        assert_eq!(w.pos(), 1 + pad + ULONG_SIZE);
        let buf = w.into_inner();
        assert_eq!(buf[0], 0xAA);
        assert_eq!(&buf[1 + pad..], &max.to_le_bytes()[..ULONG_SIZE]);
    }

    // 32-bit-only paths (ADR-009/ADR-012): exercised on armhf by the
    // multi-arch docker tests (P62), not runnable on a 64-bit host.
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn writer_write_ulong_rejects_values_above_the_native_range_on_32_bit() {
        let mut w = AlignedWriter::new(Vec::new());
        let err = w.write_ulong(u64::from(u32::MAX) + 1).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn writer_write_time_t_rejects_values_above_the_native_range_on_32_bit() {
        let mut w = AlignedWriter::new(Vec::new());
        let err = w.write_time_t(i64::from(i32::MAX) + 1).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
        let err = w.write_time_t(i64::from(i32::MIN) - 1).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::InvalidInput);
    }

    #[test]
    fn writer_write_time_t_and_double() {
        let mut w = AlignedWriter::new(Vec::new());
        w.write_time_t(-2).unwrap();
        w.write_double(1.5).unwrap();
        let buf = w.into_inner();
        // The double is aligned on DOUBLE_ALIGN after the time_t (padding on
        // 32-bit targets where TIME_T_SIZE < DOUBLE_ALIGN).
        let dbl_off = align_up(TIME_T_SIZE, DOUBLE_ALIGN);
        assert_eq!(buf.len(), dbl_off + DOUBLE_SIZE);
        assert_eq!(
            &buf[..TIME_T_SIZE],
            &(-2i64 as u64).to_le_bytes()[..TIME_T_SIZE]
        );
        assert_eq!(&buf[dbl_off..dbl_off + DOUBLE_SIZE], &1.5f64.to_le_bytes());
    }

    #[test]
    fn writer_write_par_writes_ten_doubles() {
        let mut w = AlignedWriter::new(Vec::new());
        let par = [1.0, 2.0, 3.0, 4.0, 5.0, 6.0, 7.0, 8.0, 9.0, 10.0];
        w.write_par(&par).unwrap();
        let buf = w.into_inner();
        assert_eq!(buf.len(), PAR_COUNT * DOUBLE_SIZE);
        for (i, v) in par.iter().enumerate() {
            assert_eq!(&buf[i * 8..(i + 1) * 8], &v.to_le_bytes());
        }
    }

    #[test]
    fn reader_reads_back_what_writer_wrote() {
        let mut w = AlignedWriter::new(Vec::new());
        w.write_bytes(b"abc").unwrap();
        w.write_ulong(0xDEAD_BEEF).unwrap();
        w.write_time_t(-7).unwrap();
        w.write_double(2.5).unwrap();
        let buf = w.into_inner();
        let mut r = AlignedReader::new(&buf);
        assert_eq!(r.read_bytes(3).unwrap(), b"abc");
        assert_eq!(r.read_ulong().unwrap(), 0xDEAD_BEEF);
        assert_eq!(r.read_time_t().unwrap(), -7);
        assert_eq!(r.read_double().unwrap(), 2.5);
        assert_eq!(r.pos(), buf.len());
        assert_eq!(r.remaining(), 0);
    }

    #[test]
    fn reader_reports_unexpected_eof() {
        let buf = [0u8; 3];
        let mut r = AlignedReader::new(&buf);
        let err = r.read_bytes(4).unwrap_err();
        assert_eq!(
            err,
            FormatError::UnexpectedEof {
                needed: 4,
                remaining: 3
            }
        );
    }

    #[test]
    fn reader_pad_to_consumes_padding() {
        let buf = [0u8; 8];
        let mut r = AlignedReader::new(&buf);
        r.read_bytes(1).unwrap();
        r.pad_to(8).unwrap();
        assert_eq!(r.pos(), 8);
        // pad_to on an aligned position is a no-op
        r.pad_to(8).unwrap();
        assert_eq!(r.pos(), 8);
    }

    #[test]
    fn reader_read_par_round_trip() {
        let par = [0.5, f64::NAN, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
        let mut w = AlignedWriter::new(Vec::new());
        w.write_par(&par).unwrap();
        let buf = w.into_inner();
        let mut r = AlignedReader::new(&buf);
        let back = r.read_par().unwrap();
        assert_eq!(back[0], 0.5);
        assert!(back[1].is_nan());
        assert_eq!(&back[2..], &[0.0; 8]);
    }

    #[test]
    fn reader_read_fixed_str_round_trip() {
        let s = FixedStr::<6>::new("hello").unwrap();
        let mut w = AlignedWriter::new(Vec::new());
        w.write_bytes(s.as_bytes()).unwrap();
        let buf = w.into_inner();
        let mut r = AlignedReader::new(&buf);
        let back = r.read_fixed_str::<6>().unwrap();
        assert_eq!(back, s);
        assert_eq!(back.as_str(), Some("hello"));
    }

    #[test]
    fn magic_round_trip_and_expected_bytes() {
        let mut w = AlignedWriter::new(Vec::new());
        write_magic(&mut w).unwrap();
        let buf = w.into_inner();
        assert_eq!(&buf[0..4], b"RRD\0");
        assert_eq!(&buf[4..9], b"0003\0");
        let cookie_off = align_up(9, DOUBLE_ALIGN);
        assert_eq!(
            &buf[cookie_off..cookie_off + 8],
            &FLOAT_COOKIE.to_le_bytes()
        );
        let mut r = AlignedReader::new(&buf);
        read_magic(&mut r).unwrap();
        assert_eq!(r.pos(), cookie_off + 8);
    }

    #[test]
    fn read_magic_rejects_bad_magic() {
        let mut buf = Vec::new();
        buf.extend_from_slice(b"XXX\0");
        buf.extend_from_slice(&RRD_VERSION);
        buf.extend_from_slice(&[0u8; 16]);
        let mut r = AlignedReader::new(&buf);
        assert!(matches!(read_magic(&mut r), Err(FormatError::BadMagic)));
    }

    #[test]
    fn read_magic_rejects_bad_version() {
        let mut buf = Vec::new();
        buf.extend_from_slice(&RRD_MAGIC);
        buf.extend_from_slice(b"0004\0");
        buf.extend_from_slice(&[0u8; 16]);
        let mut r = AlignedReader::new(&buf);
        match read_magic(&mut r) {
            Err(FormatError::BadVersion(v)) => assert_eq!(&v, b"0004\0"),
            other => panic!("expected BadVersion, got {other:?}"),
        }
    }

    #[test]
    fn read_magic_rejects_bad_cookie() {
        let mut w = AlignedWriter::new(Vec::new());
        w.write_bytes(&RRD_MAGIC).unwrap();
        w.write_bytes(&RRD_VERSION).unwrap();
        w.write_double(1.0).unwrap();
        let buf = w.into_inner();
        let mut r = AlignedReader::new(&buf);
        match read_magic(&mut r) {
            Err(FormatError::BadFloatCookie(c)) => assert_eq!(c, 1.0),
            other => panic!("expected BadFloatCookie, got {other:?}"),
        }
    }

    #[test]
    fn read_magic_reports_eof_on_truncated_file() {
        let mut r = AlignedReader::new(b"RR");
        assert!(matches!(
            read_magic(&mut r),
            Err(FormatError::UnexpectedEof { .. })
        ));
    }

    #[test]
    fn stat_head_round_trip() {
        let h = StatHead {
            ds_cnt: 2,
            rra_cnt: 5,
            pdp_step: 10,
        };
        let bytes = h.encode().unwrap();
        assert_eq!(bytes.len(), StatHead::ENCODED_LEN);
        let back = StatHead::decode(&bytes).unwrap();
        assert_eq!(back, h);
    }

    #[test]
    fn stat_head_stores_ulongs_then_par() {
        let h = StatHead {
            ds_cnt: 1,
            rra_cnt: 2,
            pdp_step: 300,
        };
        let bytes = h.encode().unwrap();
        assert_eq!(&bytes[0..ULONG_SIZE], &1u64.to_le_bytes()[..ULONG_SIZE]);
        assert_eq!(
            &bytes[ULONG_SIZE..2 * ULONG_SIZE],
            &2u64.to_le_bytes()[..ULONG_SIZE]
        );
        assert_eq!(
            &bytes[2 * ULONG_SIZE..3 * ULONG_SIZE],
            &300u64.to_le_bytes()[..ULONG_SIZE]
        );
    }

    #[test]
    fn ds_def_round_trip() {
        let d = DsDef::new("cpu", "GAUGE", 600.0, f64::NAN, f64::NAN).unwrap();
        let bytes = d.encode().unwrap();
        assert_eq!(bytes.len(), DsDef::ENCODED_LEN);
        assert_eq!(
            &bytes[0..DS_NAM_LEN],
            b"cpu\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"
        );
        assert_eq!(
            &bytes[DS_NAM_LEN..DS_NAM_LEN + DST_LEN],
            b"GAUGE\0\0\0\0\0\0\0\0\0\0\0\0\0\0\0"
        );
        let back = DsDef::decode(&bytes).unwrap();
        assert_eq!(back.name.as_str(), Some("cpu"));
        assert_eq!(back.dst.as_str(), Some("GAUGE"));
        assert_eq!(back.heartbeat, 600.0);
        assert!(back.min.is_nan());
        assert!(back.max.is_nan());
    }

    #[test]
    fn ds_def_rejects_too_long_name() {
        let err = DsDef::new(&"x".repeat(DS_NAM_LEN + 1), "GAUGE", 600.0, 0.0, 1.0).unwrap_err();
        assert!(matches!(err, FormatError::StringTooLong { .. }));
    }

    #[test]
    fn ds_def_decode_reports_eof_on_short_buffer() {
        assert!(matches!(
            DsDef::decode(&[0u8; 10]),
            Err(FormatError::UnexpectedEof { .. })
        ));
    }

    #[test]
    fn rra_def_round_trip() {
        let r = RraDef {
            cf: FixedStr::new("AVERAGE").unwrap(),
            row_cnt: 8640,
            pdp_cnt: 1,
            xff: 0.5,
        };
        let bytes = r.encode().unwrap();
        assert_eq!(bytes.len(), RraDef::ENCODED_LEN);
        assert_eq!(&bytes[0..CF_NAM_LEN], b"AVERAGE\0\0\0\0\0\0\0\0\0\0\0\0\0");
        let back = RraDef::decode(&bytes).unwrap();
        assert_eq!(back.cf.as_str(), Some("AVERAGE"));
        assert_eq!(back.row_cnt, 8640);
        assert_eq!(back.pdp_cnt, 1);
        assert_eq!(back.xff, 0.5);
    }

    #[test]
    fn live_head_round_trip() {
        let l = LiveHead {
            last_up: 1_700_000_000,
            last_up_usec: 123_456,
        };
        let bytes = l.encode().unwrap();
        assert_eq!(bytes.len(), LiveHead::ENCODED_LEN);
        let back = LiveHead::decode(&bytes).unwrap();
        assert_eq!(back, l);
        // Negative timestamps round-trip too (time_t is signed).
        let l = LiveHead {
            last_up: -1,
            last_up_usec: 0,
        };
        assert_eq!(LiveHead::decode(&l.encode().unwrap()).unwrap().last_up, -1);
    }

    #[test]
    fn pdp_prep_round_trip() {
        let p = PdpPrep {
            last_ds: FixedStr::new("42").unwrap(),
            scratch: [1.0, 2.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let bytes = p.encode().unwrap();
        assert_eq!(bytes.len(), PdpPrep::ENCODED_LEN);
        let back = PdpPrep::decode(&bytes).unwrap();
        assert_eq!(back.last_ds.as_str(), Some("42"));
        assert_eq!(back.scratch[0], 1.0);
        assert_eq!(back.scratch[1], 2.0);
        assert_eq!(&back.scratch[2..], &[0.0; 8]);
    }

    #[test]
    fn cdp_prep_round_trip() {
        let c = CdpPrep {
            scratch: [3.0, f64::NAN, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let bytes = c.encode().unwrap();
        assert_eq!(bytes.len(), CdpPrep::ENCODED_LEN);
        let back = CdpPrep::decode(&bytes).unwrap();
        assert_eq!(back.scratch[0], 3.0);
        assert!(back.scratch[1].is_nan());
    }

    #[test]
    fn rra_ptr_round_trip() {
        let p = RraPtr { cur_row: 8639 };
        let bytes = p.encode().unwrap();
        assert_eq!(bytes.len(), RraPtr::ENCODED_LEN);
        assert_eq!(RraPtr::decode(&bytes).unwrap().cur_row, 8639);
    }

    #[test]
    fn decode_reports_eof_at_each_structure_boundary() {
        // A truncated buffer must fail cleanly, not panic.
        assert!(StatHead::decode(&[0u8; 3]).is_err());
        assert!(RraDef::decode(&[0u8; 3]).is_err());
        assert!(LiveHead::decode(&[0u8; 3]).is_err());
        assert!(PdpPrep::decode(&[0u8; 3]).is_err());
        assert!(CdpPrep::decode(&[0u8; 3]).is_err());
        assert!(RraPtr::decode(&[0u8; 3]).is_err());
    }

    #[cfg(target_pointer_width = "64")]
    #[test]
    fn layout_offsets_are_the_c_layout_on_64_bit() {
        let l = compute_layout(1, 1, &[10]).unwrap();
        assert_eq!(l.ds_def_off, 128);
        assert_eq!(l.rra_def_off, 248);
        assert_eq!(l.live_head_off, 368);
        assert_eq!(l.pdp_prep_off, 384);
        assert_eq!(l.cdp_prep_off, 496);
        assert_eq!(l.rra_ptr_off, 576);
        assert_eq!(l.data_off, 584);
        assert_eq!(l.total_len, 664);
    }

    // Literal offsets assume the armhf EABI layout (double alignment 8);
    // other 32-bit ABIs (e.g. i386, double alignment 4) are not targets (ADR-007).
    #[cfg(all(target_pointer_width = "32", target_arch = "arm"))]
    #[test]
    fn layout_offsets_are_the_c_layout_on_32_bit() {
        let l = compute_layout(1, 1, &[10]).unwrap();
        assert_eq!(l.ds_def_off, 120);
        assert_eq!(l.rra_def_off, 240);
        assert_eq!(l.live_head_off, 352);
        assert_eq!(l.pdp_prep_off, 360);
        assert_eq!(l.cdp_prep_off, 472);
        assert_eq!(l.rra_ptr_off, 552);
        assert_eq!(l.data_off, 560);
        assert_eq!(l.total_len, 640);
    }

    #[test]
    fn layout_scales_with_ds_rra_and_rows() {
        let l = compute_layout(2, 3, &[10, 20, 30]).unwrap();
        assert_eq!(l.rra_def_off - l.ds_def_off, 2 * DsDef::ENCODED_LEN);
        assert_eq!(l.live_head_off - l.rra_def_off, 3 * RraDef::ENCODED_LEN);
        assert_eq!(l.cdp_prep_off - l.pdp_prep_off, 2 * PdpPrep::ENCODED_LEN);
        assert_eq!(l.rra_ptr_off - l.cdp_prep_off, 2 * 3 * CdpPrep::ENCODED_LEN);
        assert_eq!(l.total_len - l.data_off, (10 + 20 + 30) * 2 * DOUBLE_SIZE);
        // An empty data section is allowed at the layout level.
        let empty = compute_layout(1, 1, &[]).unwrap();
        assert_eq!(empty.total_len, empty.data_off);
    }

    #[test]
    fn layout_rejects_overflowing_counts() {
        assert!(compute_layout(u64::MAX, 1, &[10]).is_none());
        assert!(compute_layout(1, u64::MAX, &[10]).is_none());
        assert!(compute_layout(1, 1, &[u64::MAX]).is_none());
        assert!(compute_layout(u64::MAX, u64::MAX, &[]).is_none());
    }

    #[test]
    fn layout_rejects_ds_rra_product_overflow() {
        // ds_cnt * rra_cnt overflows u64 even though each section size fits:
        // 2^32 * 120 < u64::MAX but 2^32 * 2^32 == 2^64 overflows.
        assert!(compute_layout(1 << 32, 1 << 32, &[]).is_none());
        // ds_cnt * rra_cnt fits u64 but * CdpPrep::ENCODED_LEN (80) overflows.
        let ds = 1u64 << 32;
        let rra = u64::MAX / 80 / ds + 1;
        assert!(compute_layout(ds, rra, &[]).is_none());
        // A moderate product fits on every target (also in a 32-bit usize).
        assert!(compute_layout(1000, 1000, &[]).is_some());
    }

    #[test]
    fn format_error_display_covers_all_variants() {
        assert_eq!(FormatError::BadMagic.to_string(), "bad RRD magic");
        assert_eq!(
            FormatError::UnexpectedEof {
                needed: 8,
                remaining: 3
            }
            .to_string(),
            "unexpected end of file: needed 8 bytes, 3 remaining"
        );
        assert_eq!(
            FormatError::StringTooLong { len: 21, max: 20 }.to_string(),
            "string too long: 21 > 20 bytes"
        );
        assert!(FormatError::BadVersion(*b"0004\0")
            .to_string()
            .contains("0004"));
        assert!(FormatError::BadFloatCookie(1.0).to_string().contains("1"));
    }
}
