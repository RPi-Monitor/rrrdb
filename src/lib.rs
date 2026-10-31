//! rrrdb — native Rust crate compatible with the RRDtool file format, for RPi-Monitor.
//!
//! V1 scope (ADR-001..007): writes the standard RRD format version `0003`,
//! DS types `GAUGE` and `DERIVE`, little-endian architectures (x86_64, arm64, armhf).
//!
//! P02/P30: minimal RRD file skeleton — header + 1 DS + 1 RRA, no update logic.
//! The binary format itself is modeled by the private [`format`] module.

// ADR-006: Linux little-endian targets only. The RRD layout written here is
// little-endian (ADR-007); refuse to compile on big-endian hosts instead of
// silently writing unreadable files.
#[cfg(target_endian = "big")]
compile_error!(
    "rrrdb writes little-endian RRD files and only supports little-endian targets (ADR-006)"
);

pub mod api;
pub mod error;
// ADR-011: the decoding side of the format (AlignedReader, read_magic,
// decode_*) is delivered and round-trip tested in P30 but only called by
// production code from P40 (reading/validating an RRD file). Until then it
// would be flagged dead_code by clippy; this targeted allow is removed in P40.
#[allow(dead_code)]
mod format;

pub use api::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp, UpdateValue,
    DS_NAME_MAX_LEN,
};
pub use error::Error;
pub(crate) use format::{fits_time_t, fits_ulong, TIME_T_SIZE};
pub use format::{FLOAT_COOKIE, RRD_MAGIC, RRD_VERSION, ULONG_SIZE};

use std::fs::OpenOptions;
use std::io::{self, BufWriter, Write};
use std::path::Path;

use format::{
    AlignedWriter, CdpPrep, DsDef, FixedStr, LiveHead, PdpPrep, RraDef, RraPtr, StatHead,
};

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

fn invalid_input(e: format::FormatError) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, e.to_string())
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
    // Build and validate all structures before touching the filesystem, so
    // an invalid spec never leaves a partial file behind.
    let head = StatHead {
        ds_cnt: 1,
        rra_cnt: 1,
        pdp_step: spec.step,
    };
    let ds = DsDef::new(
        spec.ds_name,
        spec.ds_type,
        spec.heartbeat,
        f64::NAN,
        f64::NAN,
    )
    .map_err(invalid_input)?;
    let rra = RraDef {
        cf: FixedStr::new(spec.rra_cf).map_err(invalid_input)?,
        row_cnt: spec.row_cnt,
        pdp_cnt: spec.pdp_cnt,
        xff: spec.xff,
    };
    let live = LiveHead {
        last_up: spec.start,
        last_up_usec: 0,
    };
    let pdp = PdpPrep {
        last_ds: FixedStr::new("").map_err(invalid_input)?,
        scratch: [0.0; format::PAR_COUNT],
    };
    let cdp = CdpPrep {
        scratch: [0.0; format::PAR_COUNT],
    };
    let ptr = RraPtr { cur_row: 0 };

    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    let mut w = AlignedWriter::new(BufWriter::new(file));

    format::write_magic(&mut w)?;
    head.write_to(&mut w)?;
    ds.write_to(&mut w)?;
    rra.write_to(&mut w)?;
    live.write_to(&mut w)?;
    pdp.write_to(&mut w)?;
    cdp.write_to(&mut w)?;
    ptr.write_to(&mut w)?;

    // data: row_cnt * ds_cnt doubles, initialized to NaN (unknown)
    for _ in 0..spec.row_cnt {
        w.write_double(f64::NAN)?;
    }

    w.into_inner().flush()
}

/// Expected total size of the skeleton file for the compilation target,
/// including C alignment padding. Returns `None` if the size overflows.
pub fn skeleton_len(row_cnt: u64) -> Option<usize> {
    format::compute_layout(1, 1, &[row_cnt]).map(|l| l.total_len)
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
        let cookie_off = format::align_up(9usize, format::DOUBLE_ALIGN);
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
        assert_eq!(meta.len() as usize, skeleton_len(spec.row_cnt).unwrap());

        std::fs::remove_file(&path).unwrap();
    }

    #[test]
    fn skeleton_file_size_matches_skeleton_len_for_several_row_counts() {
        // Guards the layout logic of write_skeleton vs compute_layout:
        // any divergence shows up here.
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
                skeleton_len(row_cnt).unwrap(),
                "row_cnt={row_cnt}"
            );
            std::fs::remove_file(&path).unwrap();
        }
    }

    #[test]
    fn skeleton_len_is_none_on_overflow() {
        assert!(skeleton_len(u64::MAX).is_none());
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

    #[test]
    fn write_skeleton_rejects_too_long_ds_name() {
        let path = std::env::temp_dir().join("rrrdb_p02_test_long_name.rrd");
        let _ = std::fs::remove_file(&path);
        let spec = SkeletonSpec {
            ds_name: "this_name_is_way_too_long",
            ..Default::default()
        };
        let err = write_skeleton(&path, &spec).unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::InvalidInput);
        // No partial file must be left behind.
        assert!(!path.exists());
    }
}
