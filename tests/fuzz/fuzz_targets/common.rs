//! Shared helpers for the P71 fuzz targets.
//!
//! Every helper is written so it can never panic on arbitrary fuzz input:
//! all indexing is modular, all reads are bounds-checked by construction.

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;

use rrrdb::{
    create_with_cur_row, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
    Timestamp,
};

static COUNTER: AtomicU64 = AtomicU64::new(0);

/// Unique scratch file path for one fuzz iteration (pid + counter).
pub fn tmp_path(tag: &str) -> PathBuf {
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    std::env::temp_dir().join(format!("rrrdb_fuzz_{tag}_{}_{n}.rrd", std::process::id()))
}

/// Bytes of a small valid RRD file (1 GAUGE DS, 1 AVERAGE RRA, 10 rows),
/// built once and cached for the whole campaign.
pub fn base_image() -> &'static [u8] {
    static BASE: OnceLock<Vec<u8>> = OnceLock::new();
    BASE.get_or_init(|| {
        let path = tmp_path("base");
        let spec = CreateSpec {
            path: path.clone(),
            start: Timestamp::At(1_700_000_000),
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
        };
        create_with_cur_row(&spec, &[0]).expect("base image creation must succeed");
        let bytes = std::fs::read(&path).expect("base image must be readable");
        let _ = std::fs::remove_file(&path);
        bytes
    })
}

/// Applies between 1 and `max_mutations` pseudo-random mutations to `base`,
/// driven entirely by `data`: byte flips, byte stores, zero stores and
/// truncations. Never panics (modular indexing, `img.len()` re-read each
/// iteration because truncation shrinks the image).
pub fn mutate(base: &[u8], data: &[u8], max_mutations: usize) -> Vec<u8> {
    let mut img = base.to_vec();
    if img.is_empty() || data.is_empty() {
        return img;
    }
    let n = 1 + data[0] as usize % max_mutations;
    let mut c = 1usize;
    for _ in 0..n {
        let op = data[c % data.len()];
        c += 1;
        let mut acc: u64 = 0;
        for _ in 0..8 {
            acc = acc.wrapping_shl(8) | u64::from(data[c % data.len()]);
            c += 1;
        }
        let pos = (acc as usize) % img.len();
        match op % 4 {
            0 => img[pos] ^= 0xFF,
            1 => img[pos] = (acc >> 8) as u8,
            2 => img[pos] = 0,
            _ => img.truncate(pos.max(1)),
        }
    }
    img
}

/// Byte cursor over fuzz input: every read wraps around, so it never panics
/// and always advances — deterministic for a given input.
pub struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    pub fn new(data: &'a [u8]) -> Self {
        Cursor { data, pos: 0 }
    }

    pub fn u8(&mut self) -> u8 {
        let b = if self.data.is_empty() {
            0
        } else {
            self.data[self.pos % self.data.len()]
        };
        self.pos += 1;
        b
    }

    pub fn u64(&mut self) -> u64 {
        let mut v = 0u64;
        for _ in 0..8 {
            v = v.wrapping_shl(8) | u64::from(self.u8());
        }
        v
    }

    pub fn f64(&mut self) -> f64 {
        f64::from_bits(self.u64())
    }

    /// Next `n` bytes (wrapping); used to build a DS name.
    pub fn take(&mut self, n: usize) -> Vec<u8> {
        (0..n).map(|_| self.u8()).collect()
    }

    /// `Some(f64)` or `None`, 50/50.
    pub fn opt_f64(&mut self) -> Option<f64> {
        if self.u8() % 2 == 0 {
            None
        } else {
            Some(self.f64())
        }
    }
}
