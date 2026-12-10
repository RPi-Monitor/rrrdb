//! P71 fuzz target: `update` on a corrupted or mutated file on disk must
//! return a structured `Error` (or succeed atomically), never panic, and
//! never leave a partial file behind.

#![no_main]

use libfuzzer_sys::fuzz_target;
use rrrdb::{update, Timestamp, UpdateValue};

mod common;

fuzz_target!(|data: &[u8]| {
    let img = common::mutate(common::base_image(), data, 32);
    let path = common::tmp_path("update");
    if std::fs::write(&path, &img).is_err() {
        return;
    }
    // Timestamp and value are derived from the fuzz input.
    let mut c = common::Cursor::new(data);
    let ts = if c.u64() % 2 == 0 {
        Timestamp::At(c.u64() as i64)
    } else {
        Timestamp::Now
    };
    let values = [UpdateValue::Value(c.f64()), UpdateValue::Unknown];
    let _ = update(&path, ts, &values[..1]);
    let _ = update(&path, ts, &values);
    let _ = std::fs::remove_file(&path);
});
