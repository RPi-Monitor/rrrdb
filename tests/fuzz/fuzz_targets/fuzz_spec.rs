//! P71 fuzz target: `CreateSpec::validate` on a spec decoded from raw fuzz
//! bytes must return a structured `Error` or `Ok`, never panic. Validation is
//! pure (no filesystem access), so the path is a dummy. The generator covers
//! every DS type, including COMPUTE data sources with both invalid and
//! structurally valid COMPUTE programs over earlier data sources.

#![no_main]

use std::path::PathBuf;

use libfuzzer_sys::fuzz_target;
use rrrdb::{
    ArchiveSpec, ComputeExpression, ConsolidationFunction, CreateSpec, DataSourceSpec, Timestamp,
};

mod common;

const CFS: [ConsolidationFunction; 4] = [
    ConsolidationFunction::Average,
    ConsolidationFunction::Maximum,
    ConsolidationFunction::Minimum,
    ConsolidationFunction::Last,
];

/// Characters accepted by the data source name rule (`[A-Za-z0-9_-]`).
const NAME_CHARS: &[u8] = b"abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789_-";

/// Builds a data source name from valid characters; lengths 20..=24 exercise
/// the length rejection while shorter names reach deeper validation.
fn fuzz_name(c: &mut common::Cursor<'_>) -> String {
    let len = 1 + c.u8() as usize % 24;
    (0..len)
        .map(|_| NAME_CHARS[(c.u8() as usize) % NAME_CHARS.len()] as char)
        .collect()
}

/// Pushes one constant or data-source operand. References point either to an
/// earlier data source or to a name that is unavailable, so both reference
/// checks are reachable.
fn push_operand(
    c: &mut common::Cursor<'_>,
    data_sources: &[DataSourceSpec],
    program: &mut Vec<ComputeExpression>,
) {
    let token = match c.u8() % 4 {
        0 => ComputeExpression::Constant(c.u64() as i16),
        1 | 2 => {
            if data_sources.is_empty() {
                ComputeExpression::DataSource(format!("p{}", c.u8() % 4))
            } else {
                let idx = (c.u8() as usize) % data_sources.len();
                ComputeExpression::DataSource(data_sources[idx].name().to_string())
            }
        }
        _ => ComputeExpression::DataSource(format!("missing{}", c.u8() % 4)),
    };
    program.push(token);
}

/// Generates a structurally valid 1..=19 instruction COMPUTE program leaving one
/// stack value, so reference validation is reached instead of stack rejection.
fn valid_expression(
    c: &mut common::Cursor<'_>,
    data_sources: &[DataSourceSpec],
) -> Vec<ComputeExpression> {
    let target = 1 + c.u8() as usize % 19;
    let mut program = Vec::with_capacity(target);
    push_operand(c, data_sources, &mut program);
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
        let mut pick = (c.u8() as usize) % choices;
        if can_push {
            if pick == 0 {
                push_operand(c, data_sources, &mut program);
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
                program.push(match c.u8() % 5 {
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
    debug_assert_eq!(depth, 1, "valid COMPUTE program generator must leave one value");
    program
}

/// Generates an arbitrary instruction sequence, usually invalid for the stack.
fn raw_expression(c: &mut common::Cursor<'_>) -> Vec<ComputeExpression> {
    let len = c.u8() as usize % 23; // includes 0 and > 19
    let mut expression = Vec::with_capacity(len);
    for _ in 0..len {
        expression.push(match c.u8() % 9 {
            0 => ComputeExpression::DataSource(format!("ds{}", c.u8() % 4)),
            1 => ComputeExpression::Constant(c.u64() as i16),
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

fuzz_target!(|data: &[u8]| {
    let mut c = common::Cursor::new(data);
    let ds_cnt = 1 + c.u8() % 4;
    let mut data_sources = Vec::with_capacity(ds_cnt as usize);
    for _ in 0..ds_cnt {
        let name = fuzz_name(&mut c);
        if c.u8() % 4 == 0 {
            let expression = if c.u8() % 2 == 0 {
                raw_expression(&mut c)
            } else {
                valid_expression(&mut c, &data_sources)
            };
            data_sources.push(DataSourceSpec::compute(name, expression));
        } else {
            let ds_type = common::INPUT_DS_TYPES[(c.u64() as usize) % common::INPUT_DS_TYPES.len()];
            data_sources.push(DataSourceSpec::Input {
                name,
                ds_type,
                heartbeat: c.u64(),
                min: c.opt_f64(),
                max: c.opt_f64(),
            });
        }
    }
    let rra_cnt = 1 + c.u8() % 3;
    let mut archives = Vec::with_capacity(rra_cnt as usize);
    for _ in 0..rra_cnt {
        archives.push(ArchiveSpec {
            cf: CFS[(c.u64() as usize) % CFS.len()],
            xff: c.f64(),
            pdp_per_cdp: c.u64(),
            rows: c.u64(),
        });
    }
    let spec = CreateSpec {
        path: PathBuf::from("/nonexistent/rrrdb_fuzz_spec.rrd"),
        start: Timestamp::At(c.u64() as i64),
        step: c.u64(),
        data_sources,
        archives,
        overwrite: true,
    };
    let _ = spec.validate();
});
