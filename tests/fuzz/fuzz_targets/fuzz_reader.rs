//! P71 fuzz target: the RRD file reader must accept or reject any input with
//! a structured `Error`, never panic.
//!
//! Two input shapes are exercised per iteration:
//! - the raw fuzz bytes as-is (purely random files);
//! - the bytes of a valid file mutated by the fuzz input (near-valid files,
//!   which reach much deeper into the parser).

#![no_main]

use libfuzzer_sys::fuzz_target;
use rrrdb::RrdState;

mod common;

fuzz_target!(|data: &[u8]| {
    let _ = RrdState::from_bytes(data);
    let mutated = common::mutate(common::base_image(), data, 64);
    let _ = RrdState::from_bytes(&mutated);
});
