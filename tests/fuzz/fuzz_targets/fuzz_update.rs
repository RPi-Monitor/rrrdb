//! P71 fuzz target: `update` on a corrupted or mutated file on disk must
//! return a structured `Error` (or succeed atomically), never panic, and
//! never leave a partial file behind. The base image contains every DS type
//! (including the new input types and COMPUTE), and the fuzz input supplies a
//! value per input DS.

#![no_main]

use libfuzzer_sys::fuzz_target;
use rrrdb::{update, Timestamp, UpdateValue};

mod common;

fn fuzz_values(c: &mut common::Cursor<'_>) -> Vec<UpdateValue> {
    (0..common::INPUT_DS_COUNT)
        .map(|_| {
            if c.u8() % 4 == 0 {
                UpdateValue::Unknown
            } else {
                UpdateValue::Value(c.f64())
            }
        })
        .collect()
}

fuzz_target!(|data: &[u8]| {
    let mut c = common::Cursor::new(data);
    let ts = if c.u64() % 2 == 0 {
        Timestamp::At(c.u64() as i64)
    } else {
        Timestamp::Now
    };
    let values = fuzz_values(&mut c);

    // Near-valid mutated file.
    let img = common::mutate(common::base_image(), data, 32);
    let path = common::tmp_path("update_mut");
    if std::fs::write(&path, &img).is_ok() {
        // Wrong count and full all-types value vector both must never panic.
        let _ = update(&path, ts, &values[..1]);
        let _ = update(&path, ts, &values);
        let _ = std::fs::remove_file(&path);
    }

    // Unmutated all-types file: exercises validation and PDP computation for
    // every DS type on a valid structure.
    let base_path = common::tmp_path("update_base");
    if std::fs::write(&base_path, common::base_image()).is_ok() {
        let _ = update(&base_path, ts, &values);
        let _ = update(&base_path, ts, &values[..1]);
        let _ = std::fs::remove_file(&base_path);
    }
});
