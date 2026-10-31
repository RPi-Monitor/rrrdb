//! rrrdb — native Rust crate compatible with the RRDtool file format, for RPi-Monitor.
//!
//! V1 scope (ADR-001..007): writes the standard RRD format version `0003`,
//! DS types `GAUGE` and `DERIVE`, little-endian architectures (x86_64, arm64, armhf).
//!
//! P02: minimal RRD file skeleton — header + 1 DS + 1 RRA, no update logic.

pub mod api;
pub mod error;

pub use api::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp, UpdateValue,
    DS_NAME_MAX_LEN,
};
pub use error::Error;

use std::fs::File;
use std::io::{self, BufWriter, Write};
use std::path::Path;

/// RRD format magic float. Readers (rrdtool, javascriptrrd) use it to detect
/// the native integer size and the file endianness.
pub const FLOAT_COOKIE: f64 = 8.642135e+130;

/// RRD format version written by this crate (ADR-002): 4 characters + NUL.
pub const RRD_VERSION: [u8; 5] = *b"0003\0";

/// RRD file magic (4 bytes: `RRD` + NUL).
pub const RRD_MAGIC: [u8; 4] = *b"RRD\0";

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
const ULONG_ALIGN: usize = 8;
/// Alignment of a native C `unsigned long` on the target (32-bit).
#[cfg(target_pointer_width = "32")]
const ULONG_ALIGN: usize = 4;

/// On Linux, C `time_t` has the same size/alignment as `long`.
const TIME_T_SIZE: usize = ULONG_SIZE;
const TIME_T_ALIGN: usize = ULONG_ALIGN;

/// Alignment of a native C `double` on the target (8 on x86_64, arm64 and armhf EABI).
const DOUBLE_ALIGN: usize = std::mem::align_of::<f64>();

/// Number of `par[10]` doubles in each header structure.
const PAR_COUNT: usize = 10;

/// Fixed length of a DS name (`ds_nam[20]`).
const DS_NAM_LEN: usize = 20;
/// Fixed length of a DS type (`dst[20]`).
const DST_LEN: usize = 20;
/// Fixed length of a CF name (`cf_nam[20]`).
const CF_NAM_LEN: usize = 20;
/// Fixed length of `last_ds[30]` in `pdp_prep`.
const LAST_DS_LEN: usize = 30;

/// Writer that tracks the current position and inserts C alignment padding
/// (the RRD format reuses the native memory layout, ADR-007).
struct AlignedWriter<W: Write> {
    inner: W,
    pos: usize,
}

impl<W: Write> AlignedWriter<W> {
    fn new(inner: W) -> Self {
        Self { inner, pos: 0 }
    }

    /// Writes bytes and advances the position.
    fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        self.inner.write_all(bytes)?;
        self.pos += bytes.len();
        Ok(())
    }

    /// Inserts padding (zeros) up to the requested alignment, as a C compiler
    /// would for the next field of a `repr(C)` struct.
    fn pad_to(&mut self, align: usize) -> io::Result<()> {
        let rem = self.pos % align;
        if rem != 0 {
            let pad = align - rem;
            self.write_bytes(&vec![0u8; pad])?;
        }
        Ok(())
    }

    /// Writes a native `unsigned long` (little-endian, native size/alignment).
    fn write_ulong(&mut self, v: u64) -> io::Result<()> {
        self.pad_to(ULONG_ALIGN)?;
        let bytes: &[u8] = match ULONG_SIZE {
            8 => &v.to_le_bytes(),
            4 => &(v as u32).to_le_bytes(),
            _ => unreachable!("ULONG_SIZE is 4 or 8"),
        };
        self.write_bytes(bytes)
    }

    /// Writes a native `double` (little-endian, native alignment).
    fn write_double(&mut self, v: f64) -> io::Result<()> {
        self.pad_to(DOUBLE_ALIGN)?;
        self.write_bytes(&v.to_le_bytes())
    }

    /// Writes a fixed-length string field, NUL-padded.
    fn write_fixed_str(&mut self, s: &str, len: usize) -> io::Result<()> {
        let bytes = s.as_bytes();
        if bytes.len() > len {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("string too long ({} > {})", bytes.len(), len),
            ));
        }
        self.write_bytes(bytes)?;
        let pad = len - bytes.len();
        if pad > 0 {
            self.write_bytes(&vec![0u8; pad])?;
        }
        Ok(())
    }

    /// Writes `par[10]`: `par[0]` = `first`, the rest zero.
    fn write_par(&mut self, first: f64) -> io::Result<()> {
        self.write_double(first)?;
        for _ in 1..PAR_COUNT {
            self.write_double(0.0)?;
        }
        Ok(())
    }
}

/// Parameters of the P02 skeleton: 1 `GAUGE` DS, 1 `AVERAGE` RRA.
pub struct SkeletonSpec {
    /// Base step in seconds (`pdp_step`).
    pub step: u64,
    /// Start timestamp (`last_up`).
    pub start: i64,
    /// Data source name.
    pub ds_name: &'static str,
    /// Data source type (`GAUGE` or `DERIVE` in V1).
    pub ds_type: &'static str,
    /// DS heartbeat in seconds.
    pub heartbeat: f64,
    /// RRA consolidation function (`AVERAGE` in V1).
    pub rra_cf: &'static str,
    /// RRA `xff` factor.
    pub xff: f64,
    /// Number of PDPs per consolidated point.
    pub pdp_cnt: u64,
    /// Number of RRA rows.
    pub row_cnt: u64,
}

impl Default for SkeletonSpec {
    fn default() -> Self {
        Self {
            step: 10,
            start: 0,
            ds_name: "value",
            ds_type: "GAUGE",
            heartbeat: 600.0,
            rra_cf: "AVERAGE",
            xff: 0.5,
            pdp_cnt: 1,
            row_cnt: 10,
        }
    }
}

/// Writes a minimal RRD file skeleton, version `0003`: header, 1 DS, 1 RRA,
/// `prep` structures and pointer, then data initialized to NaN (unknown).
///
/// No update computation is performed (P02).
pub fn write_skeleton(path: &Path, spec: &SkeletonSpec) -> io::Result<()> {
    let file = File::create(path)?;
    let mut w = AlignedWriter::new(BufWriter::new(file));

    // --- stat_head ---
    w.write_bytes(&RRD_MAGIC)?;
    w.write_bytes(&RRD_VERSION)?;
    w.write_double(FLOAT_COOKIE)?; // implicit padding before the double
    w.write_ulong(1)?; // ds_cnt
    w.write_ulong(1)?; // rra_cnt
    w.write_ulong(spec.step)?; // pdp_step
    w.write_par(0.0)?; // par[10] of the header (unused in 0003)

    // --- ds_def[1] ---
    w.write_fixed_str(spec.ds_name, DS_NAM_LEN)?;
    w.write_fixed_str(spec.ds_type, DST_LEN)?;
    // par[0] = heartbeat, par[1] = min (NaN = U), par[2] = max (NaN = U)
    w.write_double(spec.heartbeat)?;
    w.write_double(f64::NAN)?;
    w.write_double(f64::NAN)?;
    for _ in 3..PAR_COUNT {
        w.write_double(0.0)?;
    }

    // --- rra_def[1] ---
    w.write_fixed_str(spec.rra_cf, CF_NAM_LEN)?;
    w.write_ulong(spec.row_cnt)?;
    w.write_ulong(spec.pdp_cnt)?;
    w.write_par(spec.xff)?; // par[0] = xff

    // --- live_head (version 0003: last_up + last_up_usec) ---
    w.pad_to(TIME_T_ALIGN)?;
    w.write_bytes(&(spec.start as u64).to_le_bytes()[..TIME_T_SIZE])?; // last_up (time_t)
    w.write_ulong(0)?; // last_up_usec

    // --- pdp_prep[1] ---
    w.write_fixed_str("", LAST_DS_LEN)?; // last_ds empty
    w.write_par(0.0)?; // scratch[10]

    // --- cdp_prep[1] ---
    w.write_par(0.0)?; // scratch[10]

    // --- rra_ptr[1] ---
    w.write_ulong(0)?; // cur_row

    // --- data: row_cnt * ds_cnt doubles, initialized to NaN (unknown) ---
    for _ in 0..spec.row_cnt {
        w.write_double(f64::NAN)?;
    }

    w.inner.flush()
}

/// Expected total size of the skeleton file for the compilation target,
/// including C alignment padding.
pub fn skeleton_len(row_cnt: u64) -> usize {
    fn align_up(v: usize, align: usize) -> usize {
        v.div_ceil(align) * align
    }
    let mut pos = 0;
    // stat_head
    pos += 4 + 5;
    pos = align_up(pos, DOUBLE_ALIGN) + 8; // float_cookie
    pos += 3 * ULONG_SIZE; // ds_cnt, rra_cnt, pdp_step
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8; // par[10]
                                                       // ds_def
    pos += DS_NAM_LEN + DST_LEN;
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // rra_def
    pos += CF_NAM_LEN;
    pos = align_up(pos, ULONG_ALIGN) + 2 * ULONG_SIZE; // row_cnt, pdp_cnt
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // live_head
    pos = align_up(pos, TIME_T_ALIGN) + 2 * TIME_T_SIZE;
    // pdp_prep
    pos += LAST_DS_LEN;
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // cdp_prep
    pos = align_up(pos, DOUBLE_ALIGN) + PAR_COUNT * 8;
    // rra_ptr
    pos = align_up(pos, ULONG_ALIGN) + ULONG_SIZE;
    // data
    pos = align_up(pos, DOUBLE_ALIGN) + row_cnt as usize * 8;
    pos
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn skeleton_file_has_valid_magic_and_version() {
        let dir = std::env::temp_dir();
        let path = dir.join("rrrdb_p02_test_magic.rrd");
        let spec = SkeletonSpec::default();
        write_skeleton(&path, &spec).unwrap();

        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[0..4], b"RRD\0");
        assert_eq!(&bytes[4..9], b"0003\0");
        // float_cookie aligned on DOUBLE_ALIGN after magic+version
        let cookie_off = 9usize.div_ceil(DOUBLE_ALIGN) * DOUBLE_ALIGN;
        let cookie = f64::from_le_bytes(bytes[cookie_off..cookie_off + 8].try_into().unwrap());
        assert_eq!(cookie, FLOAT_COOKIE);

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn skeleton_file_has_expected_size() {
        let dir = std::env::temp_dir();
        let path = dir.join("rrrdb_p02_test_size.rrd");
        let spec = SkeletonSpec::default();
        write_skeleton(&path, &spec).unwrap();

        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len() as usize, skeleton_len(spec.row_cnt));

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn fixed_str_rejects_too_long_input() {
        let mut buf = Vec::new();
        let mut w = AlignedWriter::new(&mut buf);
        let result = w.write_fixed_str(&"x".repeat(21), 20);
        assert!(result.is_err());
    }
}
