//! P71 fuzz target: `CreateSpec::validate` on a spec decoded from raw fuzz
//! bytes must return a structured `Error` or `Ok`, never panic. Validation is
//! pure (no filesystem access), so the path is a dummy.

#![no_main]

use std::path::PathBuf;

use libfuzzer_sys::fuzz_target;
use rrrdb::{
    ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, Timestamp,
};

mod common;

const CFS: [ConsolidationFunction; 4] = [
    ConsolidationFunction::Average,
    ConsolidationFunction::Maximum,
    ConsolidationFunction::Minimum,
    ConsolidationFunction::Last,
];

fuzz_target!(|data: &[u8]| {
    let mut c = common::Cursor::new(data);
    let ds_cnt = 1 + c.u8() % 3;
    let mut data_sources = Vec::with_capacity(ds_cnt as usize);
    for _ in 0..ds_cnt {
        let name_len = 1 + c.u8() as usize % 24;
        let name = String::from_utf8_lossy(&c.take(name_len)).into_owned();
        let ds_type = if c.u8() % 2 == 0 {
            DsType::Gauge
        } else {
            DsType::Derive
        };
        data_sources.push(DataSourceSpec::Input {
            name,
            ds_type,
            heartbeat: c.u64(),
            min: c.opt_f64(),
            max: c.opt_f64(),
        });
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
