//! P71 — deterministic fuzzing of the input paths (PLAN.md Jalon 7 —
//! hardening; STRATEGIE_TESTS.md §4.F): the file reader, `update` on
//! corrupted files and `CreateSpec::validate` are fed mutated inputs from a
//! fixed-seed PRNG, so every `cargo test` run replays exactly the same cases.
//!
//! These are the in-CI replays of the `tests/fuzz/` cargo-fuzz campaigns:
//! any crash found by libfuzzer is minimized there and added here as a
//! regression case with its seed.
//!
//! Invariants checked (not just "does not panic"):
//! - a successfully parsed file keeps the reader contract: ring pointers in
//!   bounds, section counts consistent with the parsed vectors, input length
//!   equal to the computed layout;
//! - `update` on a corrupted file either fails with the file **byte
//!   identical** (atomicity, ADR-018/ADR-024) or succeeds and leaves a file
//!   that still parses;
//! - `CreateSpec::validate` never panics on arbitrary decoded specs.

use std::path::Path;

use crate::common::{create_det, minimal_spec, temp_dir};
use rrrdb::{update, CreateSpec, DataSourceSpec, DsType, RrdState, Timestamp, UpdateValue};

/// Number of generated cases per property.
const CASES: u64 = 300;

/// Base seed; each property mixes in its own tag (same scheme as P70).
const BASE_SEED: u64 = 0xC0FF_EE42_1337_0001;

/// xorshift64* PRNG: deterministic, std-only, identical on all targets.
struct Rng(u64);

impl Rng {
    fn new(seed: u64) -> Self {
        Rng(seed | 1) // a zero state would stay zero forever
    }

    fn next_u64(&mut self) -> u64 {
        let mut x = self.0;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.0 = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }

    /// Uniform in `[0, n)`.
    fn below(&mut self, n: u64) -> u64 {
        self.next_u64() % n
    }

    /// Uniform in `[lo, hi]`, inclusive.
    fn range(&mut self, lo: u64, hi: u64) -> u64 {
        lo + self.below(hi - lo + 1)
    }
}

/// Per-case seed: stable across runs and target widths.
fn case_seed(prop_tag: u64, case: u64) -> u64 {
    BASE_SEED
        ^ prop_tag.wrapping_mul(0xA076_1D64_78BD_642F)
        ^ case.wrapping_mul(0x9E37_79B9_7F4A_7C15)
}

/// Applies between 1 and `max_mutations` mutations to `base`, driven by
/// `rng`: byte flips, byte stores, zero stores and truncations.
fn mutate(rng: &mut Rng, base: &[u8], max_mutations: usize) -> Vec<u8> {
    let mut img = base.to_vec();
    let n = 1 + rng.below(max_mutations as u64) as usize;
    for _ in 0..n {
        let pos = rng.below(img.len() as u64) as usize;
        match rng.below(4) {
            0 => img[pos] ^= 0xFF,
            1 => img[pos] = rng.next_u64() as u8,
            2 => img[pos] = 0,
            _ => {
                let new_len = rng.range(1, img.len() as u64) as usize;
                img.truncate(new_len);
            }
        }
    }
    img
}

/// Reader-contract invariants that must hold for every accepted file.
fn assert_reader_contract(state: &RrdState, input_len: usize) {
    assert_eq!(state.ds_defs.len(), state.ds_cnt as usize);
    assert_eq!(state.rra_defs.len(), state.rra_cnt as usize);
    assert_eq!(state.pdp_preps.len(), state.ds_cnt as usize);
    assert_eq!(
        state.cdp_preps.len(),
        state.ds_cnt as usize * state.rra_cnt as usize
    );
    assert_eq!(state.rra_ptrs.len(), state.rra_cnt as usize);
    for (i, &cur) in state.rra_ptrs.iter().enumerate() {
        assert!(
            cur < state.rra_defs[i].row_cnt,
            "rra_ptr[{i}]={cur} out of bounds (row_cnt={})",
            state.rra_defs[i].row_cnt
        );
    }
    assert_eq!(state.layout.total_len, input_len);
}

/// Bytes of a small valid RRD file written through the public API.
fn valid_image(path: &Path) -> Vec<u8> {
    create_det(&minimal_spec(path)).unwrap();
    std::fs::read(path).unwrap()
}

#[test]
fn fuzz_reader_raw_bytes_never_panic() {
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(1, case));
        let len = rng.below(4096);
        let mut buf = vec![0u8; len as usize];
        for b in &mut buf {
            *b = rng.next_u64() as u8;
        }
        if let Ok(state) = RrdState::from_bytes(&buf) {
            assert_reader_contract(&state, buf.len());
        }
    }
}

#[test]
fn fuzz_reader_mutated_valid_image_keeps_contract() {
    let dir = temp_dir("p71", "reader_mut");
    let base = valid_image(&dir.path().join("base.rrd"));
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(2, case));
        let img = mutate(&mut rng, &base, 64);
        if let Ok(state) = RrdState::from_bytes(&img) {
            assert_reader_contract(&state, img.len());
        }
    }
}

#[test]
fn fuzz_update_on_mutated_file_is_atomic_or_keeps_valid_file() {
    let dir = temp_dir("p71", "update_mut");
    let base = valid_image(&dir.path().join("base.rrd"));
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(3, case));
        let img = mutate(&mut rng, &base, 32);
        let path = dir.path().join(format!("case_{case}.rrd"));
        std::fs::write(&path, &img).unwrap();

        let ts = if rng.below(2) == 0 {
            Timestamp::At(1_700_000_000 + rng.below(1_000_000) as i64)
        } else {
            Timestamp::Now
        };
        let values = match rng.below(3) {
            0 => vec![UpdateValue::Unknown],
            1 => vec![UpdateValue::Value(rng.next_u64() as f64)],
            _ => vec![UpdateValue::Value(f64::from_bits(rng.next_u64()))],
        };

        match update(&path, ts, &values) {
            // ADR-018/ADR-024: a failed update leaves the file byte-identical.
            Err(_) => assert_eq!(
                std::fs::read(&path).unwrap(),
                img,
                "case {case}: file modified by a failed update"
            ),
            // A successful update must leave a file that still parses.
            Ok(()) => {
                let state = RrdState::open(&path).unwrap_or_else(|e| {
                    panic!("case {case}: file no longer parses after a successful update: {e}")
                });
                assert_reader_contract(&state, std::fs::metadata(&path).unwrap().len() as usize);
            }
        }
    }
}

#[test]
fn fuzz_spec_validate_never_panics() {
    use rrrdb::{ArchiveSpec, ConsolidationFunction};
    const CFS: [ConsolidationFunction; 4] = [
        ConsolidationFunction::Average,
        ConsolidationFunction::Maximum,
        ConsolidationFunction::Minimum,
        ConsolidationFunction::Last,
    ];
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(4, case));
        let ds_cnt = rng.range(1, 3);
        let mut data_sources = Vec::with_capacity(ds_cnt as usize);
        for _ in 0..ds_cnt {
            let name_len = rng.range(1, 24);
            let name: String = (0..name_len)
                .map(|_| rng.next_u64() as u8 as char)
                .collect();
            let ds_type = if rng.below(2) == 0 {
                DsType::Gauge
            } else {
                DsType::Derive
            };
            let opt = |rng: &mut Rng| -> Option<f64> {
                if rng.below(2) == 0 {
                    None
                } else {
                    Some(f64::from_bits(rng.next_u64()))
                }
            };
            data_sources.push(DataSourceSpec {
                name,
                ds_type,
                heartbeat: rng.next_u64(),
                min: opt(&mut rng),
                max: opt(&mut rng),
            });
        }
        let rra_cnt = rng.range(1, 3);
        let archives = (0..rra_cnt)
            .map(|_| ArchiveSpec {
                cf: CFS[rng.below(CFS.len() as u64) as usize],
                xff: f64::from_bits(rng.next_u64()),
                pdp_per_cdp: rng.next_u64(),
                rows: rng.next_u64(),
            })
            .collect();
        let spec = CreateSpec {
            path: Path::new("/nonexistent/rrrdb_p71_fuzz.rrd").to_path_buf(),
            start: Timestamp::At(rng.next_u64() as i64),
            step: rng.next_u64(),
            data_sources,
            archives,
            overwrite: true,
        };
        // Must return Ok or a structured error, never panic.
        let _ = spec.validate();
    }
}

#[test]
fn fuzz_time_resolve_time_never_panics_and_keeps_contract() {
    // P111 regression replay of the `fuzz_time` cargo-fuzz target: temporal
    // resolution on near-valid files with extreme timestamps must return a
    // structured Result, never panic, and keep the ResolvedTime invariants.
    let dir = temp_dir("p71", "time");
    let base = valid_image(&dir.path().join("base.rrd"));
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(5, case));
        let img = mutate(&mut rng, &base, 64);
        let Ok(state) = RrdState::from_bytes(&img) else {
            continue;
        };
        let at = match rng.below(4) {
            0 => i64::MAX,
            1 => i64::MIN,
            2 => -(rng.next_u64() as i64), // pre-epoch timestamp
            _ => rng.next_u64() as i64,
        };
        let ts = if rng.below(2) == 0 {
            Timestamp::At(at)
        } else {
            Timestamp::Now
        };
        if let Ok(r) = state.resolve_time(ts) {
            assert!(r.at > state.last_up, "case {case}: at <= last_up");
            assert!(r.elapsed > 0, "case {case}: elapsed == 0");
            assert_eq!(r.elapsed, (r.at - state.last_up) as u64, "case {case}");
            assert_eq!(r.steps_elapsed, r.elapsed / state.pdp_step, "case {case}");
            assert_eq!(
                r.elapsed,
                r.steps_elapsed * state.pdp_step + r.step_offset,
                "case {case}"
            );
            assert!(r.step_offset < state.pdp_step, "case {case}");
        }
    }
}

#[test]
fn fuzz_time_raw_bytes_never_panic() {
    // Purely random input files through resolve_time as well.
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(6, case));
        let len = rng.below(4096);
        let mut buf = vec![0u8; len as usize];
        for b in &mut buf {
            *b = rng.next_u64() as u8;
        }
        if let Ok(state) = RrdState::from_bytes(&buf) {
            let _ = state.resolve_time(Timestamp::At(rng.next_u64() as i64));
            let _ = state.resolve_time(Timestamp::Now);
        }
    }
}
