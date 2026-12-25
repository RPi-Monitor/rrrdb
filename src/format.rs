//! Private Rust model of the RRD file format, versions `0003` and `0005`
//! (ADR-0002). The binary layout is identical; `create` writes `0005` when the
//! file contains a `DCOUNTER` or `DDERIVE` data source, matching RRDtool
//! 1.11.0, and `0003` otherwise. Both versions are accepted on read.
//!
//! Layout reference: the `rrdcreate` documentation and the fields actually
//! read by the target consumer `javascriptrrd`. The format reuses the native C memory layout (ADR-007):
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

use crate::error::Error;

/// RRD file magic (4 bytes: `RRD` + NUL).
pub const RRD_MAGIC: [u8; 4] = *b"RRD\0";

/// Default RRD format version (ADR-0002): 4 characters + NUL.
pub const RRD_VERSION: [u8; 5] = *b"0003\0";

/// RRD format version `0005` used by RRDtool 1.11.0 and this crate when a
/// file contains at least one `DCOUNTER` or `DDERIVE` data source; the binary
/// layout is identical to `0003`.
pub(crate) const RRD_VERSION_0005: [u8; 5] = *b"0005\0";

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

/// RRDtool `OP_END` terminator closing a COMPUTE program's RPN encoding.
pub(crate) const OP_END: u8 = 32;

/// Index of `PDP_unkn_sec_cnt` in `pdp_prep.scratch` — a `u_cnt` (native
/// unsigned long) union member, not a double (rrdtool 1.11.0 `pdp_par_en`).
pub(crate) const PDP_UNKN_SEC_CNT: usize = 0;
/// Index of `PDP_val` in `pdp_prep.scratch` — a `u_val` (double) member.
pub(crate) const PDP_VAL: usize = 1;

/// Index of `CDP_val` in `cdp_prep.scratch` — a `u_val` (double) member
/// (rrdtool 1.11.0 `cdp_par_en`).
pub(crate) const CDP_VAL: usize = 0;
/// Index of `CDP_unkn_pdp_cnt` in `cdp_prep.scratch` — a `u_cnt` (native
/// unsigned long) union member, not a double.
pub(crate) const CDP_UNKN_PDP_CNT: usize = 1;
/// Index of `CDP_primary_val` in `cdp_prep.scratch` (bulk-update first CDP).
pub(crate) const CDP_PRIMARY_VAL: usize = 8;
/// Index of `CDP_secondary_val` in `cdp_prep.scratch` (bulk-update fill-in).
pub(crate) const CDP_SECONDARY_VAL: usize = 9;

/// The exact NaN bit pattern `rrdtool create` writes for "unknown" values
/// (verified against the oracle: `0xFFF8_0000_0000_0000`, i.e. a negative
/// quiet NaN — not the `f64::NAN` constant's `0x7FF8_...` pattern). Used for
/// the initial `pdp_prep`/`cdp_prep` values and the data ring buffers so our
/// files are byte-identical to the oracle's.
pub(crate) const NAN_UNKNOWN: f64 = f64::from_bits(0xFFF8_0000_0000_0000);

/// Fixed length of a DS name (`ds_nam[20]`).
pub(crate) const DS_NAM_LEN: usize = 20;
/// Fixed length of a DS type (`dst[20]`).
pub(crate) const DST_LEN: usize = 20;
/// Fixed length of a CF name (`cf_nam[20]`).
pub(crate) const CF_NAM_LEN: usize = 20;
/// Fixed length of `last_ds[30]` in `pdp_prep`.
pub(crate) const LAST_DS_LEN: usize = 30;

/// Maximum number of characters accepted in a `last_ds` value.
///
/// The on-disk field reserves `LAST_DS_LEN` bytes for bytes plus NUL padding;
/// update validation therefore permits at most 29 characters.
pub(crate) const LAST_DS_MAX_CHARS: usize = LAST_DS_LEN - 1;

/// Rounds `v` up to a multiple of `align` (C struct padding rule).
pub(crate) const fn align_up(v: usize, align: usize) -> usize {
    v.div_ceil(align) * align
}

/// Encodes `v` as a little-endian native `unsigned long` of `size` bytes.
/// Returns `None` if `v` does not fit in `size` bytes. The result is a
/// stack buffer (the first `size` bytes are the encoding) so callers never
/// allocate (P107).
pub(crate) fn encode_ulong(v: u64, size: usize) -> Option<[u8; 8]> {
    match size {
        8 => Some(v.to_le_bytes()),
        4 => u32::try_from(v).ok().map(|x| {
            let b = x.to_le_bytes();
            [b[0], b[1], b[2], b[3], 0, 0, 0, 0]
        }),
        _ => None,
    }
}

/// Decodes a little-endian native `unsigned long` (4 or 8 bytes).
/// Returns `None` for any other length.
#[cfg(test)]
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
/// complement). Returns `None` if `v` does not fit in `size` bytes. Stack
/// buffer, like [`encode_ulong`]: the first `size` bytes are the encoding.
pub(crate) fn encode_time_t(v: i64, size: usize) -> Option<[u8; 8]> {
    match size {
        8 => Some((v as u64).to_le_bytes()),
        4 => i32::try_from(v).ok().map(|x| {
            let b = (x as u32).to_le_bytes();
            [b[0], b[1], b[2], b[3], 0, 0, 0, 0]
        }),
        _ => None,
    }
}

/// Decodes a little-endian native `time_t` (4 or 8 bytes, two's complement,
/// sign-extended). Returns `None` for any other length.
#[cfg(test)]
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
    /// The 5-byte version field is neither `0003\0` nor `0005\0`.
    BadVersion([u8; 5]),
    /// The `float_cookie` double does not match [`FLOAT_COOKIE`].
    BadFloatCookie(f64),
    /// COMPUTE RPN node area has no OP_END terminator.
    BadComputeRpn,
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
            FormatError::BadComputeRpn => write!(f, "COMPUTE RPN expression has no terminator"),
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
            // Every caller pads to an alignment of at most 8 (ULONG/TIME_T/
            // DOUBLE), so `pad < 8` and a stack buffer always suffices (P107).
            self.write_bytes(&[0u8; 8][..pad])?;
        }
        Ok(())
    }

    /// Writes a native `unsigned long` (little-endian, native size/alignment).
    ///
    /// Fails with [`Error::InternalInvariant`] if `v` does not fit in a native
    /// `unsigned long` on this target (e.g. > u32::MAX on 32-bit): silently
    /// truncating would corrupt the file layout (ADR-007). Underlying writer
    /// errors propagate as [`Error::Io`].
    pub(crate) fn write_ulong(&mut self, v: u64) -> Result<(), Error> {
        self.pad_to(ULONG_ALIGN)?;
        let bytes = encode_ulong(v, ULONG_SIZE).ok_or_else(|| {
            Error::InternalInvariant(format!(
                "value {v} does not fit in a {ULONG_SIZE}-byte unsigned long"
            ))
        })?;
        self.write_bytes(&bytes[..ULONG_SIZE])?;
        Ok(())
    }

    /// Writes a native `time_t` (little-endian, native size/alignment).
    /// Fails with [`Error::InternalInvariant`] if `v` does not fit on this
    /// target; underlying writer errors propagate as [`Error::Io`].
    pub(crate) fn write_time_t(&mut self, v: i64) -> Result<(), Error> {
        self.pad_to(TIME_T_ALIGN)?;
        let bytes = encode_time_t(v, TIME_T_SIZE).ok_or_else(|| {
            Error::InternalInvariant(format!(
                "value {v} does not fit in a {TIME_T_SIZE}-byte time_t"
            ))
        })?;
        self.write_bytes(&bytes[..TIME_T_SIZE])?;
        Ok(())
    }

    /// Writes a native `double` (little-endian, native alignment).
    pub(crate) fn write_double(&mut self, v: f64) -> Result<(), Error> {
        self.pad_to(DOUBLE_ALIGN)?;
        self.write_bytes(&v.to_le_bytes())?;
        Ok(())
    }

    /// Writes a `par[10]` array of doubles.
    pub(crate) fn write_par(&mut self, par: &[f64; PAR_COUNT]) -> Result<(), Error> {
        for v in par {
            self.write_double(*v)?;
        }
        Ok(())
    }

    /// Writes one `unival` union entry holding an **unsigned long** (`u_cnt`):
    /// a native `unsigned long` followed by zero padding up to `DOUBLE_SIZE`
    /// (the union occupies a full 8-byte slot even when the ulong is 4 bytes,
    /// exactly like `ds_def.par[0]` heartbeat — docs/oracle-notes.md).
    ///
    /// `v` carries the integer count as an `f64` in memory (the in-memory
    /// scratch representation is `[f64; 10]`; only the on-disk encoding
    /// differs between `u_cnt` and `u_val` union members).
    pub(crate) fn write_unival_cnt(&mut self, v: f64) -> Result<(), Error> {
        self.pad_to(ULONG_ALIGN)?;
        // Rust's `as` cast is saturating: NaN and negatives both become 0,
        // matching the oracle's u_cnt semantics.
        let n = v as u64;
        let bytes = encode_ulong(n, ULONG_SIZE).ok_or_else(|| {
            Error::InternalInvariant(format!(
                "value {v} does not fit in a {ULONG_SIZE}-byte unsigned long"
            ))
        })?;
        self.write_bytes(&bytes[..ULONG_SIZE])?;
        // Zero-pad the rest of the 8-byte union slot (32-bit only: on 64-bit
        // a native ulong already fills the whole slot).
        #[cfg(target_pointer_width = "32")]
        for _ in ULONG_SIZE..DOUBLE_SIZE {
            self.write_bytes(&[0u8])?;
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
    #[cfg(test)]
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

    /// Reads one `unival` union entry holding an **unsigned long** (`u_cnt`):
    /// a native `unsigned long` plus padding up to `DOUBLE_SIZE`. The count
    /// is returned as an `f64` (the in-memory scratch representation).
    pub(crate) fn read_unival_cnt(&mut self) -> Result<f64, FormatError> {
        self.pad_to(ULONG_ALIGN)?;
        let n = self.read_ulong()?;
        // Skip the padding of the 8-byte union slot (32-bit only).
        #[cfg(target_pointer_width = "32")]
        for _ in ULONG_SIZE..DOUBLE_SIZE {
            self.read_bytes(1)?;
        }
        Ok(n as f64)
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
pub(crate) fn write_magic<W: Write>(
    w: &mut AlignedWriter<W>,
    version: &[u8; 5],
) -> Result<(), Error> {
    w.write_bytes(&RRD_MAGIC)?;
    w.write_bytes(version)?;
    w.write_double(FLOAT_COOKIE) // implicit padding before the double
}

/// Reads and validates the file prefix: magic, version and `float_cookie`.
pub(crate) fn read_magic(r: &mut AlignedReader) -> Result<(), FormatError> {
    let magic = r.read_bytes(RRD_MAGIC.len())?;
    if magic != RRD_MAGIC.as_slice() {
        return Err(FormatError::BadMagic);
    }
    let version = r.read_bytes(RRD_VERSION.len())?;
    if version != RRD_VERSION.as_slice() && version != RRD_VERSION_0005.as_slice() {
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

#[cfg(test)]
fn encode_with(
    f: impl FnOnce(&mut AlignedWriter<Vec<u8>>) -> Result<(), Error>,
) -> Result<Vec<u8>, Error> {
    let mut w = AlignedWriter::new(Vec::new());
    f(&mut w)?;
    Ok(w.into_inner())
}

#[cfg(test)]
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

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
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

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `ds_def`: one data source definition. `par[0]` = heartbeat stored as a
/// **native `unsigned long`** (verified against rrdtool-created files:
/// `rrdtool info` reads it as an integer), `par[1]` = min and `par[2]` = max
/// as doubles (NaN = unknown/`U`), `par[3..10]` unused doubles.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct DsDef {
    /// DS name (`ds_nam[20]`).
    pub name: FixedStr<DS_NAM_LEN>,
    /// DS type (`dst[20]`).
    pub dst: FixedStr<DST_LEN>,
    /// Heartbeat in seconds (native `unsigned long` in the file).
    pub heartbeat: u64,
    /// Lower bound (NaN = `U`).
    pub min: f64,
    /// Upper bound (NaN = `U`).
    pub max: f64,
    /// Compact RRDtool RPN nodes for a COMPUTE DS (including OP_END).
    pub rpn: Option<Vec<RpnNode>>,
}

/// RRDtool `rpn_cdefds_t`: one-byte operator, one padding byte, signed-short value.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct RpnNode {
    pub op: u8,
    pub value: i16,
}

impl DsDef {
    pub(crate) const ALIGN: usize = DOUBLE_ALIGN;
    pub(crate) const ENCODED_LEN: usize =
        align_up(DS_NAM_LEN + DST_LEN, DOUBLE_ALIGN) + PAR_COUNT * DOUBLE_SIZE;

    /// Builds a `ds_def` from strings, validating the fixed field lengths.
    pub(crate) fn new(
        name: &str,
        dst: &str,
        heartbeat: u64,
        min: f64,
        max: f64,
    ) -> Result<Self, FormatError> {
        Ok(Self {
            name: FixedStr::new(name)?,
            dst: FixedStr::new(dst)?,
            heartbeat,
            min,
            max,
            rpn: None,
        })
    }

    pub(crate) fn with_rpn(mut self, mut rpn: Vec<RpnNode>) -> Self {
        rpn.push(RpnNode {
            op: OP_END,
            value: 0,
        });
        self.rpn = Some(rpn);
        self
    }

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
        w.pad_to(Self::ALIGN)?;
        w.write_bytes(self.name.as_bytes())?;
        w.write_bytes(self.dst.as_bytes())?;
        if let Some(nodes) = &self.rpn {
            for node in nodes.iter().take(20) {
                w.write_bytes(&[node.op, 0])?;
                w.write_bytes(&node.value.to_le_bytes())?;
            }
            for _ in nodes.len()..20 {
                w.write_bytes(&[0; 4])?;
            }
            return Ok(());
        }
        w.write_ulong(self.heartbeat)?; // par[0]: native unsigned long
                                        // par[0] is a `unival` union: it occupies DOUBLE_SIZE bytes even when
                                        // the ulong is only ULONG_SIZE (4 on 32-bit targets).
        w.pad_to(DOUBLE_SIZE)?;
        w.write_double(self.min)?; // par[1]
        w.write_double(self.max)?; // par[2]
        for _ in 3..PAR_COUNT {
            w.write_double(0.0)?;
        }
        Ok(())
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let name = r.read_fixed_str::<DS_NAM_LEN>()?;
        let dst = r.read_fixed_str::<DST_LEN>()?;
        let is_compute = dst.as_str() == Some("COMPUTE");
        if is_compute {
            let bytes = r.read_bytes(PAR_COUNT * DOUBLE_SIZE)?;
            let mut rpn = Vec::new();
            let mut terminated = false;
            for node in bytes.chunks_exact(4) {
                let op = node[0];
                if op == OP_END {
                    terminated = true;
                    break;
                }
                let value = i16::from_le_bytes([node[2], node[3]]);
                rpn.push(RpnNode { op, value });
            }
            if !terminated {
                return Err(FormatError::BadComputeRpn);
            }
            return Ok(Self {
                name,
                dst,
                heartbeat: 1,
                min: f64::NAN,
                max: f64::NAN,
                rpn: Some(rpn),
            });
        }
        let heartbeat = r.read_ulong()?; // par[0]: native unsigned long
        r.pad_to(DOUBLE_SIZE)?; // unival union: skip to the next 8-byte slot
        let min = r.read_double()?; // par[1]
        let max = r.read_double()?; // par[2]
        for _ in 3..PAR_COUNT {
            r.read_double()?;
        }
        Ok(Self {
            name,
            dst,
            heartbeat,
            min,
            max,
            rpn: None,
        })
    }

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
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

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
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

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `live_head` (versions `0003`/`0005`): `last_up` (time_t) + `last_up_usec` (long).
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

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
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

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// `pdp_prep`: per-DS preparation state. `last_ds[30]` holds the last raw
/// value as a string; `scratch[10]` holds the PDP accumulators. Oracle-verified
/// order: `scratch[0]` = unknown seconds (shown as an integer by
/// `rrdtool info`), `scratch[1]` = value.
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

    /// Initial state written by `create` with `unknown_sec = 0` (verified
    /// against the rrdtool oracle): `last_ds = "U"`, `scratch[0]`
    /// (unknown_sec, a `u_cnt`) = 0, `scratch[1]` (value) = NaN, rest zero.
    #[cfg(test)]
    pub(crate) fn unknown() -> Self {
        Self::with_unknown_sec(0)
    }

    /// Initial state written by `create` with the given `unknown_sec`
    /// (rrdtool 1.11.0 `reset_pdp_prep` sets `PDP_unkn_sec_cnt =
    /// last_up % pdp_step` at create time).
    pub(crate) fn with_unknown_sec(unknown_sec: u64) -> Self {
        let mut scratch = [0.0; PAR_COUNT];
        scratch[PDP_UNKN_SEC_CNT] = unknown_sec as f64;
        scratch[PDP_VAL] = NAN_UNKNOWN;
        // Invariant (CODING_STANDARDS.md (guards policy)): the constant "U" always fits
        // in last_ds[30], so the fallback branch is unreachable. It stays
        // because unwrap/expect are forbidden in production code (CODING_STANDARDS.md
        // §1); the empty field is a safe placeholder, not an error path.
        let last_ds =
            FixedStr::new("U").unwrap_or_else(|_| FixedStr::from_bytes([0u8; LAST_DS_LEN]));
        Self { last_ds, scratch }
    }

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
        w.pad_to(Self::ALIGN)?;
        w.write_bytes(self.last_ds.as_bytes())?;
        // scratch[0] is a u_cnt union member (native ulong + padding),
        // scratch[1..] are doubles.
        w.write_unival_cnt(self.scratch[PDP_UNKN_SEC_CNT])?;
        for v in &self.scratch[1..] {
            w.write_double(*v)?;
        }
        Ok(())
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let last_ds = r.read_fixed_str::<LAST_DS_LEN>()?;
        let mut scratch = [0.0; PAR_COUNT];
        scratch[PDP_UNKN_SEC_CNT] = r.read_unival_cnt()?;
        for v in &mut scratch[1..] {
            *v = r.read_double()?;
        }
        Ok(Self { last_ds, scratch })
    }

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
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

    /// Initial state written by `create` with `unkn_pdp_cnt = 0` (verified
    /// against the rrdtool oracle): `scratch[0]` (value) = NaN, rest zero.
    #[cfg(test)]
    pub(crate) fn unknown() -> Self {
        Self::with_unkn_pdp_cnt(0)
    }

    /// Initial state written by `create` with the given `unkn_pdp_cnt`
    /// (rrdtool 1.11.0 `init_cdp` sets `CDP_unkn_pdp_cnt = ((last_up -
    /// pdp_unknown_sec) % (step * pdp_cnt)) / step` at create time).
    pub(crate) fn with_unkn_pdp_cnt(unkn: u64) -> Self {
        let mut scratch = [0.0; PAR_COUNT];
        scratch[CDP_VAL] = NAN_UNKNOWN;
        scratch[CDP_UNKN_PDP_CNT] = unkn as f64;
        Self { scratch }
    }

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
        w.pad_to(Self::ALIGN)?;
        // scratch[0] (CDP_val) and scratch[2..] are doubles; scratch[1]
        // (CDP_unkn_pdp_cnt) is a u_cnt union member (native ulong + padding).
        w.write_double(self.scratch[CDP_VAL])?;
        w.write_unival_cnt(self.scratch[CDP_UNKN_PDP_CNT])?;
        for v in &self.scratch[2..] {
            w.write_double(*v)?;
        }
        Ok(())
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let mut scratch = [0.0; PAR_COUNT];
        scratch[CDP_VAL] = r.read_double()?;
        scratch[CDP_UNKN_PDP_CNT] = r.read_unival_cnt()?;
        for v in &mut scratch[2..] {
            *v = r.read_double()?;
        }
        Ok(Self { scratch })
    }

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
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

    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
        w.pad_to(Self::ALIGN)?;
        w.write_ulong(self.cur_row)
    }

    pub(crate) fn read_from(r: &mut AlignedReader) -> Result<Self, FormatError> {
        r.pad_to(Self::ALIGN)?;
        let cur_row = r.read_ulong()?;
        Ok(Self { cur_row })
    }

    #[cfg(test)]
    pub(crate) fn encode(&self) -> Result<Vec<u8>, Error> {
        encode_with(|w| self.write_to(w))
    }

    #[cfg(test)]
    pub(crate) fn decode(buf: &[u8]) -> Result<Self, FormatError> {
        decode_with(buf, Self::read_from)
    }
}

/// Absolute offsets of every section of an RRD file, plus its total size.
///
/// Computed internally with the same C alignment rules as the
/// writers; exposed publicly so readers can locate any section (e.g. the
/// data ring buffers at [`FileLayout::data_off`]).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FileLayout {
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
    // against offsets that do not fit in a 32-bit usize, ADR-007/docs/testing-strategy.md).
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
    let pdp_prep_off = align_up_u64(pos, PdpPrep::ALIGN as u64)?;
    pos = pdp_prep_off.checked_add(ds_cnt.checked_mul(PdpPrep::ENCODED_LEN as u64)?)?;
    let cdp_prep_off = align_up_u64(pos, CdpPrep::ALIGN as u64)?;
    let cdp_cnt = ds_cnt.checked_mul(rra_cnt)?;
    let cdp_bytes = cdp_cnt.checked_mul(CdpPrep::ENCODED_LEN as u64)?;
    // Start from the aligned section offset, not the unaligned cursor: both
    // forms yield the same offsets today because CdpPrep::ALIGN and
    // RraPtr::ALIGN both equal ULONG_ALIGN (8 or 4) and CdpPrep::ENCODED_LEN
    // (80) is a multiple of that alignment.
    pos = cdp_prep_off.checked_add(cdp_bytes)?;
    let rra_ptr_off = align_up_u64(pos, RraPtr::ALIGN as u64)?;
    pos = rra_ptr_off.checked_add(rra_cnt.checked_mul(RraPtr::ENCODED_LEN as u64)?)?;
    // The data section is only ulong-aligned: the armhf oracle has
    // header_size = 556 (556 % 8 == 4), i.e. rrdtool writes the doubles
    // back-to-back without double-aligning the section start.
    let data_off = align_up_u64(pos, ULONG_ALIGN as u64)?;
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

/// A complete RRD file image: all header structures plus the data ring
/// buffers (initialized to NaN = unknown). `write_to` serializes it with the
/// exact C layout computed by [`compute_layout`].
pub(crate) struct RrdFile<'a> {
    /// Version field written in the prefix (`RRD_VERSION` or `RRD_VERSION_0005`).
    pub version: [u8; 5],
    /// `stat_head` body (counts + step).
    pub head: StatHead,
    /// `ds_def[ds_cnt]`.
    pub ds_defs: &'a [DsDef],
    /// `rra_def[rra_cnt]`.
    pub rra_defs: &'a [RraDef],
    /// `live_head`.
    pub live: LiveHead,
    /// `pdp_prep[ds_cnt]`.
    pub pdp_preps: &'a [PdpPrep],
    /// `cdp_prep[ds_cnt * rra_cnt]`.
    pub cdp_preps: &'a [CdpPrep],
    /// `rra_ptr[rra_cnt]`.
    pub rra_ptrs: &'a [RraPtr],
    /// Rows of each RRA (data section sizes), in RRA order.
    pub rows: &'a [u64],
}

impl RrdFile<'_> {
    /// Layout of this file image, or `None` if it overflows.
    pub(crate) fn layout(&self) -> Option<FileLayout> {
        compute_layout(self.head.ds_cnt, self.head.rra_cnt, self.rows)
    }

    /// Writes the whole file image. Fails with [`Error::InternalInvariant`] if the
    /// section counts are inconsistent with the header or if the layout
    /// overflows (a crate bug, not caller input); underlying writer errors
    /// propagate as [`Error::Io`]. On success exactly `layout().total_len` bytes
    /// have been written.
    pub(crate) fn write_to<W: Write>(&self, w: &mut AlignedWriter<W>) -> Result<(), Error> {
        let expected_cdp = self.head.ds_cnt.checked_mul(self.head.rra_cnt);
        let consistent = self.ds_defs.len() as u64 == self.head.ds_cnt
            && self.rra_defs.len() as u64 == self.head.rra_cnt
            && self.pdp_preps.len() as u64 == self.head.ds_cnt
            && expected_cdp.is_some_and(|c| c == self.cdp_preps.len() as u64)
            && self.rra_ptrs.len() as u64 == self.head.rra_cnt
            && self.rows.len() as u64 == self.head.rra_cnt;
        if !consistent {
            // P112: internal invariant (build_image validates the spec first).
            return Err(Error::InternalInvariant(
                "inconsistent RrdFile section counts".into(),
            ));
        }
        let layout = self
            .layout()
            .ok_or_else(|| Error::InternalInvariant("file layout overflows".into()))?;

        write_magic(w, &self.version)?;
        self.head.write_to(w)?;
        for ds in self.ds_defs {
            ds.write_to(w)?;
        }
        for rra in self.rra_defs {
            rra.write_to(w)?;
        }
        self.live.write_to(w)?;
        for p in self.pdp_preps {
            p.write_to(w)?;
        }
        for c in self.cdp_preps {
            c.write_to(w)?;
        }
        for p in self.rra_ptrs {
            p.write_to(w)?;
        }
        // Data ring buffers: rows[i] * ds_cnt doubles per RRA, unknown.
        // The products cannot overflow: compute_layout checked them.
        // Doubles are written back-to-back (no double alignment of the
        // section start — verified against the armhf oracle, header_size 556).
        w.pad_to(ULONG_ALIGN)?;
        for &r in self.rows {
            for _ in 0..r * self.head.ds_cnt {
                w.write_bytes(&NAN_UNKNOWN.to_le_bytes())?;
            }
        }

        // The unit tests assert pos == total_len for several configurations;
        // in release builds the check is compiled out.
        debug_assert_eq!(w.pos(), layout.total_len);
        Ok(())
    }
}

/// Per-DS `pdp_prep` values to patch into an existing file image.
#[derive(Debug, Clone, Copy)]
pub(crate) struct PdpPrepPatch<'a> {
    /// Last raw value as a string (`last_ds[30]`).
    pub last_ds: &'a str,
    /// PDP scratch values (`scratch[10]`).
    pub scratch: &'a [f64; PAR_COUNT],
}

/// Per-(RRA, DS) `cdp_prep` values to patch into an existing file image.
#[derive(Debug, Clone, Copy)]
pub(crate) struct CdpPrepPatch<'a> {
    /// CDP scratch values (`scratch[10]`).
    pub scratch: &'a [f64; PAR_COUNT],
}

/// One compact bulk ring-buffer write run for a single RRA and update batch.
#[derive(Debug, Clone, Copy)]
pub(crate) struct RingRunPatch<'a> {
    /// Index of the RRA.
    pub rra_idx: usize,
    /// Row of the first written row (the ring pointer advances before the
    /// first write).
    pub first_row: u64,
    /// Number of rows written (`rra_step_cnt`, capped at `row_cnt`).
    pub steps: u64,
    /// Per-DS `(CDP_primary_val, CDP_secondary_val)` values, in DS order.
    pub values: &'a [(f64, f64)],
}

/// Typed plan of the sections and ring rows to patch in an existing image.
#[derive(Debug, Clone, Copy)]
pub(crate) struct FilePatch<'a> {
    /// New `last_up` timestamp (`last_up_usec` is written as zero).
    pub last_up: i64,
    /// New per-DS preparation states.
    pub pdp_preps: &'a [PdpPrepPatch<'a>],
    /// New per-(RRA, DS) consolidation states, **RRA-major** file order
    /// (`cdp_idx = rra_idx * ds_cnt + ds_idx`).
    pub cdp_preps: &'a [CdpPrepPatch<'a>],
    /// New ring pointers.
    pub rra_ptrs: &'a [u64],
    /// Bulk CDP writes to the ring buffers.
    pub ring_runs: &'a [RingRunPatch<'a>],
}

/// Writes one encoded section into its byte range of `buf`, using the same
/// `write_to` encoder as the full-image writer.
///
/// Every section offset in `FileLayout` is aligned to the struct's `ALIGN`, so
/// starting a fresh writer at `pos = 0` produces the same bytes as the full
/// image writer; `len` is the struct's `ENCODED_LEN`.
fn write_section(
    buf: &mut [u8],
    off: usize,
    len: usize,
    write: impl FnOnce(&mut AlignedWriter<&mut [u8]>) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut w = AlignedWriter::new(&mut buf[off..off + len]);
    write(&mut w)?;
    debug_assert_eq!(w.pos(), len);
    Ok(())
}

/// Patches the changed sections of an existing file image from a typed plan.
///
/// Only `live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr` and the ring-buffer
/// rows that received a CDP are rewritten; the file prefix and all other
/// structures are left byte-for-byte unchanged. `layout`, `ds_cnt` and
/// `rra_rows` must describe the validated file that `buf` contains.
pub(crate) fn patch_file_image(
    buf: &mut [u8],
    layout: &FileLayout,
    ds_cnt: usize,
    rra_rows: &[u64],
    patch: &FilePatch<'_>,
) -> Result<(), Error> {
    write_section(buf, layout.live_head_off, LiveHead::ENCODED_LEN, |w| {
        LiveHead {
            last_up: patch.last_up,
            last_up_usec: 0,
        }
        .write_to(w)
    })?;

    for (i, pdp) in patch.pdp_preps.iter().enumerate() {
        // P112: last_ds is produced by the crate's own last_ds_text (length
        // pre-validated by validate_last_ds_value), so too-long is an internal
        // invariant, not caller input.
        let last_ds = FixedStr::<LAST_DS_LEN>::new(pdp.last_ds)
            .map_err(|e| Error::InternalInvariant(e.to_string()))?;
        let prep = PdpPrep {
            last_ds,
            scratch: *pdp.scratch,
        };
        write_section(
            buf,
            layout.pdp_prep_off + i * PdpPrep::ENCODED_LEN,
            PdpPrep::ENCODED_LEN,
            |w| prep.write_to(w),
        )?;
    }

    for (idx, cdp) in patch.cdp_preps.iter().enumerate() {
        let prep = CdpPrep {
            scratch: *cdp.scratch,
        };
        write_section(
            buf,
            layout.cdp_prep_off + idx * CdpPrep::ENCODED_LEN,
            CdpPrep::ENCODED_LEN,
            |w| prep.write_to(w),
        )?;
    }

    for (j, &cur_row) in patch.rra_ptrs.iter().enumerate() {
        let ptr = RraPtr { cur_row };
        write_section(
            buf,
            layout.rra_ptr_off + j * RraPtr::ENCODED_LEN,
            RraPtr::ENCODED_LEN,
            |w| ptr.write_to(w),
        )?;
    }

    let mut rra_data_base = layout.data_off;
    let mut rra_bases = Vec::with_capacity(rra_rows.len());
    for &row_cnt in rra_rows {
        rra_bases.push(rra_data_base);
        rra_data_base += row_cnt as usize * ds_cnt * DOUBLE_SIZE;
    }
    for run in patch.ring_runs {
        let row_cnt = rra_rows[run.rra_idx];
        for k in 0..run.steps {
            let row = (run.first_row + k) % row_cnt;
            for (ds_idx, &(primary, secondary)) in run.values.iter().enumerate() {
                let value = if k == 0 { primary } else { secondary };
                let off = rra_bases[run.rra_idx] + (row as usize * ds_cnt + ds_idx) * DOUBLE_SIZE;
                buf[off..off + DOUBLE_SIZE].copy_from_slice(&value.to_le_bytes());
            }
        }
    }

    Ok(())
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

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn write_unival_cnt_rejects_counts_above_native_ulong_on_32_bit() {
        // On 32-bit targets a u_cnt above u32::MAX cannot be encoded as a
        // native unsigned long: encode() must fail instead of truncating.
        let mut prep = PdpPrep::unknown();
        prep.scratch[PDP_UNKN_SEC_CNT] = 4294967296.0; // 2^32
        assert!(prep.encode().is_err());
    }

    #[test]
    fn encode_decode_ulong_round_trip() {
        assert_eq!(decode_ulong(&encode_ulong(42, 8).unwrap()).unwrap(), 42);
        assert_eq!(
            decode_ulong(&encode_ulong(u64::MAX, 8).unwrap()).unwrap(),
            u64::MAX
        );
        assert_eq!(
            decode_ulong(&encode_ulong(u64::from(u32::MAX), 4).unwrap()[..4]).unwrap(),
            u64::from(u32::MAX)
        );
        assert_eq!(&encode_ulong(42, 8).unwrap()[..8], &42u64.to_le_bytes());
        assert_eq!(&encode_ulong(42, 4).unwrap()[..4], &42u32.to_le_bytes());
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
            assert_eq!(
                decode_time_t(&encode_time_t(v, 8).unwrap()[..8]).unwrap(),
                v
            );
        }
        for v in [0i64, -1, i64::from(i32::MAX), i64::from(i32::MIN)] {
            assert_eq!(
                decode_time_t(&encode_time_t(v, 4).unwrap()[..4]).unwrap(),
                v
            );
        }
        assert_eq!(
            &encode_time_t(-1, 8).unwrap()[..8],
            &(-1i64 as u64).to_le_bytes()
        );
        assert_eq!(
            &encode_time_t(i64::from(i32::MIN), 4).unwrap()[..4],
            &(i32::MIN as u32).to_le_bytes()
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

    // 32-bit-only paths (docs/testing-strategy.md and docs/mutation-triage.md): exercised on armhf by the
    // multi-arch docker tests (P62), not runnable on a 64-bit host.
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn writer_write_ulong_rejects_values_above_the_native_range_on_32_bit() {
        let mut w = AlignedWriter::new(Vec::new());
        let err = w.write_ulong(u64::from(u32::MAX) + 1).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn writer_write_time_t_rejects_values_above_the_native_range_on_32_bit() {
        let mut w = AlignedWriter::new(Vec::new());
        let err = w.write_time_t(i64::from(i32::MAX) + 1).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
        let err = w.write_time_t(i64::from(i32::MIN) - 1).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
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
        write_magic(&mut w, &RRD_VERSION).unwrap();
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
    fn magic_writes_version_0005_when_requested() {
        let mut w = AlignedWriter::new(Vec::new());
        write_magic(&mut w, &RRD_VERSION_0005).unwrap();
        let buf = w.into_inner();
        assert_eq!(&buf[0..4], b"RRD\0");
        assert_eq!(&buf[4..9], b"0005\0");
        let mut r = AlignedReader::new(&buf);
        read_magic(&mut r).unwrap();
        assert_eq!(r.pos(), buf.len());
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
    fn read_magic_accepts_version_0005() {
        let mut w = AlignedWriter::new(Vec::new());
        w.write_bytes(&RRD_MAGIC).unwrap();
        w.write_bytes(b"0005\0").unwrap();
        w.write_double(FLOAT_COOKIE).unwrap();
        let buf = w.into_inner();
        let mut r = AlignedReader::new(&buf);
        read_magic(&mut r).unwrap();
        assert_eq!(r.pos(), buf.len());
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
        let d = DsDef::new("cpu", "GAUGE", 600, f64::NAN, f64::NAN).unwrap();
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
        assert_eq!(back.heartbeat, 600);
        assert!(back.min.is_nan());
        assert!(back.max.is_nan());
    }

    #[test]
    fn ds_def_rejects_too_long_name() {
        let err = DsDef::new(&"x".repeat(DS_NAM_LEN + 1), "GAUGE", 600, 0.0, 1.0).unwrap_err();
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
    fn ds_def_encodes_heartbeat_as_native_ulong() {
        // Oracle-verified: par[0] is a native unsigned long, not a double
        // (rrdtool info reports `minimal_heartbeat = 600`, not the bit
        // pattern of 600.0).
        let d = DsDef::new("value", "GAUGE", 600, f64::NAN, f64::NAN).unwrap();
        let bytes = d.encode().unwrap();
        let off = DS_NAM_LEN + DST_LEN; // 40, already double-aligned
        assert_eq!(
            &bytes[off..off + ULONG_SIZE],
            &600u64.to_le_bytes()[..ULONG_SIZE]
        );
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
    fn pdp_prep_unknown_matches_oracle_initial_state() {
        // Oracle-verified fresh `rrdtool create`: last_ds = "U",
        // scratch[0] (unknown_sec) = 0, scratch[1] (value) = NaN, rest 0.
        let p = PdpPrep::unknown();
        assert_eq!(p.last_ds.as_str(), Some("U"));
        assert_eq!(p.scratch[0], 0.0);
        assert_eq!(p.scratch[1].to_bits(), NAN_UNKNOWN.to_bits());
        assert!(p.scratch[1].is_nan());
        assert_eq!(&p.scratch[2..], &[0.0; 8]);
        let back = PdpPrep::decode(&p.encode().unwrap()).unwrap();
        assert_eq!(back.last_ds.as_str(), Some("U"));
        assert_eq!(back.scratch[0], 0.0);
        assert_eq!(back.scratch[1].to_bits(), NAN_UNKNOWN.to_bits());
    }

    #[test]
    fn cdp_prep_round_trip() {
        // scratch[0] (CDP_val) is a double; scratch[1] (CDP_unkn_pdp_cnt)
        // is a u_cnt union member encoded as a native ulong + zero padding.
        let c = CdpPrep {
            scratch: [3.0, 7.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0],
        };
        let bytes = c.encode().unwrap();
        assert_eq!(bytes.len(), CdpPrep::ENCODED_LEN);
        let back = CdpPrep::decode(&bytes).unwrap();
        assert_eq!(back.scratch[0], 3.0);
        assert_eq!(back.scratch[1], 7.0);
    }

    #[test]
    fn cdp_prep_unknown_matches_oracle_initial_state() {
        // Oracle-verified fresh `rrdtool create`: scratch[0] (value) = NaN
        // with the oracle's exact bit pattern, remaining scratch = 0.
        let c = CdpPrep::unknown();
        assert_eq!(c.scratch[0].to_bits(), NAN_UNKNOWN.to_bits());
        assert!(c.scratch[0].is_nan());
        assert_eq!(&c.scratch[1..], &[0.0; 9]);
        let back = CdpPrep::decode(&c.encode().unwrap()).unwrap();
        assert_eq!(back.scratch[0].to_bits(), NAN_UNKNOWN.to_bits());
        assert_eq!(&back.scratch[1..], &[0.0; 9]);
    }

    #[test]
    fn nan_unknown_uses_the_oracle_bit_pattern() {
        // rrdtool writes 0xFFF8_0000_0000_0000 (negative quiet NaN) for
        // unknown values, not the 0x7FF8_... pattern of `f64::NAN`.
        assert_eq!(NAN_UNKNOWN.to_bits(), 0xFFF8_0000_0000_0000);
        assert!(NAN_UNKNOWN.is_nan());
        assert_ne!(NAN_UNKNOWN.to_bits(), f64::NAN.to_bits());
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
        // armhf oracle: header_size = 556 (data section not double-aligned).
        assert_eq!(l.data_off, 556);
        assert_eq!(l.total_len, 636);
    }

    // i686 is a supported 32-bit target (ADR-007/docs/testing-strategy.md); its double
    // alignment (4) differs from armhf (8), so offsets are locked separately.
    #[cfg(all(target_pointer_width = "32", target_arch = "x86"))]
    #[test]
    fn layout_offsets_are_the_c_layout_on_i686() {
        let l = compute_layout(1, 1, &[10]).unwrap();
        assert_eq!(l.ds_def_off, 112);
        assert_eq!(l.rra_def_off, 232);
        assert_eq!(l.live_head_off, 340);
        assert_eq!(l.pdp_prep_off, 348);
        assert_eq!(l.cdp_prep_off, 460);
        assert_eq!(l.rra_ptr_off, 540);
        assert_eq!(l.data_off, 544);
        assert_eq!(l.total_len, 624);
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

    struct SampleParts {
        head: StatHead,
        ds: Vec<DsDef>,
        rras: Vec<RraDef>,
        live: LiveHead,
        pdps: Vec<PdpPrep>,
        cdps: Vec<CdpPrep>,
        ptrs: Vec<RraPtr>,
    }

    fn build_parts(ds_cnt: u64, rra_cnt: u64, rows: &[u64]) -> SampleParts {
        let head = StatHead {
            ds_cnt,
            rra_cnt,
            pdp_step: 10,
        };
        let ds = (0..ds_cnt)
            .map(|i| DsDef::new(&format!("ds{i}"), "GAUGE", 600, f64::NAN, f64::NAN).unwrap())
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
            last_up_usec: 0,
        };
        let pdps = (0..ds_cnt)
            .map(|_| PdpPrep {
                last_ds: FixedStr::new("").unwrap(),
                scratch: [0.0; PAR_COUNT],
            })
            .collect();
        let cdps = (0..ds_cnt * rra_cnt)
            .map(|_| CdpPrep {
                scratch: [0.0; PAR_COUNT],
            })
            .collect();
        let ptrs = (0..rra_cnt).map(|i| RraPtr { cur_row: i }).collect();
        SampleParts {
            head,
            ds,
            rras,
            live,
            pdps,
            cdps,
            ptrs,
        }
    }

    fn sample_file<'a>(p: &'a SampleParts, rows: &'a [u64]) -> RrdFile<'a> {
        RrdFile {
            version: RRD_VERSION,
            head: p.head.clone(),
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: &p.ptrs,
            rows,
        }
    }

    #[test]
    fn write_file_round_trip_multi_ds_rra() {
        let rows = [10u64, 20, 30];
        let p = build_parts(2, 3, &rows);
        let file = sample_file(&p, &rows);
        let layout = file.layout().unwrap();

        let mut w = AlignedWriter::new(Vec::new());
        file.write_to(&mut w).unwrap();
        let buf = w.into_inner();
        assert_eq!(buf.len(), layout.total_len);

        // Read the file back section by section; each reader must land exactly
        // on the next section offset computed by compute_layout.
        let mut r = AlignedReader::new(&buf);
        read_magic(&mut r).unwrap();
        assert_eq!(StatHead::read_from(&mut r).unwrap(), p.head);
        assert_eq!(r.pos(), layout.ds_def_off);
        for d in &p.ds {
            let back = DsDef::read_from(&mut r).unwrap();
            assert_eq!(back.name, d.name);
            assert_eq!(back.dst, d.dst);
            assert_eq!(back.heartbeat, d.heartbeat);
            // NaN != NaN: compare the unknown bounds explicitly.
            assert!(back.min.is_nan() && d.min.is_nan());
            assert!(back.max.is_nan() && d.max.is_nan());
        }
        assert_eq!(r.pos(), layout.rra_def_off);
        for rra in &p.rras {
            assert_eq!(RraDef::read_from(&mut r).unwrap(), *rra);
        }
        assert_eq!(r.pos(), layout.live_head_off);
        assert_eq!(LiveHead::read_from(&mut r).unwrap(), p.live);
        assert_eq!(r.pos(), layout.pdp_prep_off);
        for pdp in &p.pdps {
            assert_eq!(PdpPrep::read_from(&mut r).unwrap(), *pdp);
        }
        assert_eq!(r.pos(), layout.cdp_prep_off);
        for cdp in &p.cdps {
            assert_eq!(CdpPrep::read_from(&mut r).unwrap(), *cdp);
        }
        assert_eq!(r.pos(), layout.rra_ptr_off);
        for ptr in &p.ptrs {
            assert_eq!(RraPtr::read_from(&mut r).unwrap(), *ptr);
        }
        // The data section is only ulong-aligned (armhf oracle: header_size
        // 556), so consume just the ulong padding here.
        r.pad_to(ULONG_ALIGN).unwrap();
        assert_eq!(r.pos(), layout.data_off);
        // Data section: every double is NaN (unknown), written back-to-back.
        while r.remaining() > 0 {
            let b = r.read_bytes(DOUBLE_SIZE).unwrap();
            assert!(f64::from_le_bytes(b.try_into().unwrap()).is_nan());
        }
        assert_eq!(r.pos(), layout.total_len);
    }

    #[test]
    fn write_file_size_matches_layout_for_several_configs() {
        for (ds_cnt, rra_cnt, rows) in [
            (1u64, 1u64, vec![10u64]),
            (2, 3, vec![10, 20, 30]),
            (3, 1, vec![7]),
            (1, 5, vec![1, 2, 3, 4, 5]),
        ] {
            let p = build_parts(ds_cnt, rra_cnt, &rows);
            let file = sample_file(&p, &rows);
            let mut w = AlignedWriter::new(Vec::new());
            file.write_to(&mut w).unwrap();
            assert_eq!(
                w.pos(),
                file.layout().unwrap().total_len,
                "ds_cnt={ds_cnt} rra_cnt={rra_cnt}"
            );
        }
    }

    /// Writer that fails with `WriteZero` once `limit` bytes have been written.
    struct FailingWriter {
        limit: usize,
        written: usize,
    }

    impl Write for FailingWriter {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.written >= self.limit {
                return Err(io::Error::new(
                    io::ErrorKind::WriteZero,
                    "injected write failure",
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
    fn write_file_propagates_writer_errors() {
        let rows = [10u64];
        let p = build_parts(1, 1, &rows);
        let file = sample_file(&p, &rows);
        let total = file.layout().unwrap().total_len;
        // Every limit below the total size must surface the writer error.
        for limit in [0usize, 5, 100, 500, total - 1] {
            let mut w = AlignedWriter::new(FailingWriter { limit, written: 0 });
            let err = file.write_to(&mut w).unwrap_err();
            assert!(
                matches!(err, Error::Io(ref e) if e.kind() == io::ErrorKind::WriteZero),
                "limit={limit}: got {err:?}"
            );
        }
    }

    #[test]
    fn write_file_rejects_each_inconsistent_section_count() {
        let rows = [10u64, 20];
        let p = build_parts(1, 2, &rows);
        let mut w = AlignedWriter::new(Vec::new());
        // Baseline: consistent counts are accepted.
        sample_file(&p, &rows).write_to(&mut w).unwrap();

        // Each mutation breaks exactly one count check.
        let mut head = p.head.clone();
        head.ds_cnt = 2; // ds_defs/pdp_preps too short
        let file = RrdFile {
            version: RRD_VERSION,
            head,
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: &p.ptrs,
            rows: &rows,
        };
        let err = file
            .write_to(&mut AlignedWriter::new(Vec::new()))
            .unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        let mut head = p.head.clone();
        head.rra_cnt = 3; // rra_defs/rows/ptrs too short
        let file = RrdFile {
            version: RRD_VERSION,
            head,
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: &p.ptrs,
            rows: &rows,
        };
        let err = file
            .write_to(&mut AlignedWriter::new(Vec::new()))
            .unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        // pdp_preps longer than ds_cnt
        let mut pdps = p.pdps.clone();
        pdps.push(PdpPrep {
            last_ds: FixedStr::new("").unwrap(),
            scratch: [0.0; PAR_COUNT],
        });
        let file = RrdFile {
            version: RRD_VERSION,
            head: p.head.clone(),
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: &p.ptrs,
            rows: &rows,
        };
        let err = file
            .write_to(&mut AlignedWriter::new(Vec::new()))
            .unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        // cdp_preps longer than ds_cnt * rra_cnt
        let mut cdps = p.cdps.clone();
        cdps.push(CdpPrep {
            scratch: [0.0; PAR_COUNT],
        });
        let file = RrdFile {
            version: RRD_VERSION,
            head: p.head.clone(),
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &cdps,
            rra_ptrs: &p.ptrs,
            rows: &rows,
        };
        let err = file
            .write_to(&mut AlignedWriter::new(Vec::new()))
            .unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        // rra_ptrs shorter than rra_cnt
        let ptrs = &p.ptrs[..1];
        let file = RrdFile {
            version: RRD_VERSION,
            head: p.head.clone(),
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: ptrs,
            rows: &rows,
        };
        let err = file
            .write_to(&mut AlignedWriter::new(Vec::new()))
            .unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        // rows shorter than rra_cnt
        let short_rows = &rows[..1];
        let file = RrdFile {
            version: RRD_VERSION,
            head: p.head.clone(),
            ds_defs: &p.ds,
            rra_defs: &p.rras,
            live: p.live.clone(),
            pdp_preps: &p.pdps,
            cdp_preps: &p.cdps,
            rra_ptrs: &p.ptrs,
            rows: short_rows,
        };
        let err = file
            .write_to(&mut AlignedWriter::new(Vec::new()))
            .unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
    }

    #[test]
    fn write_file_rejects_overflowing_layout() {
        let rows = [u64::MAX];
        let p = build_parts(1, 1, &rows);
        let file = sample_file(&p, &rows);
        let mut w = AlignedWriter::new(Vec::new());
        let err = file.write_to(&mut w).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
    }

    #[test]
    fn patch_file_writes_changed_sections_and_ring_rows() {
        let rows = [4u64, 3];
        let mut p = build_parts(2, 2, &rows);
        // A stale usec must be reset to zero by the patch, not preserved.
        p.live.last_up_usec = 999;
        let file = sample_file(&p, &rows);
        let layout = file.layout().unwrap();
        let mut w = AlignedWriter::new(Vec::new());
        file.write_to(&mut w).unwrap();
        let mut buf = w.into_inner();
        let before = buf.clone();

        let mut pdp0 = [0.0; PAR_COUNT];
        for (k, v) in pdp0.iter_mut().enumerate() {
            *v = (k + 1) as f64;
        }
        pdp0[PDP_UNKN_SEC_CNT] = 5.0;
        pdp0[PDP_VAL] = 42.0;
        let mut pdp1 = [0.0; PAR_COUNT];
        for (k, v) in pdp1.iter_mut().enumerate() {
            *v = (k + 10) as f64;
        }
        pdp1[PDP_VAL] = -7.5;
        let pdp_preps = [
            PdpPrepPatch {
                last_ds: "42",
                scratch: &pdp0,
            },
            PdpPrepPatch {
                last_ds: "U",
                scratch: &pdp1,
            },
        ];
        let cdp_scratch: Vec<[f64; PAR_COUNT]> = (0..4)
            .map(|i| {
                let mut scratch = [0.0; PAR_COUNT];
                for (k, v) in scratch.iter_mut().enumerate() {
                    *v = (i * 100 + k) as f64;
                }
                scratch
            })
            .collect();
        let cdp_preps: Vec<CdpPrepPatch<'_>> = cdp_scratch
            .iter()
            .map(|scratch| CdpPrepPatch { scratch })
            .collect();
        let ring_runs = [
            RingRunPatch {
                rra_idx: 0,
                first_row: 2,
                steps: 3,
                values: &[(1.0, 2.0), (10.0, 20.0)],
            },
            RingRunPatch {
                rra_idx: 1,
                first_row: 1,
                steps: 2,
                values: &[(3.0, 4.0), (30.0, 40.0)],
            },
        ];
        let patch = FilePatch {
            last_up: 1_700_000_010,
            pdp_preps: &pdp_preps,
            cdp_preps: &cdp_preps,
            rra_ptrs: &[2, 1],
            ring_runs: &ring_runs,
        };
        patch_file_image(&mut buf, &layout, 2, &rows, &patch).unwrap();

        // Everything before live_head (magic and definitions) is unchanged.
        assert_eq!(
            &buf[..layout.live_head_off],
            &before[..layout.live_head_off]
        );
        let live = LiveHead::decode(
            &buf[layout.live_head_off..layout.live_head_off + LiveHead::ENCODED_LEN],
        )
        .unwrap();
        assert_eq!(live.last_up, 1_700_000_010);
        assert_eq!(live.last_up_usec, 0);

        for (i, (want_last_ds, want_scratch)) in
            [("42", &pdp0), ("U", &pdp1)].into_iter().enumerate()
        {
            let off = layout.pdp_prep_off + i * PdpPrep::ENCODED_LEN;
            let back = PdpPrep::decode(&buf[off..off + PdpPrep::ENCODED_LEN]).unwrap();
            assert_eq!(back.last_ds.as_str(), Some(want_last_ds));
            assert_eq!(back.scratch, *want_scratch);
        }
        for (i, want) in cdp_scratch.iter().enumerate() {
            let off = layout.cdp_prep_off + i * CdpPrep::ENCODED_LEN;
            let back = CdpPrep::decode(&buf[off..off + CdpPrep::ENCODED_LEN]).unwrap();
            assert_eq!(back.scratch, *want);
        }
        for (j, want) in [2u64, 1].into_iter().enumerate() {
            let off = layout.rra_ptr_off + j * RraPtr::ENCODED_LEN;
            let back = RraPtr::decode(&buf[off..off + RraPtr::ENCODED_LEN]).unwrap();
            assert_eq!(back.cur_row, want);
        }

        let bases = [layout.data_off, layout.data_off + 4 * 2 * DOUBLE_SIZE];
        let cell = |base: usize, row: usize, ds_idx: usize| -> f64 {
            let off = base + (row * 2 + ds_idx) * DOUBLE_SIZE;
            f64::from_le_bytes(buf[off..off + DOUBLE_SIZE].try_into().unwrap())
        };
        // RRA 0: rows 2, 3, 0 (wrap); first row primary, others secondary.
        assert_eq!(cell(bases[0], 2, 0), 1.0);
        assert_eq!(cell(bases[0], 2, 1), 10.0);
        assert_eq!(cell(bases[0], 3, 0), 2.0);
        assert_eq!(cell(bases[0], 3, 1), 20.0);
        assert_eq!(cell(bases[0], 0, 0), 2.0);
        assert_eq!(cell(bases[0], 0, 1), 20.0);
        assert_eq!(
            cell(bases[0], 1, 0).to_bits(),
            NAN_UNKNOWN.to_bits(),
            "untouched row must keep its original bytes"
        );
        // RRA 1 starts after RRA 0's `row_cnt * ds_cnt` doubles.
        assert_eq!(cell(bases[1], 1, 0), 3.0);
        assert_eq!(cell(bases[1], 1, 1), 30.0);
        assert_eq!(cell(bases[1], 2, 0), 4.0);
        assert_eq!(cell(bases[1], 2, 1), 40.0);
        assert_eq!(cell(bases[1], 0, 0).to_bits(), NAN_UNKNOWN.to_bits());
    }

    #[test]
    fn patch_file_rejects_too_long_last_ds() {
        let rows = [2u64];
        let p = build_parts(1, 1, &rows);
        let file = sample_file(&p, &rows);
        let layout = file.layout().unwrap();
        let mut w = AlignedWriter::new(Vec::new());
        file.write_to(&mut w).unwrap();
        let mut buf = w.into_inner();
        let too_long = "x".repeat(31);
        let scratch = [0.0; PAR_COUNT];
        let pdp_preps = [PdpPrepPatch {
            last_ds: &too_long,
            scratch: &scratch,
        }];
        let patch = FilePatch {
            last_up: 1_700_000_010,
            pdp_preps: &pdp_preps,
            cdp_preps: &[],
            rra_ptrs: &[],
            ring_runs: &[],
        };
        let err = patch_file_image(&mut buf, &layout, 1, &rows, &patch).unwrap_err();
        assert!(
            matches!(err, Error::InternalInvariant(ref m) if m.contains("string too long")),
            "got {err:?}"
        );
    }

    #[cfg(target_pointer_width = "32")]
    #[test]
    fn patch_file_propagates_native_range_errors_on_32_bit() {
        let rows = [2u64];
        let p = build_parts(1, 1, &rows);
        let file = sample_file(&p, &rows);
        let layout = file.layout().unwrap();
        let mut w = AlignedWriter::new(Vec::new());
        file.write_to(&mut w).unwrap();
        let mut buf = w.into_inner();
        let scratch = [0.0; PAR_COUNT];
        let bad_pdp_scratch = {
            let mut s = scratch;
            s[PDP_UNKN_SEC_CNT] = 4294967296.0; // 2^32
            s
        };
        let bad_cdp_scratch = {
            let mut s = scratch;
            s[CDP_UNKN_PDP_CNT] = 4294967296.0; // 2^32
            s
        };
        let good_pdp_preps = [PdpPrepPatch {
            last_ds: "",
            scratch: &scratch,
        }];
        let bad_pdp_preps = [PdpPrepPatch {
            last_ds: "",
            scratch: &bad_pdp_scratch,
        }];
        let good_cdp_preps = [CdpPrepPatch { scratch: &scratch }];
        let bad_cdp_preps = [CdpPrepPatch {
            scratch: &bad_cdp_scratch,
        }];
        let mut patch = FilePatch {
            last_up: i64::MAX,
            pdp_preps: &good_pdp_preps,
            cdp_preps: &good_cdp_preps,
            rra_ptrs: &[0],
            ring_runs: &[],
        };
        let err = patch_file_image(&mut buf, &layout, 1, &rows, &patch).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        patch.last_up = 1_700_000_000;
        patch.pdp_preps = &bad_pdp_preps;
        let err = patch_file_image(&mut buf, &layout, 1, &rows, &patch).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        patch.pdp_preps = &good_pdp_preps;
        patch.cdp_preps = &bad_cdp_preps;
        let err = patch_file_image(&mut buf, &layout, 1, &rows, &patch).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");

        patch.cdp_preps = &good_cdp_preps;
        patch.rra_ptrs = &[u64::MAX];
        let err = patch_file_image(&mut buf, &layout, 1, &rows, &patch).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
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
