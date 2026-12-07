//! P42 — integration tests for PDP computation, end-to-end through the
//! public API (`create` + `update` + `RrdState::open`), plus differential
//! comparison with the `rrdtool` oracle on GAUGE/DERIVE, heartbeat,
//! min/max, unknown values, and partial (non-aligned) intervals.
//!
//! The oracle semantics (rrdtool 1.11.0) verified here:
//! - `pdp_new = rate * interval`; for GAUGE `rate = value`, for DERIVE
//!   `rate = (value - last_ds) / interval`;
//! - min/max bounds are checked on the **rate**;
//! - `interval > heartbeat` → unknown PDP, but `last_ds` is still updated;
//! - PDP steps are aligned to absolute epoch multiples of `step`, so a
//!   non-aligned `last_up` splits the update (pre_int/post_int).

use crate::common::{
    assert_approx_eq, derive, gauge, parse_fetch, rrdtool, spec_single_ds, temp_dir,
};
use rrrdb::{DataSourceSpec, RrdState, Timestamp, UpdateValue};

// --- compute_pdp_new / process_pdp_st / simple_update ---
// P64 A10/TA-3: the direct tests of these pure functions were trimmed from
// this file — they duplicated the `src/pdp.rs` unit tests. Only the
// end-to-end tests below (through the public `update()`) remain here.

// --- End-to-end through update(): pdp_prep state on disk ---

#[test]
fn e2e_pdp_prep_after_aligned_update() {
    let dir = temp_dir("p42_it", "e2e_aligned");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_980i64;
    rrrdb::create(&spec_single_ds(
        &path,
        base,
        10,
        gauge("v", 600, None, None),
    ))
    .unwrap();
    rrrdb::update(&path, Timestamp::At(base + 10), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 10);
    assert_eq!(st.pdp_preps[0].last_ds, "42");
    // post_int = 0 → PDP_val = 0; unkn_sec = 0.
    assert_eq!(st.pdp_preps[0].scratch[1], 0.0);
    assert_eq!(st.pdp_preps[0].scratch[0], 0.0);
}

#[test]
fn e2e_pdp_prep_after_non_aligned_update() {
    let dir = temp_dir("p42_it", "e2e_nonaligned");
    let path = dir.path().join("x.rrd");
    let base = 1_699_999_985i64;
    rrrdb::create(&spec_single_ds(
        &path,
        base,
        10,
        gauge("v", 600, None, None),
    ))
    .unwrap();
    // at base+23: elapsed 23, 2 steps crossed, pre_int 15, post_int 8.
    // The JKammler split processes the leftmost open PDP (5 s) separately,
    // then the remaining 18 s: PDP_val = (966-210)/18*8 = 336.
    rrrdb::update(&path, Timestamp::At(base + 23), &[UpdateValue::Value(42.0)]).unwrap();
    let st = RrdState::open(&path).unwrap();
    assert_eq!(st.last_up, base + 23);
    assert_eq!(st.pdp_preps[0].last_ds, "42");
    // PDP_val = rate * post_int = 42 * 8 = 336.
    assert_eq!(st.pdp_preps[0].scratch[1], 336.0);
}

// --- Differential tests with the rrdtool oracle (fetch comparison) ---
// P64 A10/TA-4 (marked, not trimmed): these per-step differentials are
// subsumed by the systematic P50 suite (p50_differential.rs); they are kept
// as P42-step regression tests.

/// Parsed `rrdtool fetch` rows: (timestamp, value) pairs.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
type FetchRows = Vec<(i64, f64)>;

/// Creates the same file with rrdtool and rrrdb, applies the same updates
/// to both, and returns the parsed fetch rows of each.
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
#[allow(clippy::too_many_arguments)]
fn differential_fetch(
    tag: &str,
    base: i64,
    step: u64,
    ds_spec: &str,
    ds: DataSourceSpec,
    rra_spec: &str,
    updates: &[(i64, &str)],
    cf: &str,
    resolution: u64,
) -> (FetchRows, FetchRows) {
    let dir = temp_dir("p42_it", tag);
    let oracle = dir.path().join("oracle.rrd");
    let ours = dir.path().join("ours.rrd");
    let base_s = base.to_string();
    let step_s = step.to_string();
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        &step_s,
        "--start",
        &base_s,
        ds_spec,
        rra_spec,
    ]);
    rrrdb::create(&spec_single_ds(&ours, base, step, ds)).unwrap();
    for (ts, val) in updates {
        rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{val}")]);
        let uv = if *val == "U" {
            UpdateValue::Unknown
        } else {
            UpdateValue::Value(val.parse().unwrap())
        };
        rrrdb::update(&ours, Timestamp::At(*ts), &[uv]).unwrap();
    }
    let end = base + (updates.len() as i64 + 2) * step as i64;
    let end_s = end.to_string();
    let res_s = resolution.to_string();
    let of = rrdtool(&[
        "fetch",
        oracle.to_str().unwrap(),
        cf,
        "--start",
        &base_s,
        "--end",
        &end_s,
        "--resolution",
        &res_s,
    ]);
    let mf = rrdtool(&[
        "fetch",
        ours.to_str().unwrap(),
        cf,
        "--start",
        &base_s,
        "--end",
        &end_s,
        "--resolution",
        &res_s,
    ]);
    (parse_fetch(&of), parse_fetch(&mf))
}

#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn assert_fetch_eq(oracle: &[(i64, f64)], ours: &[(i64, f64)], ctx: &str) {
    assert_eq!(oracle.len(), ours.len(), "{ctx}: row count mismatch");
    for ((ots, ov), (mts, mv)) in oracle.iter().zip(ours.iter()) {
        assert_eq!(ots, mts, "{ctx}: timestamp mismatch");
        assert_approx_eq(*ov, *mv, &format!("{ctx} ts={ots}"));
    }
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_gauge_sequence() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_gauge_seq",
        base,
        10,
        "DS:v:GAUGE:600:U:U",
        gauge("v", 600, None, None),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "10"),
            (base + 20, "20"),
            (base + 30, "30"),
            (base + 45, "42"), // non-aligned
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "gauge sequence");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_derive_sequence() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_derive_seq",
        base,
        10,
        "DS:c:DERIVE:600:U:U",
        derive("c", 600),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "100"), // NaN: no previous
            (base + 20, "250"), // rate 15
            (base + 30, "400"), // rate 15
            (base + 47, "550"), // non-aligned, rate = 150/17
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "derive sequence");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_gauge_min_max() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_minmax",
        base,
        10,
        "DS:v:GAUGE:600:10:100",
        gauge("v", 600, Some(10.0), Some(100.0)),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "42"),  // ok
            (base + 20, "200"), // > max → NaN
            (base + 30, "5"),   // < min → NaN
            (base + 40, "50"),  // ok
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "min/max");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_heartbeat_exceeded() {
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_hb",
        base,
        10,
        "DS:v:GAUGE:20:U:U",
        gauge("v", 20, None, None),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 10, "42"), // ok
            (base + 50, "84"), // elapsed 40 > heartbeat 20 → NaN
            (base + 60, "21"), // ok again
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "heartbeat");
}

#[test]
#[cfg(not(all(target_pointer_width = "32", target_arch = "x86")))]
fn differential_partial_intervals() {
    // Updates at non-step-aligned timestamps: 5, 13, 27 seconds after base.
    let base = 1_699_999_980i64;
    let (o, m) = differential_fetch(
        "diff_partial",
        base,
        10,
        "DS:v:GAUGE:600:U:U",
        gauge("v", 600, None, None),
        "RRA:AVERAGE:0.5:1:100",
        &[
            (base + 5, "10"),
            (base + 13, "20"),
            (base + 27, "30"),
            (base + 40, "40"),
        ],
        "AVERAGE",
        10,
    );
    assert_fetch_eq(&o, &m, "partial intervals");
}
