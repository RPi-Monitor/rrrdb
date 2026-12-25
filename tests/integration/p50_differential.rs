//! P50 — systematic differential tests against the `rrdtool` oracle
//! (RRDtool 1.11.0, Debian package, compiled 2026-08-08).
//!
//! For each scenario, the same create + update sequence is applied to the
//! oracle (`rrdtool` CLI) and to the crate (`rrrdb::create` / `rrrdb::update`),
//! then the observable results are compared:
//! - `rrdtool info` on both files, normalized (strip `filename` and the
//!   non-deterministic `cur_row` — both sides random since ADR-023), with
//!   locale-independent decimal dots; `rrd_version` is compared exactly
//!   (`0003`, or `0005` when the file contains `DCOUNTER`/`DDERIVE`);
//! - `rrdtool fetch` on both files at each RRA's resolution, parsed into
//!   (timestamp, values) rows and compared with NaN equality + epsilon;
//! - rejection parity for invalid inputs.
//!
//! Mandatory cases (PLAN.md P50): creation of each supported profile,
//! first updates, multiple DS, unknown values, heartbeat/min/max and time
//! boundaries, multiple RRAs and ring rotation, invalid inputs and
//! existing file.
//!
//! Accepted differences (documented in `docs/differential-tests.md`):
//! - `cur_row` is random in both the oracle and the crate at create time
//!   (ADR-023; values differ between the two files of a pair, stripped
//!   from the info comparison);
//! - `rrdtool create` on an existing file silently overwrites it, while the
//!   crate returns `Error::FileExists` unless `overwrite` is set (ADR-0005);
//! - `Timestamp::Now` uses whole seconds (usec = 0).

use std::path::Path;
use std::process::Command;

use crate::common::{
    assert_approx_eq, ds_spec, gauge, normalize_info, normalize_locale, parse_fetch_multi,
    ring_value, rrdtool, rrdtool_status, seed_last_up, temp_dir, TempDir, BASE, RPI_MONITOR_RRAS,
};
use rrrdb::{
    update, ArchiveSpec, ComputeExpression, ConsolidationFunction, CreateSpec, DataSourceSpec,
    DsType, Error, RrdState, Timestamp, UpdateValue,
};

// --- spec builders ---

fn spec(
    path: &Path,
    start: i64,
    step: u64,
    data_sources: Vec<DataSourceSpec>,
    rras: Vec<(ConsolidationFunction, f64, u64, u64)>,
) -> CreateSpec {
    CreateSpec {
        path: path.to_path_buf(),
        start: Timestamp::At(start),
        step,
        data_sources,
        archives: rras
            .into_iter()
            .map(|(cf, xff, pdp_per_cdp, rows)| ArchiveSpec {
                cf,
                xff,
                pdp_per_cdp,
                rows,
            })
            .collect(),
        overwrite: false,
    }
}

/// Builds the rrdtool CLI DS definition string, e.g. `DS:v:GAUGE:600:U:U`.
fn oracle_ds(ds: &DataSourceSpec) -> String {
    if let Some(program) = ds.expression() {
        let rpn = program
            .iter()
            .map(|node| match node {
                ComputeExpression::DataSource(name) => name.clone(),
                ComputeExpression::Constant(value) => value.to_string(),
                ComputeExpression::Add => "+".into(),
                ComputeExpression::Subtract => "-".into(),
                ComputeExpression::Multiply => "*".into(),
                ComputeExpression::Divide => "/".into(),
                ComputeExpression::IsUnknown => "UN".into(),
                ComputeExpression::GreaterThan => "GT".into(),
                ComputeExpression::If => "IF".into(),
            })
            .collect::<Vec<_>>()
            .join(",");
        return format!("DS:{}:COMPUTE:{rpn}", ds.name());
    }
    let ty = ds.ds_type().as_str();
    let min = ds
        .min()
        .map(|v| v.to_string())
        .unwrap_or_else(|| "U".into());
    let max = ds
        .max()
        .map(|v| v.to_string())
        .unwrap_or_else(|| "U".into());
    format!(
        "DS:{}:{}:{}:{}:{}",
        ds.name(),
        ty,
        ds.heartbeat().unwrap_or(1),
        min,
        max
    )
}

#[test]
fn compute_operators_and_unknown_propagation_match_oracle() {
    let cases = [
        (
            "add",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::Add,
            ],
            5.0,
        ),
        (
            "subtract",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::Subtract,
            ],
            1.0,
        ),
        (
            "multiply",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::Multiply,
            ],
            6.0,
        ),
        (
            "divide",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::Divide,
            ],
            1.5,
        ),
        (
            "unknown_test",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::IsUnknown,
            ],
            0.0,
        ),
        (
            "greater_than",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::DataSource("b".into()),
                ComputeExpression::GreaterThan,
            ],
            1.0,
        ),
        (
            "greater_than_equal_values",
            vec![
                ComputeExpression::Constant(3),
                ComputeExpression::Constant(3),
                ComputeExpression::GreaterThan,
            ],
            0.0,
        ),
        (
            "if_zero_condition",
            vec![
                ComputeExpression::Constant(0),
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
                ComputeExpression::If,
            ],
            2.0,
        ),
        (
            "if",
            vec![
                ComputeExpression::DataSource("a".into()),
                ComputeExpression::Constant(1),
                ComputeExpression::Constant(2),
                ComputeExpression::If,
            ],
            1.0,
        ),
    ];
    for (tag, expression, expected) in cases {
        let dir = temp_dir("p50", &format!("compute_{tag}"));
        let (oracle, ours) = create_both(
            &dir,
            "compute",
            BASE,
            10,
            &[
                gauge("a", 600, None, None),
                gauge("b", 600, None, None),
                DataSourceSpec::compute("c", expression),
            ],
            &[(ConsolidationFunction::Average, 0.5, 1, 10)],
        );
        rrdtool(&[
            "update",
            oracle.to_str().unwrap(),
            &format!("{}:3:2", BASE + 10),
        ]);
        update(
            &ours,
            Timestamp::At(BASE + 10),
            &[UpdateValue::Value(3.0), UpdateValue::Value(2.0)],
        )
        .unwrap();
        assert_info_eq(&oracle, &ours, tag);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, BASE + 10, 10, tag);
        assert_approx_eq(ring_value(&ours, 0, 2), expected, tag);
    }

    let dir = temp_dir("p50", "compute_unknown");
    let (oracle, ours) = create_both(
        &dir,
        "compute",
        BASE,
        10,
        &[
            gauge("a", 600, None, None),
            gauge("b", 600, None, None),
            DataSourceSpec::compute(
                "c",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::Add,
                ],
            ),
            DataSourceSpec::compute(
                "gt_unknown",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::GreaterThan,
                ],
            ),
            DataSourceSpec::compute(
                "is_unknown",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::IsUnknown,
                ],
            ),
            DataSourceSpec::compute(
                "if_unknown",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::Constant(1),
                    ComputeExpression::Constant(2),
                    ComputeExpression::If,
                ],
            ),
        ],
        &[(ConsolidationFunction::Average, 0.5, 1, 10)],
    );
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:U:2", BASE + 10),
    ]);
    update(
        &ours,
        Timestamp::At(BASE + 10),
        &[UpdateValue::Unknown, UpdateValue::Value(2.0)],
    )
    .unwrap();
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 10,
        10,
        "COMPUTE U propagation",
    );
    assert!(ring_value(&ours, 0, 2).is_nan());
    assert!(ring_value(&ours, 0, 3).is_nan());
    assert_approx_eq(ring_value(&ours, 0, 4), 1.0, "COMPUTE UN on unknown");
    assert_approx_eq(ring_value(&ours, 0, 5), 2.0, "COMPUTE IF unknown condition");
}

#[test]
fn compute_named_references_follow_data_source_order() {
    let dir = temp_dir("p50", "compute_order");
    let (oracle, ours) = create_both(
        &dir,
        "compute",
        BASE,
        10,
        &[
            gauge("b", 600, None, None),
            gauge("a", 600, None, None),
            DataSourceSpec::compute(
                "sum",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::DataSource("b".into()),
                    ComputeExpression::Add,
                ],
            ),
        ],
        &[(ConsolidationFunction::Average, 0.5, 1, 10)],
    );
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:2:3", BASE + 10),
    ]);
    update(
        &ours,
        Timestamp::At(BASE + 10),
        &[UpdateValue::Value(2.0), UpdateValue::Value(3.0)],
    )
    .unwrap();
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 10,
        10,
        "COMPUTE named DS order",
    );
    assert_approx_eq(ring_value(&ours, 0, 2), 5.0, "COMPUTE named DS order");
}

#[test]
fn compute_handles_midstep_updates_and_jkammler_split() {
    let dir = temp_dir("p50", "compute_partial_split");
    let (oracle, ours) = create_both(
        &dir,
        "compute",
        BASE,
        10,
        &[
            gauge("a", 600, None, None),
            DataSourceSpec::compute(
                "twice",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::Constant(2),
                    ComputeExpression::Multiply,
                ],
            ),
        ],
        &[(ConsolidationFunction::Average, 0.5, 1, 10)],
    );
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:2", BASE + 5),
    ]);
    update(&ours, Timestamp::At(BASE + 5), &[UpdateValue::Value(2.0)]).unwrap();
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:4", BASE + 35),
    ]);
    update(&ours, Timestamp::At(BASE + 35), &[UpdateValue::Value(4.0)]).unwrap();
    assert_info_eq(&oracle, &ours, "COMPUTE partial PDP split");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 35,
        10,
        "COMPUTE partial PDP split",
    );
}

/// COMPUTE propagates an operand's heartbeat-forced `U` and is evaluated per
/// step across a multi-step time jump.
#[test]
fn compute_heartbeat_exceeded_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "compute_heartbeat");
    let (oracle, ours) = create_both(
        &dir,
        "compute_hb",
        BASE,
        10,
        &[
            gauge("a", 20, None, None),
            DataSourceSpec::compute(
                "twice",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::Constant(2),
                    ComputeExpression::Multiply,
                ],
            ),
        ],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["5".into()]),
            (BASE + 40, vec!["7".into()]),
            (BASE + 50, vec!["8".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "COMPUTE heartbeat exceeded info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "COMPUTE heartbeat exceeded fetch",
    );

    let dir = temp_dir("p50", "compute_time_jump");
    let (oracle, ours) = create_both(
        &dir,
        "compute_jump",
        BASE,
        10,
        &[
            gauge("a", 600, None, None),
            DataSourceSpec::compute(
                "twice",
                vec![
                    ComputeExpression::DataSource("a".into()),
                    ComputeExpression::Constant(2),
                    ComputeExpression::Multiply,
                ],
            ),
        ],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["2".into()]),
            (BASE + 100, vec!["5".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "COMPUTE time jump info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "COMPUTE time jump fetch",
    );
}

/// Builds the rrdtool CLI RRA definition string, e.g. `RRA:AVERAGE:0.5:1:10`.
fn oracle_rra(cf: ConsolidationFunction, xff: f64, pdp_cnt: u64, rows: u64) -> String {
    let cf_s = match cf {
        ConsolidationFunction::Average => "AVERAGE",
        ConsolidationFunction::Maximum => "MAX",
        ConsolidationFunction::Minimum => "MIN",
        ConsolidationFunction::Last => "LAST",
    };
    format!("RRA:{cf_s}:{xff}:{pdp_cnt}:{rows}")
}

/// Creates the same file with the oracle and with the crate.
fn create_both(
    dir: &TempDir,
    tag: &str,
    start: i64,
    step: u64,
    data_sources: &[DataSourceSpec],
    rras: &[(ConsolidationFunction, f64, u64, u64)],
) -> (std::path::PathBuf, std::path::PathBuf) {
    let oracle = dir.path().join(format!("{tag}_oracle.rrd"));
    let ours = dir.path().join(format!("{tag}_ours.rrd"));
    let mut args: Vec<String> = vec![
        "create".into(),
        oracle.to_str().unwrap().into(),
        "--step".into(),
        step.to_string(),
        "--start".into(),
        start.to_string(),
    ];
    for ds in data_sources {
        args.push(oracle_ds(ds));
    }
    for (cf, xff, pdp_cnt, rows) in rras {
        args.push(oracle_rra(*cf, *xff, *pdp_cnt, *rows));
    }
    let arg_refs: Vec<&str> = args.iter().map(|s| s.as_str()).collect();
    rrdtool(&arg_refs);
    rrrdb::create(&spec(
        &ours,
        start,
        step,
        data_sources.to_vec(),
        rras.to_vec(),
    ))
    .unwrap();
    (oracle, ours)
}

/// Converts one oracle-style update token into an [`UpdateValue`].
fn parse_update_value(token: &str) -> UpdateValue {
    if token == "U" {
        UpdateValue::Unknown
    } else {
        UpdateValue::Value(token.parse().unwrap())
    }
}

/// Applies the same updates to both files. `updates` are (timestamp, values)
/// where values are strings ("U" or a number), one per DS.
fn apply_updates(oracle: &Path, ours: &Path, updates: &[(i64, Vec<String>)]) {
    for (ts, vals) in updates {
        let upd = format!("{}:{}", ts, vals.join(":"));
        rrdtool(&["update", oracle.to_str().unwrap(), &upd]);
        let uvs: Vec<UpdateValue> = vals.iter().map(|v| parse_update_value(v)).collect();
        update(ours, Timestamp::At(*ts), &uvs).unwrap();
    }
}

/// Compares normalized `rrdtool info` of both files.
fn assert_info_eq(oracle: &Path, ours: &Path, ctx: &str) {
    let oi = normalize_info(&rrdtool(&["info", oracle.to_str().unwrap()]));
    let mi = normalize_info(&rrdtool(&["info", ours.to_str().unwrap()]));
    assert_eq!(
        oi, mi,
        "info mismatch ({ctx}):\n--- oracle ---\n{oi}\n--- ours ---\n{mi}"
    );
}

/// Compares `rrdtool fetch` of both files at the given resolution and CF.
fn assert_fetch_eq(
    oracle: &Path,
    ours: &Path,
    cf: &str,
    start: i64,
    end: i64,
    resolution: u64,
    ctx: &str,
) {
    let args = |p: &Path| {
        rrdtool(&[
            "fetch",
            p.to_str().unwrap(),
            cf,
            "--start",
            &start.to_string(),
            "--end",
            &end.to_string(),
            "--resolution",
            &resolution.to_string(),
        ])
    };
    let orows = parse_fetch_multi(&args(oracle));
    let mrows = parse_fetch_multi(&args(ours));
    assert_eq!(
        orows.len(),
        mrows.len(),
        "{ctx}: row count mismatch\noracle: {orows:?}\nours: {mrows:?}"
    );
    for ((ots, ovs), (mts, mvs)) in orows.iter().zip(mrows.iter()) {
        assert_eq!(ots, mts, "{ctx}: timestamp mismatch");
        assert_eq!(
            ovs.len(),
            mvs.len(),
            "{ctx}: column count mismatch at ts={ots}"
        );
        for (k, (ov, mv)) in ovs.iter().zip(mvs.iter()).enumerate() {
            assert_approx_eq(*ov, *mv, &format!("{ctx} ts={ots} col={k}"));
        }
    }
}

// ============================================================================
// 1. Creation of each supported profile
// ============================================================================

#[test]
fn create_each_rra_family_matches_oracle_info() {
    for (i, &(pdp_cnt, rows)) in RPI_MONITOR_RRAS.iter().enumerate() {
        let dir = temp_dir("p50", &format!("create_family_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "f",
            BASE,
            10,
            &[gauge("value", 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, pdp_cnt, rows)],
        );
        assert_info_eq(
            &oracle,
            &ours,
            &format!("family pdp_cnt={pdp_cnt} rows={rows}"),
        );
    }
}

#[test]
fn create_full_rpi_monitor_profile_matches_oracle_info() {
    let dir = temp_dir("p50", "create_full");
    let rras: Vec<(ConsolidationFunction, f64, u64, u64)> = RPI_MONITOR_RRAS
        .iter()
        .map(|&(p, r)| (ConsolidationFunction::Average, 0.5, p, r))
        .collect();
    let (oracle, ours) = create_both(
        &dir,
        "full",
        BASE,
        10,
        &[gauge("value", 600, None, None)],
        &rras,
    );
    assert_info_eq(&oracle, &ours, "full RPi-Monitor profile");
}

#[test]
fn create_derive_with_min_matches_oracle_info() {
    // DERIVE with min=0 (network-style profile).
    let dir = temp_dir("p50", "create_derive");
    let ds = ds_spec("rx", DsType::Derive, 600, Some(0.0), None);
    let (oracle, ours) = create_both(
        &dir,
        "d",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 8640)],
    );
    assert_info_eq(&oracle, &ours, "DERIVE min=0");
}

// ============================================================================
// 2. First updates
// ============================================================================

#[test]
fn first_updates_match_oracle() {
    let dir = temp_dir("p50", "first_updates");
    let (oracle, ours) = create_both(
        &dir,
        "fu",
        BASE,
        10,
        &[gauge("v", 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["42".into()]),
            (BASE + 20, vec!["84".into()]),
            (BASE + 25, vec!["21".into()]), // non-aligned
            (BASE + 40, vec!["7".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "first updates info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 50,
        10,
        "first updates fetch",
    );
}

#[test]
fn first_update_derive_matches_oracle() {
    let dir = temp_dir("p50", "first_derive");
    let (oracle, ours) = create_both(
        &dir,
        "fd",
        BASE,
        10,
        &[ds_spec("c", DsType::Derive, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]), // NaN: no previous
            (BASE + 20, vec!["250".into()]), // rate 15
            (BASE + 33, vec!["400".into()]), // non-aligned
        ],
    );
    assert_info_eq(&oracle, &ours, "derive first updates info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "derive fetch",
    );
}

// ============================================================================
// 3. Multiple data sources
// ============================================================================

#[test]
fn multi_ds_matches_oracle() {
    let dir = temp_dir("p50", "multi_ds");
    let dss = vec![
        gauge("v", 600, None, None),
        ds_spec("c", DsType::Derive, 600, Some(0.0), None),
    ];
    let (oracle, ours) = create_both(
        &dir,
        "md",
        BASE,
        10,
        &dss,
        &[
            (ConsolidationFunction::Average, 0.5, 1, 50),
            (ConsolidationFunction::Maximum, 0.5, 3, 20),
        ],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10".into(), "1000".into()]),
            (BASE + 20, vec!["20".into(), "1150".into()]),
            (BASE + 30, vec!["30".into(), "U".into()]),
            (BASE + 45, vec!["40".into(), "1400".into()]),
            (BASE + 60, vec!["U".into(), "1600".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "multi-DS info");
    // Fetch at step resolution (RRA 0) and at 30 s (RRA 1).
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 70,
        10,
        "multi-DS fetch 10s",
    );
    assert_fetch_eq(
        &oracle,
        &ours,
        "MAX",
        BASE,
        BASE + 70,
        30,
        "multi-DS fetch 30s",
    );
}

// ============================================================================
// 4. Unknown values
// ============================================================================

#[test]
fn unknown_values_match_oracle() {
    let dir = temp_dir("p50", "unknown");
    let (oracle, ours) = create_both(
        &dir,
        "u",
        BASE,
        10,
        &[gauge("v", 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 2, 20)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["42".into()]),
            (BASE + 20, vec!["U".into()]),
            (BASE + 30, vec!["84".into()]),
            (BASE + 40, vec!["U".into()]),
            (BASE + 50, vec!["U".into()]),
            (BASE + 60, vec!["21".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "unknown info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 70,
        20,
        "unknown fetch",
    );
}

// ============================================================================
// 5. Heartbeat, min/max, time boundaries
// ============================================================================

#[test]
fn heartbeat_min_max_and_boundaries_match_oracle() {
    let dir = temp_dir("p50", "hb_mm");
    let ds = ds_spec("v", DsType::Gauge, 30, Some(10.0), Some(100.0));
    let (oracle, ours) = create_both(
        &dir,
        "hb",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["42".into()]),  // known
            (BASE + 20, vec!["200".into()]), // > max → NaN
            (BASE + 30, vec!["5".into()]),   // < min → NaN
            (BASE + 40, vec!["10".into()]),  // == min → known
            (BASE + 50, vec!["100".into()]), // == max → known
            (BASE + 90, vec!["50".into()]),  // elapsed 40 > heartbeat 30 → NaN
            (BASE + 100, vec!["60".into()]), // elapsed 10 ≤ 30 → known
            (BASE + 109, vec!["70".into()]), // non-aligned, 9 s
            (BASE + 110, vec!["80".into()]), // exactly on boundary
        ],
    );
    assert_info_eq(&oracle, &ours, "heartbeat/min/max info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 120,
        10,
        "heartbeat/min/max fetch",
    );
}

#[test]
fn non_aligned_base_matches_oracle() {
    // base NOT a multiple of step: exercises the JKammler split of the
    // leftmost open PDP (rrdtool 1.11.0 process_arg).
    let base = 1_699_999_985i64;
    let dir = temp_dir("p50", "nonaligned");
    let (oracle, ours) = create_both(
        &dir,
        "na",
        base,
        10,
        &[gauge("v", 600, None, None)],
        &[
            (ConsolidationFunction::Average, 0.5, 1, 30),
            (ConsolidationFunction::Average, 0.5, 3, 10),
        ],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (base + 7, vec!["10".into()]),
            (base + 23, vec!["20".into()]),
            (base + 25, vec!["30".into()]),
            (base + 61, vec!["40".into()]),
            (base + 100, vec!["50".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "non-aligned info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        base,
        base + 110,
        10,
        "non-aligned fetch 10s",
    );
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        base,
        base + 110,
        30,
        "non-aligned fetch 30s",
    );
}

// ============================================================================
// 6. Multiple RRAs and ring rotation
// ============================================================================

#[test]
fn multi_rra_ring_rotation_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "rotation");
    // Small rings to force wrap-around quickly; several pdp_cnt values.
    let rras = vec![
        (ConsolidationFunction::Average, 0.5, 1u64, 5u64),
        (ConsolidationFunction::Average, 0.5, 3, 4),
        (ConsolidationFunction::Maximum, 0.5, 6, 3),
    ];
    let (oracle, ours) = create_both(&dir, "rot", BASE, 10, &[gauge("v", 600, None, None)], &rras);
    // 12 updates at step boundaries (wraps all rings), then a time jump.
    let mut updates: Vec<(i64, Vec<String>)> = (1..=12i64)
        .map(|i| (BASE + 10 * i, vec![(i * 10).to_string()]))
        .collect();
    updates.push((BASE + 200, vec!["999".into()])); // jump of 8 steps
    updates.push((BASE + 210, vec!["U".into()]));
    apply_updates(&oracle, &ours, &updates);
    assert_info_eq(&oracle, &ours, "rotation info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 220,
        10,
        "rotation fetch 10s",
    );
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 220,
        30,
        "rotation fetch 30s",
    );
    assert_fetch_eq(
        &oracle,
        &ours,
        "MAX",
        BASE,
        BASE + 220,
        60,
        "rotation fetch 60s",
    );
}

#[test]
fn full_profile_updates_match_oracle() {
    let dir = temp_dir("p50", "full_updates");
    let rras: Vec<(ConsolidationFunction, f64, u64, u64)> = RPI_MONITOR_RRAS
        .iter()
        .map(|&(p, r)| (ConsolidationFunction::Average, 0.5, p, r))
        .collect();
    let (oracle, ours) = create_both(
        &dir,
        "full",
        BASE,
        10,
        &[gauge("value", 600, None, None)],
        &rras,
    );
    // A realistic sequence: regular 10 s updates with varying values,
    // including a gap and an unknown.
    let mut updates: Vec<(i64, Vec<String>)> = Vec::new();
    for i in 1..=30i64 {
        let v = if i % 7 == 0 {
            "U".to_string()
        } else {
            (i * 3).to_string()
        };
        updates.push((BASE + 10 * i, vec![v]));
    }
    updates.push((BASE + 500, vec!["123".into()])); // time jump
    apply_updates(&oracle, &ours, &updates);
    assert_info_eq(&oracle, &ours, "full profile updates info");
    // Fetch each RRA family at its own resolution.
    for &(pdp_cnt, _) in &RPI_MONITOR_RRAS {
        assert_fetch_eq(
            &oracle,
            &ours,
            "AVERAGE",
            BASE,
            BASE + 520,
            10 * pdp_cnt,
            &format!("full profile fetch res={}", 10 * pdp_cnt),
        );
    }
}

// ============================================================================
// 7. Invalid inputs and existing file: rejection parity
// ============================================================================

#[test]
fn invalid_updates_rejected_by_both() {
    let dir = temp_dir("p50", "invalid_updates");
    let (oracle, ours) = create_both(
        &dir,
        "inv",
        BASE,
        10,
        &[gauge("v", 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 10)],
    );
    apply_updates(&oracle, &ours, &[(BASE + 10, vec!["42".into()])]);

    // Update at or before last_up → both reject.
    let (o_ok, o_err) = rrdtool_status(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:1", BASE + 10),
    ]);
    assert!(!o_ok, "oracle must reject ts == last_up: {o_err}");
    let err = update(&ours, Timestamp::At(BASE + 10), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
    let (o_ok, _) = rrdtool_status(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:1", BASE + 5),
    ]);
    assert!(!o_ok, "oracle must reject ts < last_up");
    let err = update(&ours, Timestamp::At(BASE + 5), &[UpdateValue::Value(1.0)]).unwrap_err();
    assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");

    // Wrong value count → both reject ("found extra data" / InvalidSpec).
    let (o_ok, o_err) = rrdtool_status(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:1:2", BASE + 20),
    ]);
    assert!(!o_ok, "oracle must reject extra values: {o_err}");
    assert!(o_err.contains("extra data"), "oracle error: {o_err}");
    let err = update(
        &ours,
        Timestamp::At(BASE + 20),
        &[UpdateValue::Value(1.0), UpdateValue::Value(2.0)],
    )
    .unwrap_err();
    assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");

    // Non-numeric value → the oracle rejects the string "abc".
    let (o_ok, _) = rrdtool_status(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:abc", BASE + 20),
    ]);
    assert!(!o_ok, "oracle must reject non-numeric value");
    // The literal "NaN" is accepted by the oracle and yields an unknown PDP;
    // our `UpdateValue::Value(NaN)` must behave identically.
    rrdtool(&[
        "update",
        oracle.to_str().unwrap(),
        &format!("{}:NaN", BASE + 20),
    ]);
    update(
        &ours,
        Timestamp::At(BASE + 20),
        &[UpdateValue::Value(f64::NAN)],
    )
    .unwrap();
    assert_info_eq(&oracle, &ours, "NaN update info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 30,
        10,
        "NaN update fetch",
    );
}

#[test]
fn invalid_create_rejected_by_both() {
    let dir = temp_dir("p50", "invalid_create");
    let cases: Vec<Vec<String>> = vec![
        vec![
            "DS:bad name:GAUGE:600:U:U".into(),
            "RRA:AVERAGE:0.5:1:10".into(),
        ], // space in DS name
        vec!["DS:v:GAUGE:0:U:U".into(), "RRA:AVERAGE:0.5:1:10".into()], // heartbeat 0
        vec!["DS:v:GAUGE:600:U:U".into(), "RRA:AVERAGE:1:1:10".into()], // xff >= 1
        vec!["DS:v:GAUGE:600:U:U".into(), "RRA:AVERAGE:0.5:1:0".into()], // rows 0
        vec![
            "DS:v:GAUGE:600:U:U".into(),
            "DS:v:GAUGE:600:U:U".into(),
            "RRA:AVERAGE:0.5:1:10".into(),
        ], // duplicate DS
    ];
    for (i, case) in cases.iter().enumerate() {
        let opath = dir.path().join(format!("c{i}.rrd"));
        let mut oargs: Vec<String> = vec![
            "create".into(),
            opath.to_str().unwrap().into(),
            "--step".into(),
            "10".into(),
            "--start".into(),
            BASE.to_string(),
        ];
        oargs.extend(case.iter().cloned());
        let oarg_refs: Vec<&str> = oargs.iter().map(|s| s.as_str()).collect();
        let (o_ok, _) = rrdtool_status(&oarg_refs);
        assert!(!o_ok, "oracle must reject case {i}: {case:?}");
        let mpath = dir.path().join(format!("m{i}.rrd"));
        let mut spec = spec(
            &mpath,
            BASE,
            10,
            vec![gauge("v", 600, None, None)],
            vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
        );
        // Emulate the invalid case through the closest crate API misuse.
        match i {
            0 => spec.data_sources[0] = ds_spec("bad name", DsType::Gauge, 600, None, None),
            1 => spec.data_sources[0] = ds_spec("v", DsType::Gauge, 0, None, None),
            2 => spec.archives[0].xff = 1.0,
            3 => spec.archives[0].rows = 0,
            _ => spec.data_sources.push(gauge("v", 600, None, None)),
        }
        let err = rrrdb::create(&spec).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(_) | Error::DuplicateDataSource(_)),
            "crate must reject case {i}: got {err:?}"
        );
    }
    // step 0 is rejected by both (oracle: --step 0).
    let (o_ok, _) = rrdtool_status(&[
        "create",
        dir.path().join("s0.rrd").to_str().unwrap(),
        "--step",
        "0",
        "--start",
        &BASE.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    assert!(!o_ok, "oracle must reject --step 0");
    let err = rrrdb::create(&spec(
        &dir.path().join("s0m.rrd"),
        BASE,
        0,
        vec![gauge("v", 600, None, None)],
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap_err();
    assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
}

#[test]
fn create_on_existing_file_parity() {
    // Accepted difference (ADR-0005): the oracle silently overwrites an
    // existing file; the crate returns FileExists unless overwrite=true.
    let dir = temp_dir("p50", "existing");
    let opath = dir.path().join("o.rrd");
    let mpath = dir.path().join("m.rrd");
    let rras = vec![(ConsolidationFunction::Average, 0.5, 1u64, 10u64)];
    rrdtool(&[
        "create",
        opath.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &BASE.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    rrrdb::create(&spec(
        &mpath,
        BASE,
        10,
        vec![gauge("v", 600, None, None)],
        rras.clone(),
    ))
    .unwrap();
    // Oracle: second create succeeds (overwrites).
    let (o_ok, _) = rrdtool_status(&[
        "create",
        opath.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        &BASE.to_string(),
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    assert!(o_ok, "oracle create on existing file succeeds (overwrites)");
    // Crate: FileExists without overwrite.
    let err = rrrdb::create(&spec(
        &mpath,
        BASE,
        10,
        vec![gauge("v", 600, None, None)],
        rras.clone(),
    ))
    .unwrap_err();
    assert!(matches!(err, Error::FileExists(_)), "got {err:?}");
    // With overwrite=true the crate succeeds, like the oracle.
    let mut s = spec(&mpath, BASE, 10, vec![gauge("v", 600, None, None)], rras);
    s.overwrite = true;
    rrrdb::create(&s).unwrap();
    assert_info_eq(&opath, &mpath, "create on existing file (overwrite)");
}

// ============================================================================
// D1 (P64, REQ-2): non-positive start behaves as `Now`, like the oracle CLI
// ============================================================================

/// Extracts the `last_update` integer from `rrdtool info` output.
fn last_update_of(path: &Path) -> i64 {
    let info = rrdtool(&["info", path.to_str().unwrap()]);
    let line = info
        .lines()
        .find(|l| l.starts_with("last_update = "))
        .expect("last_update line");
    line.trim_start_matches("last_update = ")
        .parse()
        .expect("integer last_update")
}

/// Normalizes `rrdtool info` like [`normalize_info`] but also strips the
/// `last_update` and `unknown_sec` lines (used when both files legitimately
/// hold "now", which may differ by a second between the two create calls —
/// the values converge after the first update).
fn normalize_info_no_lastup(s: &str) -> String {
    let mut out = String::new();
    for line in s.lines() {
        let t = line.trim_end();
        if t.starts_with("filename =") || t.starts_with("last_update =") {
            continue;
        }
        if t.contains(".cur_row =") || t.contains(".unknown_sec =") {
            continue;
        }
        out.push_str(&normalize_locale(t));
        out.push('\n');
    }
    out
}

/// Asserts that both files have `last_update` in `[before, after]` and that
/// their normalized info (minus `last_update`) and fetch results match.
fn assert_now_start_parity(oracle: &Path, ours: &Path, before: i64, after: i64, ctx: &str) {
    let o_lu = last_update_of(oracle);
    let m_lu = last_update_of(ours);
    assert!(
        before <= o_lu && o_lu <= after,
        "{ctx}: oracle last_update={o_lu} not in [{before}, {after}]"
    );
    assert!(
        before <= m_lu && m_lu <= after,
        "{ctx}: crate last_update={m_lu} not in [{before}, {after}]"
    );
    let oi = normalize_info_no_lastup(&rrdtool(&["info", oracle.to_str().unwrap()]));
    let mi = normalize_info_no_lastup(&rrdtool(&["info", ours.to_str().unwrap()]));
    assert_eq!(
        oi, mi,
        "info mismatch ({ctx}):\n--- oracle ---\n{oi}\n--- ours ---\n{mi}"
    );
    // Apply one update past both last_up values and compare fetch.
    let upd_ts = after + 100;
    rrdtool(&["update", oracle.to_str().unwrap(), &format!("{upd_ts}:42")]);
    update(ours, Timestamp::At(upd_ts), &[UpdateValue::Value(42.0)]).unwrap();
    assert_info_eq(oracle, ours, &format!("{ctx} after update"));
    assert_fetch_eq(oracle, ours, "AVERAGE", upd_ts - 200, upd_ts + 10, 10, ctx);
}

/// `Timestamp::At(0)` behaves as `Now` in the crate (D1, REQ-2): the resulting
/// file must match an oracle file created with `--start now` (the CLI's
/// "now" — note the CLI parses a bare `0` as AT-style midnight, so the
/// equivalent oracle expression of the crate's non-positive start is `now`).
#[test]
fn create_start_zero_matches_oracle_now() {
    let dir = temp_dir("p50", "start_zero");
    let oracle = dir.path().join("o.rrd");
    let ours = dir.path().join("m.rrd");
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        "now",
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    rrrdb::create(&spec(
        &ours,
        0,
        10,
        vec![gauge("v", 600, None, None)],
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_now_start_parity(&oracle, &ours, before, after, "start=0");
}

/// `Timestamp::At(-105)` behaves as `Now` in the crate (D1, REQ-2), matching
/// the oracle created with `--start now`.
#[test]
fn create_negative_start_matches_oracle_now() {
    let dir = temp_dir("p50", "start_neg");
    let oracle = dir.path().join("o.rrd");
    let ours = dir.path().join("m.rrd");
    let before = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    rrdtool(&[
        "create",
        oracle.to_str().unwrap(),
        "--step",
        "10",
        "--start",
        "now",
        "DS:v:GAUGE:600:U:U",
        "RRA:AVERAGE:0.5:1:10",
    ]);
    rrrdb::create(&spec(
        &ours,
        -105,
        10,
        vec![gauge("v", 600, None, None)],
        vec![(ConsolidationFunction::Average, 0.5, 1, 10)],
    ))
    .unwrap();
    let after = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs() as i64;
    assert_now_start_parity(&oracle, &ours, before, after, "start=-105");
}

// ============================================================================
// 15. P64 A4 (CA-6): last_ds parsing quirks probed on the oracle
// ============================================================================

/// Overwrites `last_ds` of DS 0 in an RRD file with a raw string (the field is
/// `last_ds[30]`, NUL-padded — `LAST_DS_LEN` is crate-private, hence the
/// literal). Used to seed foreign `last_ds` values the oracle CLI itself can
/// never store (it rejects non-integer update values).
fn seed_last_ds(path: &Path, value: &str) {
    let state = RrdState::open(path).unwrap();
    let off = state.layout.pdp_prep_off;
    seed_last_ds_at(path, off, value);
}

/// Seeds the same `last_ds` field into both files; the offset comes from
/// opening the oracle file itself, including for version-`0005` DCOUNTER and
/// DDERIVE files.
fn seed_last_ds_pair(oracle: &Path, ours: &Path, value: &str) {
    let state = RrdState::open(oracle).unwrap();
    let off = state.layout.pdp_prep_off;
    seed_last_ds_at(oracle, off, value);
    seed_last_ds_at(ours, off, value);
}

fn seed_last_ds_at(path: &Path, off: usize, value: &str) {
    const LAST_DS_LEN: usize = 30;
    let mut buf = std::fs::read(path).unwrap();
    let mut field = [0u8; LAST_DS_LEN];
    let bytes = value.as_bytes();
    let n = bytes.len().min(LAST_DS_LEN - 1);
    field[..n].copy_from_slice(&bytes[..n]);
    buf[off..off + LAST_DS_LEN].copy_from_slice(&field);
    std::fs::write(path, buf).unwrap();
}

/// The oracle CLI accepts `-42` as an update value and stores `last_ds =
/// "-42"`; the next value is positive, so `rrd_diff` rejects the mixed signs
/// (P102): the next DERIVE update must therefore be unknown on both sides.
#[test]
fn derive_negative_value_then_update_matches_oracle() {
    let dir = temp_dir("p50", "derive_negative");
    let ds = ds_spec("rx", DsType::Derive, 600, Some(0.0), None);
    let (oracle, ours) = create_both(
        &dir,
        "neg",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["-42".into()]),
            (BASE + 20, vec!["200".into()]),
            (BASE + 30, vec!["150".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "negative last_ds info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "negative last_ds fetch",
    );
}

/// rrd_diff accepts two negative DERIVE readings: `-10 - (-42)` is known
/// (P102). This is the case the old unsigned parser silently turned into
/// unknown.
#[test]
fn derive_negative_same_sign_matches_oracle() {
    let dir = temp_dir("p50", "derive_negative_same_sign");
    let ds = ds_spec("rx", DsType::Derive, 600, None, None);
    let (oracle, ours) = create_both(
        &dir,
        "negsame",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["-42".into()]),
            (BASE + 20, vec!["-10".into()]),
            (BASE + 30, vec!["-5".into()]),
            (BASE + 40, vec!["-40".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "negative same-sign info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 50,
        10,
        "negative same-sign fetch",
    );
}

/// rrd_diff returns NaN when the two readings have different signs (P102).
#[test]
fn derive_mixed_signs_matches_oracle() {
    let dir = temp_dir("p50", "derive_mixed_signs");
    let ds = ds_spec("rx", DsType::Derive, 600, None, None);
    let (oracle, ours) = create_both(
        &dir,
        "mixed",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["42".into()]),
            (BASE + 20, vec!["-10".into()]),
            (BASE + 30, vec!["5".into()]),
            (BASE + 40, vec!["10".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "mixed-sign info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 50,
        10,
        "mixed-sign fetch",
    );
}

/// A 29-digit DERIVE integer is the largest signed decimal form that fits
/// `last_ds`; both sides must keep it and compute the same next difference.
#[test]
fn derive_29_digit_integer_matches_oracle() {
    let dir = temp_dir("p50", "derive_29_digits");
    let ds = ds_spec("rx", DsType::Derive, 600, None, None);
    let (oracle, ours) = create_both(
        &dir,
        "big29",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10000000000000000000000000000".into()]),
            (BASE + 20, vec!["0".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "29-digit info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 30,
        10,
        "29-digit fetch",
    );
}

/// The oracle rejects non-integer / non-finite DERIVE readings ("not a simple
/// signed integer"); the crate rejects them too (P102, option A).
#[test]
fn derive_non_integer_values_rejected_by_both() {
    let dir = temp_dir("p50", "derive_reject");
    let ds = ds_spec("rx", DsType::Derive, 600, None, None);
    let (oracle, ours) = create_both(
        &dir,
        "reject",
        BASE,
        10,
        &[ds],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(&oracle, &ours, &[(BASE + 10, vec!["1".into()])]);
    for (i, raw) in ["1.5", "1e30", "inf", "nan"].into_iter().enumerate() {
        let ts = BASE + 20 + i as i64 * 10;
        let (ok, err) =
            rrdtool_status(&["update", oracle.to_str().unwrap(), &format!("{ts}:{raw}")]);
        assert!(!ok, "oracle must reject DERIVE value {raw}: {err}");
        let value: f64 = raw.parse().unwrap();
        let err = update(&ours, Timestamp::At(ts), &[UpdateValue::Value(value)]).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("DERIVE")),
            "{raw}: got {err:?}"
        );
    }
}

/// DERIVE checks min/max bounds on the computed rate and enforces the
/// heartbeat on integer readings.
#[test]
fn derive_bounds_and_heartbeat_match_oracle() {
    let dir = temp_dir("p50", "derive_bounds");
    let (oracle, ours) = create_both(
        &dir,
        "db",
        BASE,
        10,
        &[ds_spec("d", DsType::Derive, 600, Some(5.0), Some(20.0))],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]), // baseline
            (BASE + 20, vec!["250".into()]), // rate 15, within [5, 20]
            (BASE + 30, vec!["350".into()]), // rate 10, within [5, 20]
            (BASE + 40, vec!["400".into()]), // rate 5 == min → known
            (BASE + 50, vec!["430".into()]), // rate 3 < min → U
            (BASE + 60, vec!["630".into()]), // rate 20 == max → known
            (BASE + 70, vec!["850".into()]), // rate 22 > max → U
        ],
    );
    assert_info_eq(&oracle, &ours, "DERIVE bounds info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 80,
        10,
        "DERIVE bounds fetch",
    );

    let dir = temp_dir("p50", "derive_heartbeat");
    let (oracle, ours) = create_both(
        &dir,
        "dhb",
        BASE,
        10,
        &[ds_spec("d", DsType::Derive, 20, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),  // baseline
            (BASE + 40, vec!["250".into()]),  // elapsed 30 > hb 20 → U
            (BASE + 50, vec!["300".into()]),  // elapsed 10 → rate 5
            (BASE + 70, vec!["350".into()]),  // elapsed 20 == hb → rate 2.5
            (BASE + 91, vec!["400".into()]),  // elapsed 21 > hb → U
            (BASE + 101, vec!["450".into()]), // elapsed 10 → rate 5
        ],
    );
    assert_info_eq(&oracle, &ours, "DERIVE heartbeat info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "DERIVE heartbeat fetch",
    );
}

/// DERIVE partial-step updates use the JKammler split and a multi-step time
/// jump spreads the integer difference across every intervening PDP.
#[test]
fn derive_partial_steps_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "derive_partial");
    let (oracle, ours) = create_both(
        &dir,
        "dp",
        BASE,
        10,
        &[ds_spec("d", DsType::Derive, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 5, vec!["100".into()]),
            (BASE + 15, vec!["200".into()]),
            (BASE + 35, vec!["300".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DERIVE partial info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "DERIVE partial fetch",
    );

    let dir = temp_dir("p50", "derive_time_jump");
    let (oracle, ours) = create_both(
        &dir,
        "dj",
        BASE,
        10,
        &[ds_spec("d", DsType::Derive, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),
            (BASE + 100, vec!["1000".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DERIVE time jump info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "DERIVE time jump fetch",
    );
}

/// Applies an oracle update with an at-style absolute timestamp. The oracle
/// parses the calendar expression in local time, so force UTC; plain negative
/// numeric timestamps in the CLI are relative to `now`.
fn oracle_update_at_style(path: &Path, at_style: &str, value: &str) {
    let update_arg = format!("{at_style}@{value}");
    let out = Command::new("rrdtool")
        .env("TZ", "UTC")
        .args(["update", path.to_str().unwrap(), &update_arg])
        .output()
        .expect("failed to run rrdtool");
    assert!(
        out.status.success(),
        "rrdtool update {update_arg:?} failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// Foreign pre-epoch `last_up = -15` updated at -5 and +5: the crate must
/// reproduce RRDtool 1.11.0's unsigned native `calculate_elapsed_steps`
/// arithmetic (P116), including the values written to the info and ring.
#[test]
fn pre_epoch_foreign_last_up_matches_oracle() {
    for (i, (at_style, at, expected_ds_value, expected_ring)) in [
        ("00:00 01.01.70-5s", -5_i64, 42.0, 37.8),
        ("00:00 01.01.70+5s", 5_i64, 0.0, 84.0),
    ]
    .into_iter()
    .enumerate()
    {
        let dir = temp_dir("p50", &format!("pre_epoch_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "pre",
            BASE,
            10,
            &[gauge("value", 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, 1, 10)],
        );
        seed_last_up(&oracle, -15);
        seed_last_up(&ours, -15);

        oracle_update_at_style(&oracle, at_style, "42");
        update(&ours, Timestamp::At(at), &[UpdateValue::Value(42.0)]).unwrap();

        let ctx = format!("pre-epoch at={at}");
        assert_info_eq(&oracle, &ours, &ctx);

        let st = RrdState::open(&ours).unwrap();
        assert_approx_eq(st.pdp_preps[0].scratch[1], expected_ds_value, &ctx);
        let oracle_ring = ring_value(&oracle, 0, 0);
        let ours_ring = ring_value(&ours, 0, 0);
        assert_approx_eq(oracle_ring, expected_ring, &format!("{ctx} oracle ring"));
        assert_approx_eq(ours_ring, expected_ring, &format!("{ctx} ours ring"));
        assert_approx_eq(oracle_ring, ours_ring, &format!("{ctx} ring parity"));
    }
}

/// Foreign `last_ds` strings the oracle CLI can never write itself: seeded
/// byte-identically into both files, then consumed by the same update. Probed
/// oracle behavior (P64 A4): `"inf"`/`"nan"` → NaN (unknown PDP), `"0x1p3"` →
/// 0 (no hex support), `"1.5"` → 1 (no fraction support).
#[test]
fn derive_seeded_foreign_last_ds_matches_oracle() {
    for seed in ["inf", "nan", "0x1p3", "1.5", "x42"] {
        let dir = temp_dir("p50", &format!("seed_{seed}"));
        let ds = ds_spec("rx", DsType::Derive, 600, None, None);
        let (oracle, ours) = create_both(
            &dir,
            "s",
            BASE,
            10,
            &[ds],
            &[(ConsolidationFunction::Average, 0.5, 1, 100)],
        );
        seed_last_ds(&oracle, seed);
        seed_last_ds(&ours, seed);
        apply_updates(
            &oracle,
            &ours,
            &[
                (BASE + 10, vec!["100".into()]),
                (BASE + 20, vec!["200".into()]),
                (BASE + 35, vec!["50".into()]),
            ],
        );
        let ctx = format!("seeded last_ds={seed:?}");
        assert_info_eq(&oracle, &ours, &ctx);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, BASE + 40, 10, &ctx);
    }
}

// ============================================================================
// COUNTER data source type (issue #14)
// ============================================================================

/// COUNTER first update: PDP = U (no baseline), same as DERIVE.
#[test]
fn counter_first_update_matches_oracle() {
    let dir = temp_dir("p50", "counter_first");
    let (oracle, ours) = create_both(
        &dir,
        "cf",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]), // NaN: no previous
            (BASE + 20, vec!["250".into()]), // rate 15
            (BASE + 30, vec!["250".into()]), // stagnation: rate 0
        ],
    );
    assert_info_eq(&oracle, &ours, "counter first updates info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "counter fetch",
    );
}

/// COUNTER 32-bit overflow: v_prev near 2^32, v small → 32-bit addend applies.
#[test]
fn counter_32bit_wrap_matches_oracle() {
    let dir = temp_dir("p50", "counter_wrap32");
    let (oracle, ours) = create_both(
        &dir,
        "cw32",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    // Baseline just below the 32-bit wrap threshold (2^32 - 1): threshold - 95.
    // 100 - ((2^32-1) - 95) + (2^32-1) = 195, rate = 19.5.
    let wrap_threshold: u64 = (1u64 << 32) - 1; // 2^32 - 1 = 4294967295
    let baseline = (wrap_threshold - 95).to_string();
    apply_updates(
        &oracle,
        &ours,
        &[(BASE + 10, vec![baseline]), (BASE + 20, vec!["100".into()])],
    );
    assert_info_eq(&oracle, &ours, "counter 32-bit wrap info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 30,
        10,
        "counter 32-bit wrap fetch",
    );
}

/// COUNTER interleaved U: U breaks the baseline chain, next value is unknown.
#[test]
fn counter_interleaved_unknown_matches_oracle() {
    let dir = temp_dir("p50", "counter_u");
    let (oracle, ours) = create_both(
        &dir,
        "cu",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]), // baseline
            (BASE + 20, vec!["250".into()]), // rate 15
            (BASE + 30, vec!["U".into()]),   // unknown, breaks chain
            (BASE + 40, vec!["400".into()]), // no previous → NaN
            (BASE + 50, vec!["500".into()]), // rate 10
        ],
    );
    assert_info_eq(&oracle, &ours, "counter interleaved U info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "counter interleaved U fetch",
    );
}

/// COUNTER min/max bounds are checked on the computed rate, including both
/// boundaries and out-of-range rates below min and above max.
#[test]
fn counter_bounds_match_oracle() {
    let dir = temp_dir("p50", "counter_bounds");
    let (oracle, ours) = create_both(
        &dir,
        "cb",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, Some(10.0), Some(20.0))],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]), // baseline
            (BASE + 20, vec!["250".into()]), // rate 15, within [10, 20]
            (BASE + 30, vec!["400".into()]), // rate 15, within [10, 20]
            (BASE + 40, vec!["500".into()]), // rate 10 == min → known
            (BASE + 50, vec!["550".into()]), // rate 5 < min → NaN
            (BASE + 60, vec!["800".into()]), // rate 25 > max → NaN
        ],
    );
    assert_info_eq(&oracle, &ours, "counter bounds info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 70,
        10,
        "counter bounds fetch",
    );
}

/// COUNTER heartbeat exceeded yields `U`, stores the submitted value as the
/// next baseline, and accepts `interval == heartbeat` at the boundary.
#[test]
fn counter_heartbeat_exceeded_match_oracle() {
    let dir = temp_dir("p50", "counter_heartbeat");
    let (oracle, ours) = create_both(
        &dir,
        "chb",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 20, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),  // baseline
            (BASE + 40, vec!["250".into()]),  // elapsed 30 > hb 20 → U
            (BASE + 50, vec!["300".into()]),  // elapsed 10 → rate 5
            (BASE + 70, vec!["350".into()]),  // elapsed 20 == hb → rate 2.5
            (BASE + 91, vec!["400".into()]),  // elapsed 21 > hb → U
            (BASE + 101, vec!["450".into()]), // elapsed 10 → rate 5
        ],
    );
    assert_info_eq(&oracle, &ours, "counter heartbeat info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "counter heartbeat fetch",
    );
}

/// COUNTER 64-bit wrap and oversized decrease: a smaller reading above 2^32
/// wraps through the sequential 32/64-bit adjustments, while a decrease
/// larger than both keeps the negative remainder instead of a reset to `U`.
#[test]
fn counter_64bit_wrap_and_large_decrease_match_oracle() {
    let dir = temp_dir("p50", "counter_wrap64");
    let (oracle, ours) = create_both(
        &dir,
        "cw64",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10000000000".into()]), // > 2^32 baseline
            (BASE + 20, vec!["5".into()]),           // 64-bit wrap
            (BASE + 30, vec!["15".into()]),          // normal rate 1
        ],
    );
    assert_info_eq(&oracle, &ours, "counter 64-bit wrap info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "counter 64-bit wrap fetch",
    );

    let dir = temp_dir("p50", "counter_large_decrease");
    let (oracle, ours) = create_both(
        &dir,
        "cld",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100000000000000000000".into()]), // > 2^64
            (BASE + 20, vec!["0".into()]),                     // negative remainder
            (BASE + 30, vec!["100".into()]),                   // rate 10
        ],
    );
    assert_info_eq(&oracle, &ours, "counter oversized decrease info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "counter oversized decrease fetch",
    );

    let dir = temp_dir("p50", "counter_large_decrease_bounded");
    let (oracle, ours) = create_both(
        &dir,
        "cldb",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, Some(0.0), None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100000000000000000000".into()]), // > 2^64
            (BASE + 20, vec!["0".into()]),                     // negative rate rejected by min 0
            (BASE + 30, vec!["100".into()]),                   // rate 10, within bounds
        ],
    );
    assert_info_eq(&oracle, &ours, "counter bounded oversized decrease info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "counter bounded oversized decrease fetch",
    );
}

/// COUNTER partial-step updates use the JKammler split and a multi-step time
/// jump spreads the rate across every intervening PDP.
#[test]
fn counter_partial_steps_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "counter_partial");
    let (oracle, ours) = create_both(
        &dir,
        "cp",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 5, vec!["100".into()]),
            (BASE + 15, vec!["150".into()]),
            (BASE + 35, vec!["180".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "counter partial info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "counter partial fetch",
    );

    let dir = temp_dir("p50", "counter_time_jump");
    let (oracle, ours) = create_both(
        &dir,
        "cj",
        BASE,
        10,
        &[ds_spec("cnt", DsType::Counter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),
            (BASE + 100, vec!["200".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "counter time jump info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "counter time jump fetch",
    );
}

// ============================================================================
// DCOUNTER data source type (issue #15)
// ============================================================================

/// DCOUNTER first update and all direction-reversal / zero-crossing cases:
/// positive decrease resets, negative increase resets, crossing or reaching
/// zero is a normal signed difference.
#[test]
fn dcounter_first_update_and_direction_reversals_match_oracle() {
    let dir = temp_dir("p50", "dcounter_dirs");
    let (oracle, ours) = create_both(
        &dir,
        "dc",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10".into()]),    // no previous → NaN
            (BASE + 20, vec!["10.5".into()]),  // +0.5, rate 0.05
            (BASE + 30, vec!["10.4".into()]),  // positive decrease → reset NaN
            (BASE + 40, vec!["-10".into()]),   // crossing zero → -20.4
            (BASE + 50, vec!["-10.5".into()]), // negative further → -0.5
            (BASE + 60, vec!["-10.4".into()]), // negative toward zero → reset NaN
            (BASE + 70, vec!["0".into()]),     // negative to zero → +10.4
            (BASE + 80, vec!["10".into()]),    // zero to positive → +10
            (BASE + 90, vec!["-10".into()]),   // crossing zero → -20
            (BASE + 100, vec!["0".into()]),    // negative to zero → +10
            (BASE + 110, vec!["0".into()]),    // stagnation → 0
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter direction reversals info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 120,
        10,
        "dcounter direction reversals fetch",
    );
}

/// DDERIVE preserves fractional and negative differences; U breaks its baseline.
#[test]
fn dderive_fractional_negative_and_unknown_match_oracle() {
    let dir = temp_dir("p50", "dderive");
    let (oracle, ours) = create_both(
        &dir,
        "dd",
        BASE,
        10,
        &[ds_spec("dd", DsType::DDerive, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10.25".into()]),
            (BASE + 20, vec!["8.5".into()]),
            (BASE + 30, vec!["U".into()]),
            (BASE + 40, vec!["9.75".into()]),
            (BASE + 50, vec!["10.25".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DDERIVE fractional signed difference");
    assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, BASE + 60, 10, "DDERIVE");

    seed_last_ds_pair(&oracle, &ours, "unreadable");
    let update_arg = format!("{}:7.5", BASE + 60);
    let (oracle_ok, oracle_error) =
        rrdtool_status(&["update", oracle.to_str().unwrap(), &update_arg]);
    assert!(
        !oracle_ok,
        "oracle unexpectedly accepted unreadable last_ds"
    );
    assert!(oracle_error.contains("Cannot convert"), "{oracle_error}");

    let ours_error =
        update(&ours, Timestamp::At(BASE + 60), &[UpdateValue::Value(7.5)]).unwrap_err();
    assert!(
        matches!(ours_error, Error::CorruptFile(ref message) if message.contains("DDERIVE last_ds")),
        "{ours_error:?}"
    );
}

/// Canonical non-finite DDERIVE readings (`NaN`, `inf`) are accepted by the
/// oracle parser and by the crate.
#[test]
fn dderive_nonfinite_readings_match_oracle() {
    for (i, values) in [["NaN", "10", "20"], ["inf", "10", "20"]]
        .into_iter()
        .enumerate()
    {
        let dir = temp_dir("p50", &format!("dderive_nonfinite_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "ddnf",
            BASE,
            10,
            &[ds_spec("dd", DsType::DDerive, 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, 1, 100)],
        );
        let updates: Vec<(i64, Vec<String>)> = values
            .iter()
            .enumerate()
            .map(|(j, v)| (BASE + 10 * (j as i64 + 1), vec![(*v).to_string()]))
            .collect();
        apply_updates(&oracle, &ours, &updates);
        let ctx = format!("dderive nonfinite {values:?}");
        assert_info_eq(&oracle, &ours, &ctx);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, BASE + 40, 10, &ctx);
    }
}

/// A 30-character canonical DDERIVE value would be silently truncated by the
/// oracle CLI; the crate rejects it with `Error::InvalidSpec` (accepted
/// difference #4 extended to DDERIVE).
#[test]
fn dderive_overlong_value_rejected_by_crate() {
    let dir = temp_dir("p50", "dderive_overlong");
    let ours = dir.path().join("ours.rrd");
    rrrdb::create(&spec(
        &ours,
        BASE,
        10,
        vec![ds_spec("dd", DsType::DDerive, 600, None, None)],
        vec![(ConsolidationFunction::Average, 0.5, 1, 100)],
    ))
    .unwrap();
    update(&ours, Timestamp::At(BASE + 10), &[UpdateValue::Value(1.5)]).unwrap();
    let before = std::fs::read(&ours).unwrap();
    for bad in [1e29, 1e-29] {
        let err = update(&ours, Timestamp::At(BASE + 20), &[UpdateValue::Value(bad)]).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("DDERIVE")),
            "{bad}: got {err:?}"
        );
    }
    assert_eq!(
        std::fs::read(&ours).unwrap(),
        before,
        "failed update leaves file untouched"
    );
}

/// DDERIVE checks min/max bounds on the computed rate and enforces the
/// heartbeat on fractional readings.
#[test]
fn dderive_bounds_and_heartbeat_match_oracle() {
    let dir = temp_dir("p50", "dderive_bounds");
    let (oracle, ours) = create_both(
        &dir,
        "ddb",
        BASE,
        10,
        &[ds_spec("dd", DsType::DDerive, 600, Some(0.0), Some(20.0))],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10.25".into()]), // baseline
            (BASE + 20, vec!["8.5".into()]),   // rate -0.175 < min → U
            (BASE + 30, vec!["12".into()]),    // rate 0.35 within bounds
            (BASE + 40, vec!["213".into()]),   // rate 20.1 > max → U
            (BASE + 50, vec!["223".into()]),   // rate 1 within bounds
        ],
    );
    assert_info_eq(&oracle, &ours, "DDERIVE bounds info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "DDERIVE bounds fetch",
    );

    let dir = temp_dir("p50", "dderive_heartbeat");
    let (oracle, ours) = create_both(
        &dir,
        "ddhb",
        BASE,
        10,
        &[ds_spec("dd", DsType::DDerive, 20, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10.25".into()]),  // baseline
            (BASE + 40, vec!["30.75".into()]),  // elapsed 30 > hb 20 → U
            (BASE + 50, vec!["35.75".into()]),  // elapsed 10 → rate 0.5
            (BASE + 70, vec!["40.75".into()]),  // elapsed 20 == hb → rate 0.25
            (BASE + 91, vec!["45.75".into()]),  // elapsed 21 > hb → U
            (BASE + 101, vec!["50.75".into()]), // elapsed 10 → rate 0.5
        ],
    );
    assert_info_eq(&oracle, &ours, "DDERIVE heartbeat info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "DDERIVE heartbeat fetch",
    );
}

/// DDERIVE partial-step updates use the JKammler split and a multi-step time
/// jump spreads the fractional difference across every intervening PDP.
#[test]
fn dderive_partial_steps_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "dderive_partial");
    let (oracle, ours) = create_both(
        &dir,
        "ddp",
        BASE,
        10,
        &[ds_spec("dd", DsType::DDerive, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 5, vec!["10.25".into()]),
            (BASE + 15, vec!["20.25".into()]),
            (BASE + 35, vec!["25.25".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DDERIVE partial info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "DDERIVE partial fetch",
    );

    let dir = temp_dir("p50", "dderive_time_jump");
    let (oracle, ours) = create_both(
        &dir,
        "ddj",
        BASE,
        10,
        &[ds_spec("dd", DsType::DDerive, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100.5".into()]),
            (BASE + 100, vec!["200.5".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DDERIVE time jump info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "DDERIVE time jump fetch",
    );
}

/// DCOUNTER values above 2^53 and precision-loss tokens: the oracle parses
/// canonical decimal strings with its naive `rrd_strtod`, which can round
/// differently from the Rust `f64` parser. The crate re-parses its canonical
/// token the same way, so both files stay identical.
#[test]
fn dcounter_above_2_53_and_precision_loss_match_oracle() {
    let cases: &[(&str, &[&str])] = &[
        (
            "above2_53",
            &[
                "9007199254740992",
                "9007199254740994",
                "9007199254740996",
                "9007199254740992",
            ],
        ),
        (
            "fractional_loss",
            &[
                "123456789.12345679",
                "123456789.1234568",
                "123456789.12345679",
            ],
        ),
        (
            "large_int_loss",
            &[
                "1152921504606846000",
                "1152921504606846800",
                "1152921504606847500",
            ],
        ),
        (
            "mixed_large",
            &[
                "18014398509481996",
                "36028797018963956",
                "9223372036854775000",
            ],
        ),
        (
            "tiny",
            &["0.00000000000000000001", "0.00000000000000000002"],
        ),
        ("pi", &["3.141592653589793", "3.141592653589794"]),
    ];
    for (i, (tag, values)) in cases.iter().enumerate() {
        let dir = temp_dir("p50", &format!("dcounter_prec_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "dcp",
            BASE,
            10,
            &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, 1, 100)],
        );
        let updates: Vec<(i64, Vec<String>)> = values
            .iter()
            .enumerate()
            .map(|(j, v)| (BASE + 10 * (j as i64 + 1), vec![(*v).to_string()]))
            .collect();
        apply_updates(&oracle, &ours, &updates);
        let ctx = format!("dcounter precision {tag}");
        assert_info_eq(&oracle, &ours, &ctx);
        let end = BASE + 10 * (values.len() as i64 + 1);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, end, 10, &ctx);
    }
}

/// The 29-character `last_ds` boundary is accepted and identical on both
/// sides.
#[test]
fn dcounter_29_char_boundary_matches_oracle() {
    let dir = temp_dir("p50", "dcounter_29");
    let (oracle, ours) = create_both(
        &dir,
        "dc29",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10000000000000000000000000000".into()]),
            (BASE + 20, vec!["20000000000000000000000000000".into()]),
            (BASE + 30, vec!["10000000000000000000000000000".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter 29-char info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "dcounter 29-char fetch",
    );
}

/// A 30-character canonical DCOUNTER value would be silently truncated by
/// the oracle CLI; the crate rejects it with `Error::InvalidSpec` (accepted
/// difference #4 extended to DCOUNTER).
#[test]
fn dcounter_overlong_value_rejected_by_crate() {
    let dir = temp_dir("p50", "dcounter_overlong");
    let ours = dir.path().join("ours.rrd");
    rrrdb::create(&spec(
        &ours,
        BASE,
        10,
        vec![ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        vec![(ConsolidationFunction::Average, 0.5, 1, 100)],
    ))
    .unwrap();
    update(&ours, Timestamp::At(BASE + 10), &[UpdateValue::Value(10.0)]).unwrap();
    let before = std::fs::read(&ours).unwrap();
    for bad in [1e29, 1e-29] {
        let err = update(&ours, Timestamp::At(BASE + 20), &[UpdateValue::Value(bad)]).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("DCOUNTER")),
            "{bad}: got {err:?}"
        );
    }
    assert_eq!(
        std::fs::read(&ours).unwrap(),
        before,
        "failed update leaves file untouched"
    );
}

/// DCOUNTER interleaved U: U breaks the baseline chain, the next known value
/// starts a new baseline, and the one after computes the difference.
#[test]
fn dcounter_interleaved_unknown_matches_oracle() {
    let dir = temp_dir("p50", "dcounter_u");
    let (oracle, ours) = create_both(
        &dir,
        "dcu",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100.5".into()]),  // baseline
            (BASE + 20, vec!["200.75".into()]), // rate 10.025
            (BASE + 30, vec!["U".into()]),      // unknown, breaks chain
            (BASE + 40, vec!["300".into()]),    // new baseline → NaN
            (BASE + 50, vec!["350".into()]),    // rate 5
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter interleaved U info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "dcounter interleaved U fetch",
    );
}

/// DCOUNTER min/max bounds are checked on the signed rate.
#[test]
fn dcounter_bounds_and_heartbeat_match_oracle() {
    let dir = temp_dir("p50", "dcounter_bounds");
    let (oracle, ours) = create_both(
        &dir,
        "dcb",
        BASE,
        10,
        &[ds_spec(
            "dcnt",
            DsType::DCounter,
            600,
            Some(0.0),
            Some(20.0),
        )],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),   // baseline
            (BASE + 20, vec!["250.5".into()]), // rate 15.05, within [0, 20]
            (BASE + 30, vec!["400".into()]),   // rate 14.95, within [0, 20]
            (BASE + 40, vec!["700".into()]),   // rate 30 > max → NaN
            (BASE + 50, vec!["-100".into()]),  // crossing → rate -80 < min → NaN
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter bounds info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "dcounter bounds fetch",
    );

    let dir = temp_dir("p50", "dcounter_hb");
    let (oracle, ours) = create_both(
        &dir,
        "dchb",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 20, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]), // baseline
            (BASE + 40, vec!["250".into()]), // elapsed 30 > hb 20 → NaN
            (BASE + 50, vec!["300".into()]), // elapsed 10 → rate 5
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter heartbeat info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "dcounter heartbeat fetch",
    );
}

/// DCOUNTER partial-step updates use the JKammler split and a multi-step time
/// jump spreads the signed difference across every intervening PDP.
#[test]
fn dcounter_partial_steps_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "dcounter_partial");
    let (oracle, ours) = create_both(
        &dir,
        "dcp",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 5, vec!["10.25".into()]),
            (BASE + 15, vec!["20.25".into()]),
            (BASE + 35, vec!["25.25".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DCOUNTER partial info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "DCOUNTER partial fetch",
    );

    let dir = temp_dir("p50", "dcounter_time_jump");
    let (oracle, ours) = create_both(
        &dir,
        "dcj",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100.5".into()]),
            (BASE + 100, vec!["200.5".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "DCOUNTER time jump info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "DCOUNTER time jump fetch",
    );
}

/// Foreign `last_ds` strings seeded byte-identically into both files, then
/// consumed by DCOUNTER updates: fractions, exponents, whitespace, special
/// tokens and a `U`-prefixed foreign value.
#[test]
fn dcounter_seeded_foreign_last_ds_matches_oracle() {
    for (i, seed) in [
        "1.5", "-1.5", "1e3", " 5", "5.", ".5", "+5", "inf", "nan", "-nan", "Infinity", "nanfoo",
        "Uforeign",
    ]
    .into_iter()
    .enumerate()
    {
        let dir = temp_dir("p50", &format!("dcounter_seed_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "dcs",
            BASE,
            10,
            &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, 1, 100)],
        );
        seed_last_ds_pair(&oracle, &ours, seed);
        apply_updates(
            &oracle,
            &ours,
            &[
                (BASE + 10, vec!["10".into()]),
                (BASE + 20, vec!["20".into()]),
            ],
        );
        let ctx = format!("dcounter seeded last_ds={seed:?}");
        assert_info_eq(&oracle, &ours, &ctx);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, BASE + 30, 10, &ctx);
    }
}

/// An unparseable stored `last_ds` aborts the update in the oracle; the crate
/// returns `Error::CorruptFile` and leaves its file untouched.
#[test]
fn dcounter_unparseable_foreign_last_ds_rejected_by_both() {
    for (i, seed) in ["garbage", "5abc", "1e1025", "1e-1022", "5 "]
        .into_iter()
        .enumerate()
    {
        let dir = temp_dir("p50", &format!("dcounter_bad_seed_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "dcbad",
            BASE,
            10,
            &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, 1, 100)],
        );
        seed_last_ds_pair(&oracle, &ours, seed);
        let ts = BASE + 10;
        let (ok, err) = rrdtool_status(&["update", oracle.to_str().unwrap(), &format!("{ts}:10")]);
        assert!(!ok, "oracle must reject seeded last_ds {seed:?}: {err}");
        let before = std::fs::read(&ours).unwrap();
        let err = update(&ours, Timestamp::At(ts), &[UpdateValue::Value(10.0)]).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("last_ds")),
            "{seed:?}: got {err:?}"
        );
        assert_eq!(
            std::fs::read(&ours).unwrap(),
            before,
            "failed update leaves file untouched for seed {seed:?}"
        );
    }
}

/// An unparseable `last_ds` is never parsed when the update is `U` or when
/// the heartbeat is exceeded; both sides succeed and replace the baseline.
#[test]
fn dcounter_unparseable_last_ds_skipped_on_u_and_heartbeat_matches_oracle() {
    let dir = temp_dir("p50", "dcounter_bad_skip_u");
    let (oracle, ours) = create_both(
        &dir,
        "dcskipu",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    seed_last_ds_pair(&oracle, &ours, "garbage");
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["U".into()]),
            (BASE + 20, vec!["10".into()]),
            (BASE + 30, vec!["20".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter skipped parse on U info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "dcounter skipped parse on U fetch",
    );

    let dir = temp_dir("p50", "dcounter_bad_skip_hb");
    let (oracle, ours) = create_both(
        &dir,
        "dcskiphb",
        BASE,
        10,
        &[ds_spec("dcnt", DsType::DCounter, 20, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    seed_last_ds_pair(&oracle, &ours, "garbage");
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 40, vec!["10".into()]),
            (BASE + 50, vec!["20".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "dcounter skipped parse on heartbeat info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 60,
        10,
        "dcounter skipped parse on heartbeat fetch",
    );
}

/// Canonical non-finite DCOUNTER readings (`NaN`, `inf`) are accepted by the
/// oracle parser and by the crate.
#[test]
fn dcounter_nonfinite_readings_match_oracle() {
    for (i, values) in [["NaN", "10", "20"], ["inf", "10", "20"]]
        .into_iter()
        .enumerate()
    {
        let dir = temp_dir("p50", &format!("dcounter_nonfinite_{i}"));
        let (oracle, ours) = create_both(
            &dir,
            "dcnf",
            BASE,
            10,
            &[ds_spec("dcnt", DsType::DCounter, 600, None, None)],
            &[(ConsolidationFunction::Average, 0.5, 1, 100)],
        );
        let updates: Vec<(i64, Vec<String>)> = values
            .iter()
            .enumerate()
            .map(|(j, v)| (BASE + 10 * (j as i64 + 1), vec![(*v).to_string()]))
            .collect();
        apply_updates(&oracle, &ours, &updates);
        let ctx = format!("dcounter nonfinite {values:?}");
        assert_info_eq(&oracle, &ours, &ctx);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, BASE + 40, 10, &ctx);
    }
}

// --- ABSOLUTE differential tests ---

/// ABSOLUTE computes `v / Δt` from the very first update, with no baseline:
/// decreasing, negative, zero, fractional readings and `U` before/after all
/// match RRDtool 1.11.0 (including `rrd_version = "0003"`).
#[test]
fn absolute_first_decreasing_u_and_values_match_oracle() {
    let dir = temp_dir("p50", "absolute_basic");
    let (oracle, ours) = create_both(
        &dir,
        "abs",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),
            (BASE + 20, vec!["50".into()]),
            (BASE + 30, vec!["U".into()]),
            (BASE + 40, vec!["80".into()]),
            (BASE + 50, vec!["-20".into()]),
            (BASE + 60, vec!["0".into()]),
            (BASE + 70, vec!["12.5".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute basic info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 80,
        10,
        "absolute basic fetch",
    );

    let dir = temp_dir("p50", "absolute_u_first");
    let (oracle, ours) = create_both(
        &dir,
        "absu",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["U".into()]),
            (BASE + 20, vec!["40".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute U-first info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 30,
        10,
        "absolute U-first fetch",
    );
}

/// ABSOLUTE checks min/max bounds against the computed rate `v / Δt` and
/// treats `interval > heartbeat` as unknown while keeping `interval == heartbeat`
/// valid.
#[test]
fn absolute_bounds_and_heartbeat_match_oracle() {
    let dir = temp_dir("p50", "absolute_bounds");
    let (oracle, ours) = create_both(
        &dir,
        "absb",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 600, Some(2.0), Some(5.0))],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["10".into()]),
            (BASE + 20, vec!["20".into()]),
            (BASE + 30, vec!["50".into()]),
            (BASE + 40, vec!["80".into()]),
            (BASE + 60, vec!["100".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute bounds info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 70,
        10,
        "absolute bounds fetch",
    );

    let dir = temp_dir("p50", "absolute_heartbeat");
    let (oracle, ours) = create_both(
        &dir,
        "abshb",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 20, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 20, vec!["100".into()]),
            (BASE + 40, vec!["80".into()]),
            (BASE + 61, vec!["90".into()]),
            (BASE + 71, vec!["U".into()]),
            (BASE + 81, vec!["50".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute heartbeat info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 90,
        10,
        "absolute heartbeat fetch",
    );
}

/// ABSOLUTE partial-step updates use the JKammler proportional split and
/// multi-step time jumps spread the constant rate `v / Δt_actual` across every
/// intervening step.
#[test]
fn absolute_partial_steps_and_time_jump_match_oracle() {
    let dir = temp_dir("p50", "absolute_partial");
    let (oracle, ours) = create_both(
        &dir,
        "absp",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 5, vec!["100".into()]),
            (BASE + 15, vec!["200".into()]),
            (BASE + 35, vec!["50".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute partial info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 40,
        10,
        "absolute partial fetch",
    );

    let dir = temp_dir("p50", "absolute_time_jump");
    let (oracle, ours) = create_both(
        &dir,
        "absj",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["100".into()]),
            (BASE + 100, vec!["200".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute time jump info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 110,
        10,
        "absolute time jump fetch",
    );
}

/// Canonical non-finite ABSOLUTE readings (`inf`, `-inf`, `NaN`) match
/// RRDtool 1.11.0, including the resulting `value = NaN` after `post_int = 0`.
#[test]
fn absolute_nonfinite_readings_match_oracle() {
    let dir = temp_dir("p50", "absolute_nonfinite");
    let (oracle, ours) = create_both(
        &dir,
        "absnf",
        BASE,
        10,
        &[ds_spec("abs", DsType::Absolute, 600, None, None)],
        &[(ConsolidationFunction::Average, 0.5, 1, 100)],
    );
    apply_updates(
        &oracle,
        &ours,
        &[
            (BASE + 10, vec!["inf".into()]),
            (BASE + 20, vec!["-inf".into()]),
            (BASE + 30, vec!["NaN".into()]),
            (BASE + 40, vec!["10".into()]),
        ],
    );
    assert_info_eq(&oracle, &ours, "absolute nonfinite info");
    assert_fetch_eq(
        &oracle,
        &ours,
        "AVERAGE",
        BASE,
        BASE + 50,
        10,
        "absolute nonfinite fetch",
    );
}

// ============================================================================
// Foreign oracle files: read and update with all DS types (issue #20)
// ============================================================================

/// Files created by the oracle for every DS type (including version `0005`
/// for `DCOUNTER`/`DDERIVE`) are read by `RrdState::open` and updated by
/// `rrrdb::update` with the same observable result as `rrdtool update`. The
/// starting file is copied so both update paths begin from identical bytes
/// (including `cur_row`), and the version header is preserved.
///
/// A separate test below covers legacy/foreign version-`0003` files that
/// contain `DCOUNTER` or `DDERIVE`, which RRDtool 1.11.0 also accepts and
/// keeps at `0003`.
#[test]
fn foreign_oracle_files_are_read_and_updated_for_all_ds_types() {
    struct Case {
        tag: &'static str,
        ds: &'static [&'static str],
        updates: &'static [(i64, &'static str)],
        ds_types: &'static [DsType],
        version: &'static [u8; 5],
    }
    let cases = [
        Case {
            tag: "gauge",
            ds: &["DS:g:GAUGE:600:U:U"],
            updates: &[(10, "1.5"), (20, "2.5"), (30, "U"), (40, "4")],
            ds_types: &[DsType::Gauge],
            version: b"0003\0",
        },
        Case {
            tag: "derive",
            ds: &["DS:d:DERIVE:600:U:U"],
            updates: &[
                (10, "100"),
                (20, "150"),
                (30, "U"),
                (40, "200"),
                (50, "250"),
            ],
            ds_types: &[DsType::Derive],
            version: b"0003\0",
        },
        Case {
            tag: "absolute",
            ds: &["DS:a:ABSOLUTE:600:U:U"],
            updates: &[(10, "100"), (20, "200"), (30, "U"), (40, "50")],
            ds_types: &[DsType::Absolute],
            version: b"0003\0",
        },
        Case {
            tag: "dderive",
            ds: &["DS:dd:DDERIVE:600:U:U"],
            updates: &[
                (10, "1.5"),
                (20, "2.25"),
                (30, "-0.5"),
                (40, "U"),
                (50, "3.75"),
            ],
            ds_types: &[DsType::DDerive],
            version: b"0005\0",
        },
        Case {
            tag: "counter",
            ds: &["DS:c:COUNTER:600:U:U"],
            updates: &[
                (10, "1000"),
                (20, "1500"),
                (30, "100"),
                (40, "U"),
                (50, "200"),
            ],
            ds_types: &[DsType::Counter],
            version: b"0003\0",
        },
        Case {
            tag: "dcounter",
            ds: &["DS:dc:DCOUNTER:600:U:U"],
            updates: &[
                (10, "10.5"),
                (20, "12.25"),
                (30, "12"),
                (40, "-5"),
                (50, "U"),
                (60, "-4.5"),
            ],
            ds_types: &[DsType::DCounter],
            version: b"0005\0",
        },
        Case {
            tag: "compute",
            ds: &["DS:a:GAUGE:600:U:U", "DS:c:COMPUTE:a,2,*"],
            updates: &[(10, "3"), (20, "4"), (30, "U"), (40, "5")],
            ds_types: &[DsType::Gauge, DsType::Compute],
            version: b"0003\0",
        },
        Case {
            tag: "all_types",
            ds: &[
                "DS:g:GAUGE:600:U:U",
                "DS:d:DERIVE:600:U:U",
                "DS:a:ABSOLUTE:600:U:U",
                "DS:dd:DDERIVE:600:U:U",
                "DS:c:COUNTER:600:U:U",
                "DS:dc:DCOUNTER:600:U:U",
                "DS:sum:COMPUTE:g,2,*",
            ],
            updates: &[
                (10, "3:100:50:1.5:1000:10.5"),
                (20, "4:120:60:2.0:1200:11"),
                (30, "U:U:U:U:U:U"),
                (40, "5:150:70:2.5:100:12"),
            ],
            ds_types: &[
                DsType::Gauge,
                DsType::Derive,
                DsType::Absolute,
                DsType::DDerive,
                DsType::Counter,
                DsType::DCounter,
                DsType::Compute,
            ],
            version: b"0005\0",
        },
    ];

    for case in cases {
        let dir = temp_dir("p50", &format!("foreign_{}", case.tag));
        let source = dir.path().join("source.rrd");
        let mut args = vec![
            "create".to_string(),
            source.to_str().unwrap().to_string(),
            "--step".to_string(),
            "10".to_string(),
            "--start".to_string(),
            BASE.to_string(),
        ];
        for ds in case.ds {
            args.push((*ds).to_string());
        }
        args.push("RRA:AVERAGE:0.5:1:100".to_string());
        let arg_refs: Vec<&str> = args.iter().map(String::as_str).collect();
        rrdtool(&arg_refs);

        let source_bytes = std::fs::read(&source).unwrap();
        assert_eq!(
            &source_bytes[4..9],
            case.version,
            "{}: oracle source version",
            case.tag
        );
        let oracle = dir.path().join("oracle_updated.rrd");
        let ours = dir.path().join("crate_updated.rrd");
        std::fs::write(&oracle, &source_bytes).unwrap();
        std::fs::write(&ours, &source_bytes).unwrap();

        let state = RrdState::open(&ours).unwrap();
        let types: Vec<DsType> = state.ds_defs.iter().map(|d| d.ds_type).collect();
        assert_eq!(types, case.ds_types, "{}: read DS types", case.tag);
        for (ds_def, ds_type) in state.ds_defs.iter().zip(case.ds_types) {
            if *ds_type == DsType::Compute {
                assert!(
                    ds_def.expression.is_some(),
                    "{}: COMPUTE expression must be validated on read",
                    case.tag
                );
            }
        }

        let mut end = BASE;
        for &(offset, values) in case.updates {
            let ts = BASE + offset;
            end = ts;
            rrdtool(&[
                "update",
                oracle.to_str().unwrap(),
                &format!("{ts}:{values}"),
            ]);
            let update_values: Vec<UpdateValue> =
                values.split(':').map(parse_update_value).collect();
            update(&ours, Timestamp::At(ts), &update_values).unwrap();
        }

        let ctx_info = format!("foreign {} info", case.tag);
        assert_info_eq(&oracle, &ours, &ctx_info);
        let ctx_fetch = format!("foreign {} fetch", case.tag);
        assert_fetch_eq(&oracle, &ours, "AVERAGE", BASE, end + 20, 10, &ctx_fetch);
        let updated = std::fs::read(&ours).unwrap();
        assert_eq!(
            &updated[4..9],
            case.version,
            "{}: updated file version",
            case.tag
        );
        assert_eq!(RrdState::open(&ours).unwrap().last_up, end);
    }
}

/// Legacy/foreign files stamped `0003` even though they contain `DCOUNTER`
/// or `DDERIVE` are accepted by RRDtool 1.11.0 and by the crate on read and
/// update, and both preserve the `0003` header. `create` itself always writes
/// `0005` for these types.
#[test]
fn foreign_0003_double_ds_files_are_read_and_updated_like_oracle() {
    type DoubleDsCase<'a> = (&'a str, &'a str, DsType, &'a [(i64, &'a str)]);
    let cases: &[DoubleDsCase<'_>] = &[
        (
            "dderive",
            "DS:dd:DDERIVE:600:U:U",
            DsType::DDerive,
            &[(10, "1.5"), (20, "2.25"), (30, "U"), (40, "3.75")],
        ),
        (
            "dcounter",
            "DS:dc:DCOUNTER:600:U:U",
            DsType::DCounter,
            &[(10, "10.5"), (20, "12.25"), (30, "-5"), (40, "-4.5")],
        ),
    ];

    for &(tag, ds_def, ds_type, updates) in cases {
        let dir = temp_dir("p50", &format!("foreign_0003_{tag}"));
        let source = dir.path().join("source.rrd");
        rrdtool(&[
            "create",
            source.to_str().unwrap(),
            "--step",
            "10",
            "--start",
            &BASE.to_string(),
            ds_def,
            "RRA:AVERAGE:0.5:1:100",
        ]);
        let source_bytes = std::fs::read(&source).unwrap();
        assert_eq!(
            &source_bytes[4..9],
            b"0005\0",
            "{tag}: oracle create stamps DCOUNTER/DDERIVE files as 0005"
        );
        let mut legacy = source_bytes;
        legacy[4..9].copy_from_slice(b"0003\0");

        let oracle = dir.path().join("oracle_updated.rrd");
        let ours = dir.path().join("crate_updated.rrd");
        std::fs::write(&oracle, &legacy).unwrap();
        std::fs::write(&ours, &legacy).unwrap();

        let state = RrdState::open(&ours).unwrap();
        assert_eq!(state.ds_defs[0].ds_type, ds_type, "{tag}: read DS type");

        let mut end = BASE;
        for &(offset, value) in updates {
            let ts = BASE + offset;
            end = ts;
            rrdtool(&["update", oracle.to_str().unwrap(), &format!("{ts}:{value}")]);
            update(&ours, Timestamp::At(ts), &[parse_update_value(value)]).unwrap();
        }

        assert_info_eq(&oracle, &ours, &format!("legacy {tag} info"));
        assert_fetch_eq(
            &oracle,
            &ours,
            "AVERAGE",
            BASE,
            end + 20,
            10,
            &format!("legacy {tag} fetch"),
        );
        assert_eq!(
            &std::fs::read(&oracle).unwrap()[4..9],
            b"0003\0",
            "{tag}: oracle preserves legacy 0003"
        );
        assert_eq!(
            &std::fs::read(&ours).unwrap()[4..9],
            b"0003\0",
            "{tag}: crate preserves legacy 0003"
        );
    }
}
