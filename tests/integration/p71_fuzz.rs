//! P71 — deterministic fuzzing of the input paths (PLAN.md Jalon 7 —
//! hardening; docs/testing-strategy.md §4.F): the file reader, `update` on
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
//!   identical** (atomicity, ADR-018/ADR-0018) or succeeds and leaves a file
//!   that still parses;
//! - `CreateSpec::validate` never panics on arbitrary decoded specs.

use std::path::Path;

use crate::common::{case_seed, create_det, temp_dir, Rng, CFS, INPUT_DS_TYPES};
use rrrdb::{
    update, ArchiveSpec, ComputeExpression, ConsolidationFunction, CreateSpec, DataSourceSpec,
    Error, RrdState, Timestamp, UpdateValue,
};

/// Number of generated cases per property.
const CASES: u64 = 300;

/// Base seed; each property mixes in its own tag (same scheme as P70).
const BASE_SEED: u64 = 0xC0FF_EE42_1337_0001;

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

/// Small valid RRD spec with every DS type: one input DS per type plus one
/// COMPUTE DS over the first and third inputs (mirrors the fuzz harness base
/// image).
fn all_types_spec(path: &Path) -> CreateSpec {
    let mut data_sources: Vec<DataSourceSpec> = INPUT_DS_TYPES
        .iter()
        .enumerate()
        .map(|(i, &ds_type)| DataSourceSpec::input(format!("ds{i}"), ds_type, 600, None, None))
        .collect();
    data_sources.push(DataSourceSpec::compute(
        "sum",
        vec![
            ComputeExpression::DataSource("ds0".into()),
            ComputeExpression::DataSource("ds2".into()),
            ComputeExpression::Add,
        ],
    ));
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(10),
        step: 10,
        data_sources,
        archives: vec![ArchiveSpec {
            cf: ConsolidationFunction::Average,
            xff: 0.5,
            pdp_per_cdp: 1,
            rows: 10,
        }],
        overwrite: false,
    }
}

/// Bytes of a small valid RRD file (all DS types) written through the public
/// API.
fn valid_image(path: &Path) -> Vec<u8> {
    create_det(&all_types_spec(path)).unwrap();
    std::fs::read(path).unwrap()
}

/// Asserts that one `update` call either failed with the file byte-identical
/// (atomicity, ADR-018/ADR-0018) or succeeded and left a file that still
/// satisfies the reader contract. Returns whether the update succeeded.
fn assert_update_atomic_or_valid(
    path: &Path,
    before: &[u8],
    result: Result<(), Error>,
    ctx: &str,
) -> bool {
    match result {
        Err(_) => {
            assert_eq!(
                std::fs::read(path).unwrap(),
                before,
                "{ctx}: file modified by a failed update"
            );
            false
        }
        Ok(()) => {
            let state = RrdState::open(path).unwrap_or_else(|e| {
                panic!("{ctx}: file no longer parses after a successful update: {e}")
            });
            assert_reader_contract(&state, std::fs::metadata(path).unwrap().len() as usize);
            true
        }
    }
}

#[test]
fn fuzz_reader_raw_bytes_never_panic() {
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 1, case));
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
        let mut rng = Rng::new(case_seed(BASE_SEED, 2, case));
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
        let mut rng = Rng::new(case_seed(BASE_SEED, 3, case));
        let img = mutate(&mut rng, &base, 32);
        let path = dir.path().join(format!("case_{case}.rrd"));
        std::fs::write(&path, &img).unwrap();

        let ts = if rng.below(2) == 0 {
            Timestamp::At(1_700_000_000 + rng.below(1_000_000) as i64)
        } else {
            Timestamp::Now
        };
        // One value per input (non-COMPUTE) DS, mirroring the fuzz target.
        let values: Vec<UpdateValue> = (0..INPUT_DS_TYPES.len())
            .map(|_| match rng.below(4) {
                0 => UpdateValue::Unknown,
                1 => UpdateValue::Value(rng.below(1000) as f64),
                2 => UpdateValue::Value(rng.next_u64() as f64),
                _ => UpdateValue::Value(f64::from_bits(rng.next_u64())),
            })
            .collect();
        // Sometimes submit a wrong-length vector to exercise that rejection
        // path as the fuzz target does.
        let submitted: &[UpdateValue] = if rng.below(4) == 0 {
            &values[..1]
        } else {
            &values
        };

        let result = update(&path, ts, submitted);
        assert_update_atomic_or_valid(&path, &img, result, &format!("case {case}"));
    }
}

#[test]
fn fuzz_update_all_types_valid_file_keeps_contract() {
    let dir = temp_dir("p71", "update_valid");
    let base = valid_image(&dir.path().join("base.rrd"));
    let mut succeeded = 0u64;
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 7, case));
        let path = dir.path().join(format!("case_{case}.rrd"));
        std::fs::write(&path, &base).unwrap();
        let ts = Timestamp::At(10 + rng.range(1, 500) as i64 * 10);
        let values: Vec<UpdateValue> = (0..INPUT_DS_TYPES.len())
            .map(|_| {
                if rng.below(5) == 0 {
                    UpdateValue::Unknown
                } else {
                    match rng.below(4) {
                        0 => UpdateValue::Value(rng.below(10_000) as f64),
                        1 => UpdateValue::Value(rng.below(10_000) as f64 / 4.0),
                        2 => UpdateValue::Value(-(rng.below(10_000) as f64)),
                        _ => UpdateValue::Value(f64::from_bits(rng.next_u64())),
                    }
                }
            })
            .collect();
        let result = update(&path, ts, &values);
        if assert_update_atomic_or_valid(&path, &base, result, &format!("case {case}")) {
            succeeded += 1;
        }
    }
    assert!(
        succeeded > 0,
        "valid all-types updates never succeeded in the campaign"
    );
}

/// Characters accepted by the data source name rule (`[A-Za-z0-9_-]`).
const NAME_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";

/// Builds a mostly valid data source name; one in ten exceeds
/// `DS_NAME_MAX_LEN` to keep the length-rejection path exercised.
fn random_name(rng: &mut Rng) -> String {
    let len = if rng.below(10) == 0 {
        rng.range(20, 27) as usize
    } else {
        rng.range(1, 19) as usize
    };
    (0..len)
        .map(|_| NAME_CHARS[rng.below(NAME_CHARS.len() as u64) as usize] as char)
        .collect()
}

/// Pushes one constant or data-source operand: either an earlier DS or an
/// unavailable name, so both reference branches are exercised.
fn push_operand(
    rng: &mut Rng,
    data_sources: &[DataSourceSpec],
    program: &mut Vec<ComputeExpression>,
) {
    let token = match rng.below(4) {
        0 => ComputeExpression::Constant(rng.next_u64() as i16),
        1 | 2 => {
            if data_sources.is_empty() {
                ComputeExpression::DataSource(format!("p{}", rng.below(4)))
            } else {
                let idx = rng.below(data_sources.len() as u64) as usize;
                ComputeExpression::DataSource(data_sources[idx].name().to_string())
            }
        }
        _ => ComputeExpression::DataSource(format!("missing{}", rng.below(4))),
    };
    program.push(token);
}

/// Generates a structurally valid 1..=19 instruction COMPUTE program leaving one
/// stack value, so reference validation is reached instead of stack rejection.
fn random_valid_expression(
    rng: &mut Rng,
    data_sources: &[DataSourceSpec],
) -> Vec<ComputeExpression> {
    let target = rng.range(1, 19) as usize;
    let mut program = Vec::with_capacity(target);
    push_operand(rng, data_sources, &mut program);
    let mut depth = 1usize;
    while program.len() < target {
        let remaining = target - program.len();
        let can_push = remaining > depth;
        let can_unary = remaining >= depth;
        let can_binary = depth >= 2 && remaining >= depth - 1;
        let can_if = depth >= 3 && remaining >= depth - 2;
        let choices = usize::from(can_push)
            + usize::from(can_unary)
            + usize::from(can_binary)
            + usize::from(can_if);
        let mut pick = rng.below(choices as u64) as usize;
        if can_push {
            if pick == 0 {
                push_operand(rng, data_sources, &mut program);
                depth += 1;
                continue;
            }
            pick -= 1;
        }
        if can_unary {
            if pick == 0 {
                program.push(ComputeExpression::IsUnknown);
                continue;
            }
            pick -= 1;
        }
        if can_binary {
            if pick == 0 {
                program.push(match rng.below(5) {
                    0 => ComputeExpression::Add,
                    1 => ComputeExpression::Subtract,
                    2 => ComputeExpression::Multiply,
                    3 => ComputeExpression::Divide,
                    _ => ComputeExpression::GreaterThan,
                });
                depth -= 1;
                continue;
            }
            pick -= 1;
        }
        debug_assert!(can_if && pick == 0);
        program.push(ComputeExpression::If);
        depth -= 2;
    }
    assert_eq!(
        depth, 1,
        "valid COMPUTE program generator must leave one value"
    );
    program
}

/// Generates an arbitrary instruction sequence, usually invalid for the stack.
fn random_raw_expression(rng: &mut Rng) -> Vec<ComputeExpression> {
    let len = rng.below(23) as usize;
    let mut expression = Vec::with_capacity(len);
    for _ in 0..len {
        expression.push(match rng.below(9) {
            0 => ComputeExpression::DataSource(format!("ds{}", rng.below(4))),
            1 => ComputeExpression::Constant(rng.next_u64() as i16),
            2 => ComputeExpression::Add,
            3 => ComputeExpression::Subtract,
            4 => ComputeExpression::Multiply,
            5 => ComputeExpression::Divide,
            6 => ComputeExpression::IsUnknown,
            7 => ComputeExpression::GreaterThan,
            _ => ComputeExpression::If,
        });
    }
    expression
}

#[test]
fn fuzz_spec_validate_never_panics() {
    let mut accepted = 0u64;
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 4, case));
        let ds_cnt = rng.range(1, 3);
        let mut data_sources: Vec<DataSourceSpec> = Vec::with_capacity(ds_cnt as usize);
        for _ in 0..ds_cnt {
            let name = random_name(&mut rng);
            if rng.below(4) == 0 {
                let expression = if rng.below(2) == 0 {
                    random_raw_expression(&mut rng)
                } else {
                    random_valid_expression(&mut rng, &data_sources)
                };
                data_sources.push(DataSourceSpec::compute(name, expression));
            } else {
                let ds_type = INPUT_DS_TYPES[rng.below(INPUT_DS_TYPES.len() as u64) as usize];
                let valid_shape = rng.below(2) == 0;
                let heartbeat = if valid_shape {
                    rng.range(1, 1_000_000)
                } else {
                    rng.next_u64()
                };
                let opt = |rng: &mut Rng| -> Option<f64> {
                    if rng.below(2) == 0 {
                        None
                    } else {
                        Some(f64::from_bits(rng.next_u64()))
                    }
                };
                data_sources.push(DataSourceSpec::Input {
                    name,
                    ds_type,
                    heartbeat,
                    min: opt(&mut rng),
                    max: opt(&mut rng),
                });
            }
        }
        let valid_shape = rng.below(2) == 0;
        let rra_cnt = rng.range(1, 2);
        let archives = (0..rra_cnt)
            .map(|_| {
                let xff = if valid_shape {
                    rng.below(1000) as f64 / 1000.0
                } else {
                    f64::from_bits(rng.next_u64())
                };
                let pdp_per_cdp = if valid_shape {
                    rng.range(1, 100)
                } else {
                    rng.next_u64()
                };
                let rows = if valid_shape {
                    rng.range(1, 100)
                } else {
                    rng.next_u64()
                };
                ArchiveSpec {
                    cf: CFS[rng.below(CFS.len() as u64) as usize],
                    xff,
                    pdp_per_cdp,
                    rows,
                }
            })
            .collect();
        let (step, start) = if valid_shape {
            (
                rng.range(1, 1000),
                Timestamp::At(rng.range(1, 1_000_000) as i64),
            )
        } else {
            (rng.next_u64(), Timestamp::At(rng.next_u64() as i64))
        };
        let spec = CreateSpec {
            path: Path::new("/nonexistent/rrrdb_p71_fuzz.rrd").to_path_buf(),
            start,
            step,
            data_sources,
            archives,
            overwrite: true,
        };
        if spec.validate().is_ok() {
            accepted += 1;
        }
    }
    assert!(accepted > 0, "campaign produced no valid generated specs");
}

#[test]
fn fuzz_time_resolve_time_never_panics_and_keeps_contract() {
    // P111 regression replay of the `fuzz_time` cargo-fuzz target: temporal
    // resolution on near-valid files with extreme timestamps must return a
    // structured Result, never panic, and keep the ResolvedTime invariants.
    let dir = temp_dir("p71", "time");
    let base = valid_image(&dir.path().join("base.rrd"));
    for case in 0..CASES {
        let mut rng = Rng::new(case_seed(BASE_SEED, 5, case));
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
        let mut rng = Rng::new(case_seed(BASE_SEED, 6, case));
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
