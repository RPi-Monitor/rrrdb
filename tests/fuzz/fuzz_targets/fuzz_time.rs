//! P111 fuzz target: temporal resolution (`RrdState::resolve_time`) must
//! return a structured `Result` for any parseable file and any timestamp,
//! never panic — and a successful resolution must keep the `ResolvedTime`
//! contract invariants.
//!
//! Two input shapes are exercised per iteration:
//! - the raw fuzz bytes as-is (purely random files, usually rejected at
//!   parse time);
//! - the bytes of a valid file mutated by the fuzz input (near-valid
//!   files, which reach `last_up` / `pdp_step` in the live header).

#![no_main]

use libfuzzer_sys::fuzz_target;
use rrrdb::{RrdState, Timestamp};

mod common;

/// Resolves `ts` against `state` and asserts the `ResolvedTime` contract
/// invariants on success. Any panic here is a fuzz finding.
fn check(state: &RrdState, ts: Timestamp) {
    if let Ok(r) = state.resolve_time(ts) {
        assert!(r.at > state.last_up, "at must be strictly after last_up");
        assert!(r.elapsed > 0, "elapsed must be positive");
        assert_eq!(r.elapsed, (r.at - state.last_up) as u64);
        assert_eq!(r.steps_elapsed, r.elapsed / state.pdp_step);
        assert_eq!(r.elapsed, r.steps_elapsed * state.pdp_step + r.step_offset);
        assert!(r.step_offset < state.pdp_step);
    }
}

fuzz_target!(|data: &[u8]| {
    let mut c = common::Cursor::new(data);
    let ts = if c.u8() % 2 == 0 {
        Timestamp::At(c.u64() as i64)
    } else {
        Timestamp::Now
    };
    // Purely random bytes.
    if let Ok(state) = RrdState::from_bytes(data) {
        check(&state, ts);
    }
    // Near-valid mutated files: mutations reach last_up / pdp_step.
    let mutated = common::mutate(common::base_image(), data, 64);
    if let Ok(state) = RrdState::from_bytes(&mutated) {
        check(&state, ts);
        check(&state, Timestamp::Now);
    }
});
