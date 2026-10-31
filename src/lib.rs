//! rrrdb — native Rust crate compatible with the RRDtool file format, for RPi-Monitor.
//!
//! V1 scope (ADR-001..007): writes the standard RRD format version `0003`,
//! DS types `GAUGE` and `DERIVE`, little-endian architectures (x86_64, arm64, armhf).
//!
//! P02: minimal RRD file skeleton — header + 1 DS + 1 RRA, no update logic.

// ADR-006: Linux little-endian targets only. The RRD layout written here is
// little-endian (ADR-007); refuse to compile on big-endian hosts instead of
// silently writing unreadable files.
#[cfg(target_endian = "big")]
compile_error!(
    "rrrdb writes little-endian RRD files and only supports little-endian targets (ADR-006)"
);

pub mod api;
pub mod error;

pub use api::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp, UpdateValue,
    DS_NAME_MAX_LEN,
};
pub use error::Error;

use std::fs::OpenOptions;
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
pub(crate) const TIME_T_SIZE: usize = ULONG_SIZE;
const TIME_T_ALIGN: usize = ULONG_ALIGN;

/// Encodes `v` as a little-endian native `unsigned long` of `size` bytes.
/// Returns `None` if `v` does not fit in `size` bytes.
fn encode_ulong(v: u64, size: usize) -> Option<Vec<u8>> {
    match size {
        8 => Some(v.to_le_bytes().to_vec()),
        4 => u32::try_from(v).ok().map(|x| x.to_le_bytes().to_vec()),
        _ => None,
    }
}

/// Encodes `v` as a little-endian native `time_t` of `size` bytes (two's
/// complement). Returns `None` if `v` does not fit in `size` bytes.
fn encode_time_t(v: i64, size: usize) -> Option<Vec<u8>> {
    match size {
        8 => Some((v as u64).to_le_bytes().to_vec()),
        4 => i32::try_from(v)
            .ok()
            .map(|x| (x as u32).to_le_bytes().to_vec()),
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
    ///
    /// Fails with `InvalidInput` if `v` does not fit in a native `unsigned
    /// long` on this target (e.g. > u32::MAX on 32-bit): silently truncating
    /// would corrupt the file layout (ADR-007).
    fn write_ulong(&mut self, v: u64) -> io::Result<()> {
        self.pad_to(ULONG_ALIGN)?;
        let bytes = encode_ulong(v, ULONG_SIZE).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::InvalidInput,
                format!("value {v} does not fit in a {ULONG_SIZE}-byte unsigned long"),
            )
        })?;
        self.write_bytes(&bytes)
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
///
/// ADR-005: never truncates an existing file — fails with
/// [`io::ErrorKind::AlreadyExists`] instead; replacement is an explicit
/// decision of the caller (the `overwrite` option of [`crate::CreateSpec`]).
pub fn write_skeleton(path: &Path, spec: &SkeletonSpec) -> io::Result<()> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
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
    let last_up = encode_time_t(spec.start, TIME_T_SIZE).ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!(
                "start timestamp {} does not fit in a {TIME_T_SIZE}-byte time_t",
                spec.start
            ),
        )
    })?;
    w.write_bytes(&last_up)?; // last_up (time_t)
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
        let _ = std::fs::remove_file(&path);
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
        let _ = std::fs::remove_file(&path);
        let spec = SkeletonSpec::default();
        write_skeleton(&path, &spec).unwrap();

        let meta = std::fs::metadata(&path).unwrap();
        assert_eq!(meta.len() as usize, skeleton_len(spec.row_cnt));

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn skeleton_file_size_matches_skeleton_len_for_several_row_counts() {
        // Guards the duplicated layout logic of write_skeleton vs skeleton_len:
        // any divergence (e.g. row_cnt * 8 vs row_cnt + 8) shows up here.
        for row_cnt in [1u64, 10, 11, 1000] {
            let path = std::env::temp_dir().join(format!("rrrdb_p02_test_size_{row_cnt}.rrd"));
            let _ = std::fs::remove_file(&path);
            let spec = SkeletonSpec {
                row_cnt,
                ..Default::default()
            };
            write_skeleton(&path, &spec).unwrap();
            let meta = std::fs::metadata(&path).unwrap();
            assert_eq!(
                meta.len() as usize,
                skeleton_len(row_cnt),
                "row_cnt={row_cnt}"
            );
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn fixed_str_rejects_too_long_input() {
        let mut buf = Vec::new();
        let mut w = AlignedWriter::new(&mut buf);
        let result = w.write_fixed_str(&"x".repeat(21), 20);
        assert!(result.is_err());
    }

    #[test]
    fn fixed_str_accepts_exactly_len_bytes_without_padding() {
        // Boundary: len == field length must be accepted (not rejected) and
        // produce no padding bytes.
        let mut buf = Vec::new();
        let mut w = AlignedWriter::new(&mut buf);
        w.write_fixed_str(&"x".repeat(20), 20).unwrap();
        assert_eq!(buf, vec![b'x'; 20]);
    }

    #[test]
    fn fixed_str_pads_shorter_input_with_nul() {
        let mut buf = Vec::new();
        let mut w = AlignedWriter::new(&mut buf);
        w.write_fixed_str("ab", 5).unwrap();
        assert_eq!(buf, b"ab\0\0\0");
    }

    #[test]
    fn encode_ulong_rejects_values_too_large_for_the_target_size() {
        assert_eq!(encode_ulong(42, 8).unwrap(), 42u64.to_le_bytes().to_vec());
        assert_eq!(
            encode_ulong(u32::MAX as u64, 4).unwrap(),
            u32::MAX.to_le_bytes().to_vec()
        );
        // 32-bit target: anything above u32::MAX must be rejected, not truncated.
        assert!(encode_ulong(u32::MAX as u64 + 1, 4).is_none());
        assert!(encode_ulong(u64::MAX, 4).is_none());
        // Unsupported sizes are rejected too.
        assert!(encode_ulong(0, 3).is_none());
    }

    #[test]
    fn encode_time_t_rejects_values_too_large_for_the_target_size() {
        assert_eq!(
            encode_time_t(-1, 8).unwrap(),
            (-1i64 as u64).to_le_bytes().to_vec()
        );
        assert_eq!(
            encode_time_t(i64::from(i32::MIN), 4).unwrap(),
            (i32::MIN as u32).to_le_bytes().to_vec()
        );
        assert!(encode_time_t(i64::from(i32::MAX) + 1, 4).is_none());
        assert!(encode_time_t(i64::from(i32::MIN) - 1, 4).is_none());
    }

    #[test]
    fn fits_helpers_match_the_requested_native_size() {
        // Exercised with explicit sizes so the 32-bit rule is tested on every host.
        assert!(fits_ulong(u64::MAX, 8));
        assert!(fits_ulong(u32::MAX as u64, 4));
        assert!(!fits_ulong(u32::MAX as u64 + 1, 4));
        assert!(fits_time_t(i64::MAX, 8));
        assert!(fits_time_t(i64::from(i32::MAX), 4));
        assert!(!fits_time_t(i64::from(i32::MAX) + 1, 4));
    }

    #[test]
    fn write_ulong_accepts_the_full_range_on_64_bit_targets() {
        let mut buf = Vec::new();
        let mut w = AlignedWriter::new(&mut buf);
        w.write_ulong(u64::MAX).unwrap();
        assert_eq!(buf.len(), ULONG_SIZE);
        assert_eq!(&buf[..], &u64::MAX.to_le_bytes()[..ULONG_SIZE]);
    }

    #[test]
    fn write_skeleton_refuses_to_overwrite_an_existing_file() {
        // ADR-005: an existing file must fail with AlreadyExists and its
        // content must be left untouched.
        let path = std::env::temp_dir().join("rrrdb_p02_test_no_overwrite.rrd");
        std::fs::write(&path, b"sentinel").unwrap();
        let err = write_skeleton(&path, &SkeletonSpec::default()).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!(std::fs::read(&path).unwrap(), b"sentinel");
        std::fs::remove_file(&path).unwrap();
    }
}
