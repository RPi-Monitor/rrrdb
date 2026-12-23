//! End-to-end `update` operation (P45).
//!
//! [`update`] connects the four bricks delivered in P40–P44 into a single
//! public entry point: read and validate the file (P40), resolve and
//! validate the timestamp (P41), compute the PDPs (P42/P43), push them
//! into every RRA (P44), then write the modified file back atomically.
//!
//! The file is patched in memory (only the sections that changed:
//! `live_head`, `pdp_prep`, `cdp_prep`, `rra_ptr` and the ring-buffer rows
//! that received a CDP) and written atomically via a temp file + rename,
//! exactly like [`crate::create`].
//!
//! Integrity (P46): the whole image is swapped by a single atomic
//! `rename`, so the file on disk is always either the complete previous
//! state or the complete new state — never a mix. Any error before the
//! rename leaves the original file untouched and removes the temporary
//! file. Writers are not serialized: concurrent replacement calls race and
//! the last rename wins (ADR-0018). See `docs/update-integrity.md` for the
//! full guarantee and its limits (power loss, concurrency).

use std::path::Path;

use crate::api::{DsType, Timestamp, UpdateValue};
use crate::atomic::write_bytes_atomic;
use crate::compute::ComputeProgram;
use crate::error::Error;
use crate::format::{
    self, CdpPrep, FixedStr, PdpPrep, RraPtr, DOUBLE_SIZE, LAST_DS_LEN, ULONG_SIZE,
};
use crate::reader::{read_bounded, CdpPrepState, PdpPrepState, RrdState};
use crate::time_seq::ResolvedTime;
use crate::{pdp, rra};

/// One bulk ring-buffer write run for a single RRA and update batch: `steps`
/// consecutive rows (starting at `first_row`, wrapping around the ring),
/// every row holding the same per-DS `(primary, secondary)` values — the
/// first row takes the primary, the rest the secondary (oracle
/// `write_to_rras`). Storing runs instead of one entry per cell keeps the
/// plan proportional to `ds_cnt * rra_cnt` per batch instead of
/// `rows * ds_cnt` on a large time jump (P107).
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct RingRun {
    /// Index of the RRA.
    pub rra_idx: usize,
    /// Row of the first written row (the ring pointer advances before the
    /// first write).
    pub first_row: u64,
    /// Number of rows written (`rra_step_cnt`, capped at `row_cnt`).
    pub steps: u64,
    /// Per-DS `(CDP_primary_val, CDP_secondary_val)` bulk values, in DS order.
    pub values: Vec<(f64, f64)>,
}

/// The computed result of an update, before it is written to disk.
#[derive(Debug, Clone)]
pub(crate) struct UpdatePlan {
    /// New `last_up` timestamp.
    pub last_up: i64,
    /// New per-DS preparation states.
    pub pdp_preps: Vec<PdpPrepState>,
    /// New per-(RRA, DS) consolidation states, **RRA-major** file order
    /// (`cdp_idx = rra_idx * ds_cnt + ds_idx`, rrdtool 1.11.0).
    pub cdp_preps: Vec<CdpPrepState>,
    /// New ring pointers.
    pub rra_ptrs: Vec<u64>,
    /// Bulk CDP writes to the ring buffers (P107: compact runs, not per-cell).
    pub ring_runs: Vec<RingRun>,
}

/// Pushes one `pdp_temp` batch into every RRA: updates each `cdp_prep`
/// (RRA-major) and appends the ring writes (oracle `update_all_cdp_prep` +
/// `update_aberrant_cdps` + `write_to_rras`).
fn push_pdp_batch(
    state: &RrdState,
    cdp_preps: &mut [CdpPrepState],
    rra_ptrs: &mut [u64],
    ring_runs: &mut Vec<RingRun>,
    elapsed_pdp_st: u64,
    proc_pdp_cnt: u64,
    pdp_temp: &[f64],
) {
    let ds_cnt = state.ds_defs.len();
    for (rra_idx, rra) in state.rra_defs.iter().enumerate() {
        let start_off = rra::start_pdp_offset(rra.pdp_cnt, proc_pdp_cnt);
        let steps = rra::rra_step_cnt(rra.row_cnt, rra.pdp_cnt, elapsed_pdp_st, start_off);
        for (ds_idx, _) in state.ds_defs.iter().enumerate() {
            // RRA-major indexing (rrdtool 1.11.0: cdp_idx = rra_idx * ds_cnt + ds_idx).
            let cdp_idx = rra_idx * ds_cnt + ds_idx;
            if rra.pdp_cnt > 1 {
                cdp_preps[cdp_idx].scratch = rra::update_cdp(
                    &cdp_preps[cdp_idx].scratch,
                    rra.cf,
                    pdp_temp[ds_idx],
                    steps,
                    elapsed_pdp_st,
                    start_off,
                    rra.pdp_cnt,
                    rra.xff,
                );
            } else {
                // pdp_cnt == 1: no consolidation; the oracle sets the bulk
                // values via reset_cdp (elapsed > 2) / update_aberrant_cdps.
                rra::set_bulk_values(
                    &mut cdp_preps[cdp_idx].scratch,
                    pdp_temp[ds_idx],
                    elapsed_pdp_st,
                );
            }
        }
        // write_to_rras: advance cur_row first, then write `steps` rows
        // (first row = primary, rest = secondary). Record one compact run
        // per RRA/batch instead of one entry per cell (P107); the per-DS
        // values are copied from the just-updated scratch so a second
        // (main) batch cannot overwrite the values of the split batch.
        if steps > 0 {
            let first_row = (rra_ptrs[rra_idx] + 1) % rra.row_cnt;
            let values: Vec<(f64, f64)> = (0..ds_cnt)
                .map(|ds_idx| {
                    let cdp_idx = rra_idx * ds_cnt + ds_idx;
                    (
                        rra::bulk_row_value(&cdp_preps[cdp_idx].scratch, 0),
                        rra::bulk_row_value(&cdp_preps[cdp_idx].scratch, 1),
                    )
                })
                .collect();
            ring_runs.push(RingRun {
                rra_idx,
                first_row,
                steps,
                values,
            });
            // `steps <= row_cnt` and the pointer is `< row_cnt`, so this
            // lands on the same row the per-step advance loop ended on.
            rra_ptrs[rra_idx] = (rra_ptrs[rra_idx] + steps) % rra.row_cnt;
        }
    }
}

/// The oracle CLI only accepts "simple signed integers" for DERIVE and
/// COUNTER readings and stores them verbatim in `last_ds` (30-byte field,
/// 29 user chars). Since the crate API takes an `f64`, validate the same
/// contract here: a finite integer whose signed decimal form fits in the
/// `last_ds` field, so the value read back for the next difference is
/// exactly the submitted one.
fn validate_last_ds_value(name: &str, value: f64) -> Result<(), Error> {
    if !value.is_finite()
        || value.fract() != 0.0
        || pdp::last_ds_text(value).len() > LAST_DS_LEN - 1
    {
        return Err(Error::InvalidSpec(format!(
            "DERIVE/COUNTER value for data source '{name}' must be a finite integer \
             whose signed decimal form fits {} characters, got {value}",
            LAST_DS_LEN - 1
        )));
    }
    Ok(())
}

/// DCOUNTER and DDERIVE accept fractional and non-finite `f64` readings (the
/// oracle's `rrd_strtodbl` handles both); the canonical decimal form must
/// still fit the 29-character `last_ds` field so the next update reads it.
fn validate_double_last_ds_value(name: &str, value: f64, ds_type: DsType) -> Result<(), Error> {
    if pdp::last_ds_text(value).len() > LAST_DS_LEN - 1 {
        return Err(Error::InvalidSpec(format!(
            "{} value for data source '{name}' must have a decimal form \
             fitting {} characters, got {value}",
            ds_type.as_str(),
            LAST_DS_LEN - 1
        )));
    }
    Ok(())
}

/// Computes the full update plan from a validated file state.
///
/// This is the pure computation part of [`update`], separated so it can be
/// unit-tested without touching the filesystem. It mirrors the rrdtool
/// 1.11.0 oracle (`process_arg` in rrd_update.c), including the JKammler
/// split of the leftmost open PDP when an update crosses more than one
/// step boundary from a non-aligned `last_up`.
pub(crate) fn plan_update(
    state: &RrdState,
    resolved: &ResolvedTime,
    values: &[UpdateValue],
) -> Result<UpdatePlan, Error> {
    let ds_cnt = state.ds_defs.len();
    let input_ds_cnt = state
        .ds_defs
        .iter()
        .filter(|ds| ds.ds_type != DsType::Compute)
        .count();
    if values.len() != input_ds_cnt {
        return Err(Error::InvalidSpec(format!(
            "expected {input_ds_cnt} update values (COMPUTE data sources are derived), got {}",
            values.len()
        )));
    }

    // Compile each COMPUTE program once for the whole update: every step
    // batch below evaluates the same validated program. A COMPUTE data source
    // read from a file must carry its program; a compile failure means the
    // file state was built without validation (InternalInvariant).
    let mut compute_programs: Vec<Option<ComputeProgram>> = Vec::with_capacity(ds_cnt);
    let mut earlier_names: Vec<&str> = Vec::with_capacity(ds_cnt);
    for ds in &state.ds_defs {
        if let Some(expression) = &ds.expression {
            let program = ComputeProgram::compile(expression, &ds.name, &earlier_names).map_err(
                |reason| {
                    Error::InternalInvariant(format!(
                        "validated COMPUTE program for '{}' is invalid: {reason}",
                        ds.name
                    ))
                },
            )?;
            compute_programs.push(Some(program));
        } else if ds.ds_type == DsType::Compute {
            return Err(Error::CorruptFile(format!(
                "COMPUTE data source '{}' has no expression",
                ds.name
            )));
        } else {
            compute_programs.push(None);
        }
        earlier_names.push(ds.name.as_str());
    }

    let step = state.pdp_step;
    let mut interval = resolved.elapsed as f64;

    // update_pdp_prep: pdp_new = rate * interval per DS, plus new last_ds.
    let mut pdp_new = Vec::with_capacity(ds_cnt);
    let mut last_dss = Vec::with_capacity(ds_cnt);
    let mut input_idx = 0;
    for (i, ds) in state.ds_defs.iter().enumerate() {
        if ds.ds_type == DsType::Compute {
            pdp_new.push(f64::NAN);
            last_dss.push(state.pdp_preps[i].last_ds.clone());
            continue;
        }
        let v = &values[input_idx];
        input_idx += 1;
        if let UpdateValue::Value(value) = v {
            match ds.ds_type {
                DsType::Derive | DsType::Counter => validate_last_ds_value(&ds.name, *value)?,
                DsType::DCounter => {
                    validate_double_last_ds_value(&ds.name, *value, DsType::DCounter)?
                }
                DsType::DDerive => {
                    validate_double_last_ds_value(&ds.name, *value, DsType::DDerive)?
                }
                _ => {}
            }
        }
        let pn = pdp::compute_pdp_new(ds, &state.pdp_preps[i], *v, interval)?;
        pdp_new.push(pn.pdp_new);
        last_dss.push(pn.last_ds);
    }

    let mut pdp_preps = state.pdp_preps.clone();
    let mut cdp_preps = state.cdp_preps.clone();
    let mut rra_ptrs = state.rra_ptrs.clone();
    let mut ring_runs = Vec::new();

    if resolved.elapsed_pdp_st == 0 {
        // simple_update: no step boundary crossed, no ring writes.
        for i in 0..ds_cnt {
            if state.ds_defs[i].ds_type == DsType::Compute {
                continue;
            }
            pdp_preps[i] = pdp::simple_update(
                &state.pdp_preps[i],
                last_dss[i].clone(),
                interval,
                pdp_new[i],
            );
        }
    } else {
        let mut pre_int = resolved.pre_int;
        let post_int = resolved.post_int;
        let mut elapsed_pdp_st = resolved.elapsed_pdp_st;
        let mut proc_pdp_cnt = resolved.proc_pdp_cnt;

        // JKammler bugfix (rrdtool 1.11.0): when the update crosses more than
        // one step and the leftmost PDP was open (pre_int % step > 0), split
        // pdp_new proportionally and process the leftmost PDP separately.
        if elapsed_pdp_st > 1 {
            let sec_open_pdp = (pre_int as u64) % step;
            if sec_open_pdp > 0 {
                let open_pdp_new: Vec<f64> = pdp_new
                    .iter()
                    .map(|pn| {
                        if pn.is_nan() {
                            f64::NAN
                        } else {
                            // Invariant (CODING_STANDARDS.md (guards policy)): interval
                            // = resolved.elapsed as f64 with elapsed > 0
                            // enforced by resolve_update_time, so interval
                            // <= 0.0 is impossible here (the old runtime check
                            // was already documented as an equivalent mutant,
                            // docs/mutation-triage.md).
                            debug_assert!(interval > 0.0);
                            pn * sec_open_pdp as f64 / interval
                        }
                    })
                    .collect();
                for i in 0..ds_cnt {
                    if !pdp_new[i].is_nan() {
                        pdp_new[i] -= open_pdp_new[i];
                    }
                }
                let mut pdp_temp = Vec::with_capacity(ds_cnt);
                for i in 0..ds_cnt {
                    let (t, st) = pdp::process_pdp_st(
                        &state.ds_defs[i],
                        &pdp_preps[i],
                        last_dss[i].clone(),
                        sec_open_pdp as f64,
                        sec_open_pdp as f64,
                        0.0,
                        1,
                        step,
                        open_pdp_new[i],
                    );
                    let t = match &compute_programs[i] {
                        Some(program) => program.evaluate(&pdp_temp),
                        None => t,
                    };
                    pdp_temp.push(t);
                    pdp_preps[i] = st;
                }
                push_pdp_batch(
                    state,
                    &mut cdp_preps,
                    &mut rra_ptrs,
                    &mut ring_runs,
                    1,
                    proc_pdp_cnt,
                    &pdp_temp,
                );
                interval -= sec_open_pdp as f64;
                pre_int -= sec_open_pdp as f64;
                elapsed_pdp_st -= 1;
                proc_pdp_cnt += 1;
            }
        }

        // Main batch: process_all_pdp_st + update_all_cdp_prep + write_to_rras.
        let mut pdp_temp = Vec::with_capacity(ds_cnt);
        for i in 0..ds_cnt {
            let (t, st) = pdp::process_pdp_st(
                &state.ds_defs[i],
                &pdp_preps[i],
                last_dss[i].clone(),
                interval,
                pre_int,
                post_int,
                elapsed_pdp_st,
                step,
                pdp_new[i],
            );
            let t = match &compute_programs[i] {
                Some(program) => program.evaluate(&pdp_temp),
                None => t,
            };
            pdp_temp.push(t);
            pdp_preps[i] = st;
        }
        push_pdp_batch(
            state,
            &mut cdp_preps,
            &mut rra_ptrs,
            &mut ring_runs,
            elapsed_pdp_st,
            proc_pdp_cnt,
            &pdp_temp,
        );
    }

    Ok(UpdatePlan {
        last_up: resolved.at,
        pdp_preps,
        cdp_preps,
        rra_ptrs,
        ring_runs,
    })
}

/// Writes a native `unsigned long` into `buf` at `off` (little-endian).
fn poke_ulong(buf: &mut [u8], off: usize, v: u64) -> Result<(), Error> {
    // P112: the value is computed by the crate and pre-validated, so an encode
    // failure is an internal invariant, not caller input.
    let bytes = format::encode_ulong(v, ULONG_SIZE).ok_or_else(|| {
        Error::InternalInvariant(format!("value {v} does not fit in a native unsigned long"))
    })?;
    buf[off..off + ULONG_SIZE].copy_from_slice(&bytes[..ULONG_SIZE]);
    Ok(())
}

/// Writes a native `time_t` into `buf` at `off` (little-endian).
fn poke_time_t(buf: &mut [u8], off: usize, v: i64) -> Result<(), Error> {
    // P112: resolve_update_time already checked fits_time_t; an encode failure
    // here is an internal invariant.
    let bytes = format::encode_time_t(v, format::TIME_T_SIZE).ok_or_else(|| {
        Error::InternalInvariant(format!("timestamp {v} does not fit in a native time_t"))
    })?;
    buf[off..off + format::TIME_T_SIZE].copy_from_slice(&bytes[..format::TIME_T_SIZE]);
    Ok(())
}

/// Writes an `f64` into `buf` at `off` (little-endian).
fn poke_f64(buf: &mut [u8], off: usize, v: f64) {
    buf[off..off + DOUBLE_SIZE].copy_from_slice(&v.to_le_bytes());
}

/// Writes one `unival` `u_cnt` entry (native ulong + zero padding to
/// `DOUBLE_SIZE`) into `buf` at `off`. `v` carries the count as an `f64`.
fn poke_unival_cnt(buf: &mut [u8], off: usize, v: f64) -> Result<(), Error> {
    // Saturating cast: NaN and negatives become 0 (oracle u_cnt semantics).
    let n = v as u64;
    poke_ulong(buf, off, n)?;
    for b in &mut buf[off + ULONG_SIZE..off + DOUBLE_SIZE] {
        *b = 0;
    }
    Ok(())
}

/// Patches the in-memory file image with the update plan.
///
/// Only the sections that changed are overwritten: `live_head`,
/// `pdp_prep`, `cdp_prep`, `rra_ptr` and the ring-buffer rows that
/// received a CDP.
fn apply_plan_to_bytes(buf: &mut [u8], state: &RrdState, plan: &UpdatePlan) -> Result<(), Error> {
    let layout = &state.layout;
    let ds_cnt = state.ds_cnt as usize;
    let rra_cnt = state.rra_cnt as usize;

    // live_head: last_up + last_up_usec (usec stays 0).
    poke_time_t(buf, layout.live_head_off, plan.last_up)?;
    poke_ulong(buf, layout.live_head_off + format::TIME_T_SIZE, 0)?;

    // pdp_prep[i]: last_ds[30] + padding + scratch[10].
    // scratch[0] (PDP_unkn_sec_cnt) is a u_cnt union member; scratch[1..] are doubles.
    let pdp_scratch_off = format::align_up(LAST_DS_LEN, format::DOUBLE_ALIGN);
    for (i, pdp) in plan.pdp_preps.iter().enumerate() {
        let base = layout.pdp_prep_off + i * PdpPrep::ENCODED_LEN;
        // P112: last_ds is produced by the crate's own last_ds_text (length
        // pre-validated by validate_last_ds_value), so too-long is an internal
        // invariant, not caller input.
        let last_ds = FixedStr::<LAST_DS_LEN>::new(&pdp.last_ds)
            .map_err(|e| Error::InternalInvariant(e.to_string()))?;
        buf[base..base + LAST_DS_LEN].copy_from_slice(last_ds.as_bytes());
        poke_unival_cnt(
            buf,
            base + pdp_scratch_off,
            pdp.scratch[format::PDP_UNKN_SEC_CNT],
        )?;
        for k in 1..format::PAR_COUNT {
            poke_f64(
                buf,
                base + pdp_scratch_off + k * DOUBLE_SIZE,
                pdp.scratch[k],
            );
        }
    }

    // cdp_prep[idx]: scratch[10], RRA-major order (idx = rra_idx * ds_cnt + ds_idx).
    // scratch[0] (CDP_val) and scratch[2..] are doubles; scratch[1]
    // (CDP_unkn_pdp_cnt) is a u_cnt union member.
    for (idx, cdp) in plan.cdp_preps.iter().enumerate() {
        let base = layout.cdp_prep_off + idx * CdpPrep::ENCODED_LEN;
        poke_f64(buf, base, cdp.scratch[format::CDP_VAL]);
        poke_unival_cnt(
            buf,
            base + DOUBLE_SIZE,
            cdp.scratch[format::CDP_UNKN_PDP_CNT],
        )?;
        for k in 2..format::PAR_COUNT {
            poke_f64(buf, base + k * DOUBLE_SIZE, cdp.scratch[k]);
        }
    }

    // rra_ptr[j]: cur_row.
    for (j, &cur_row) in plan.rra_ptrs.iter().enumerate() {
        let off = layout.rra_ptr_off + j * RraPtr::ENCODED_LEN;
        poke_ulong(buf, off, cur_row)?;
    }

    // Ring-buffer writes: compute the base offset of each RRA's data section.
    let mut rra_data_base = layout.data_off;
    let mut rra_bases = Vec::with_capacity(rra_cnt);
    for rra in &state.rra_defs {
        rra_bases.push(rra_data_base);
        rra_data_base += rra.row_cnt as usize * ds_cnt * DOUBLE_SIZE;
    }
    for run in &plan.ring_runs {
        let row_cnt = state.rra_defs[run.rra_idx].row_cnt;
        for k in 0..run.steps {
            let row = (run.first_row + k) % row_cnt;
            for (ds_idx, &(primary, secondary)) in run.values.iter().enumerate() {
                let value = if k == 0 { primary } else { secondary };
                let off = rra_bases[run.rra_idx] + (row as usize * ds_cnt + ds_idx) * DOUBLE_SIZE;
                poke_f64(buf, off, value);
            }
        }
    }

    Ok(())
}

/// Applies one update to an RRD file (P45).
///
/// Reads and validates the file at `path` (P40), resolves and validates
/// `ts` against the file's `last_up` (P41), computes one PDP per data
/// source from `values` (P42/P43), pushes the elapsed steps into every
/// RRA (P44), and writes the modified file back **atomically** (temp file
/// + rename, like [`crate::create`]).
///
/// # Errors
///
/// `values` must contain exactly one [`UpdateValue`] per non-`COMPUTE` data
/// source, in file order (`COMPUTE` PDPs are derived). Returns
/// [`Error::InvalidSpec`] on a count mismatch, on a `DERIVE`/`COUNTER` reading
/// that is not a finite integer whose signed decimal form fits the
/// 29-character `last_ds` field (P102, oracle `rrd_diff` contract), or on a
/// `DCOUNTER`/`DDERIVE` reading whose canonical decimal form exceeds that
/// field; [`Error::CorruptFile`] when the file is not a valid RRD
/// (including one larger than `MAX_FILE_SIZE` bytes, rejected by the bounded
/// read of P101 before anything is read) or when a DCOUNTER/DDERIVE stored
/// `last_ds` cannot be parsed; [`Error::InvalidTimestamp`] when `ts` is not
/// strictly after the file's `last_up`; and [`Error::Io`] on filesystem errors
/// (including a non-regular path).
///
/// # Integrity (P46)
///
/// The whole file image is patched in memory and swapped in a single
/// atomic `rename`, so the file at `path` is always either the complete
/// previous state or the complete new state: a ring pointer is never
/// advanced without its CDP data, because both live in the same image.
/// The file prefix (magic, version, `float_cookie`) is not rewritten, so a
/// foreign version-`0005` file keeps that version after an update.
/// Any error before the rename (read, validation, planning, temp-file
/// creation, write, fsync, rename) leaves the original file untouched
/// and removes the temporary file, so the file stays a valid RRD and the
/// update can simply be retried. Durability limit: the temp file is
/// fsync'd before the rename, but the parent directory is not fsync'd,
/// so a power loss right after a successful return may lose the rename
/// (the update then appears not applied) — the file is never partial.
/// See `docs/update-integrity.md`.
///
/// # Concurrency (ADR-0018)
///
/// Writers are not serialized: two concurrent `update` calls (or a
/// `create(overwrite = true)`) on the same path can both read the same state
/// and publish their temp files; the last `rename` wins and the other change
/// is lost. The file at `path` is always a complete, valid RRD: readers need
/// no lock and see either the previous or the new image.
///
/// # Metadata and links (ADR-0018)
///
/// Replacement writes a new file: permissions and ownership are not
/// preserved (the new file gets the default creation mode masked by the
/// process umask and is owned by the calling process), a symlink at `path`
/// is replaced by the new regular file, and other hardlink names keep the
/// previous inode and data.
///
/// # Example
///
/// ```
/// use std::fs;
/// use rrrdb::{
///     create, update, ArchiveSpec, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType,
///     RrdState, Timestamp, UpdateValue,
/// };
///
/// # fn main() -> Result<(), rrrdb::Error> {
/// let dir = std::env::temp_dir().join(format!("rrrdb-doc-update-{}", std::process::id()));
/// # let _ = fs::remove_dir_all(&dir);
/// fs::create_dir_all(&dir)?;
/// let path = dir.join("example.rrd");
/// let spec = CreateSpec {
///     path: path.clone(),
///     start: Timestamp::At(1_700_000_000),
///     step: 10,
///     data_sources: vec![DataSourceSpec::Input {
///         name: "temperature".into(),
///         ds_type: DsType::Gauge,
///         heartbeat: 600,
///         min: None,
///         max: None,
///     }],
///     archives: vec![ArchiveSpec {
///         cf: ConsolidationFunction::Average,
///         xff: 0.5,
///         pdp_per_cdp: 1,
///         rows: 10,
///     }],
///     overwrite: false,
/// };
/// create(&spec)?;
///
/// update(&path, Timestamp::At(1_700_000_010), &[UpdateValue::Value(21.5)])?;
/// let state = RrdState::open(&path)?;
/// assert_eq!(state.last_up, 1_700_000_010);
/// assert!(matches!(
///     update(&path, Timestamp::At(1_700_000_010), &[UpdateValue::Value(22.0)]),
///     Err(rrrdb::Error::InvalidTimestamp(_))
/// ));
/// fs::remove_dir_all(&dir)?;
/// # Ok(())
/// # }
/// ```
pub fn update(path: &Path, ts: Timestamp, values: &[UpdateValue]) -> Result<(), Error> {
    let mut bytes = read_bounded(path)?;
    let state = RrdState::from_bytes(&bytes)?;
    let resolved = state.resolve_time(ts)?;
    let plan = plan_update(&state, &resolved, values)?;
    apply_plan_to_bytes(&mut bytes, &state, &plan)?;
    write_bytes_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{
        ComputeExpression, ConsolidationFunction, CreateSpec, DataSourceSpec, DsType, MAX_FILE_SIZE,
    };
    use crate::atomic::testkit::{open_real_then_inject, TempDir};
    use crate::atomic::{temp_path_for, write_bytes_atomic_with};
    use crate::format::{CDP_UNKN_PDP_CNT, CDP_VAL};

    fn test_dir(tag: &str) -> TempDir {
        TempDir::new(&format!("p45_{tag}"))
    }

    fn minimal_spec(path: &Path) -> CreateSpec {
        CreateSpec {
            path: path.to_path_buf(),
            start: Timestamp::At(1000),
            step: 10,
            data_sources: vec![DataSourceSpec::Input {
                name: "v".into(),
                ds_type: DsType::Gauge,
                heartbeat: 600,
                min: None,
                max: None,
            }],
            archives: vec![crate::api::ArchiveSpec {
                cf: ConsolidationFunction::Average,
                xff: 0.5,
                pdp_per_cdp: 1,
                rows: 10,
            }],
            overwrite: false,
        }
    }

    fn resolved(at: i64, elapsed: u64, step: u64) -> ResolvedTime {
        crate::time_seq::resolve_update_time(at - elapsed as i64, step, Timestamp::At(at)).unwrap()
    }

    /// Builds a minimal RrdState in memory (1 DS, 1 RRA, step 10, last_up 1000).
    fn minimal_state() -> RrdState {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = test_dir(&format!(
            "state_{}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("s.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        RrdState::open(&path).unwrap()
    }

    /// Same as [`minimal_state`] but with a DERIVE data source.
    fn derive_state() -> RrdState {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = test_dir(&format!(
            "derive_state_{}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("d.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources[0] =
            crate::api::DataSourceSpec::input("v", DsType::Derive, 600, None, None);
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        RrdState::open(&path).unwrap()
    }

    /// Same as [`minimal_state`] but with a DCOUNTER data source.
    fn dcounter_state() -> RrdState {
        use std::sync::atomic::{AtomicU64, Ordering};
        static COUNTER: AtomicU64 = AtomicU64::new(0);
        let dir = test_dir(&format!(
            "dcounter_state_{}",
            COUNTER.fetch_add(1, Ordering::Relaxed)
        ));
        let path = dir.join("d.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources[0] =
            crate::api::DataSourceSpec::input("v", DsType::DCounter, 600, None, None);
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        RrdState::open(&path).unwrap()
    }

    // --- plan_update: value count validation ---

    #[test]
    fn plan_update_rejects_wrong_value_count() {
        let st = minimal_state();
        let res = resolved(1010, 10, 10);
        let err = plan_update(&st, &res, &[]).unwrap_err();
        assert!(
            matches!(err, Error::InvalidSpec(ref m) if m.contains("expected 1")),
            "got {err:?}"
        );
        let err = plan_update(
            &st,
            &res,
            &[UpdateValue::Value(1.0), UpdateValue::Value(2.0)],
        )
        .unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    // --- P102: DERIVE value contract (finite signed integer, last_ds fits) ---

    #[test]
    fn plan_update_rejects_invalid_derive_values() {
        let st = derive_state();
        let res = resolved(1010, 10, 10);
        // Non-integer, non-finite, and signed decimal forms over 29 chars.
        for bad in [1.5, f64::INFINITY, f64::NEG_INFINITY, f64::NAN, 1e30, -1e28] {
            let err = plan_update(&st, &res, &[UpdateValue::Value(bad)]).unwrap_err();
            assert!(
                matches!(err, Error::InvalidSpec(ref m) if m.contains("DERIVE/COUNTER")),
                "{bad}: got {err:?}"
            );
        }
    }

    #[test]
    fn plan_update_accepts_derive_integer_at_last_ds_boundary() {
        let st = derive_state();
        let res = resolved(1010, 10, 10);
        // 29 digits fit exactly; adding a '-' (30 chars) is rejected above.
        let plan = plan_update(&st, &res, &[UpdateValue::Value(1e28)]).unwrap();
        assert_eq!(plan.pdp_preps[0].last_ds.len(), 29);
        assert_eq!(plan.pdp_preps[0].last_ds, "10000000000000000000000000000");
        let plan = plan_update(&st, &res, &[UpdateValue::Value(-42.0)]).unwrap();
        assert_eq!(plan.pdp_preps[0].last_ds, "-42");
    }

    #[test]
    fn plan_update_rejects_compute_without_expression() {
        let mut st = minimal_state();
        st.ds_defs[0].ds_type = DsType::Compute;
        let res = resolved(1010, 10, 10);
        let err = plan_update(&st, &res, &[]).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("no expression")),
            "got {err:?}"
        );
    }

    #[test]
    fn plan_update_rejects_unvalidated_compute_program() {
        let mut st = minimal_state();
        st.ds_defs[0].ds_type = DsType::Compute;
        st.ds_defs[0].expression = Some(vec![ComputeExpression::Add]);
        let res = resolved(1010, 10, 10);
        let err = plan_update(&st, &res, &[]).unwrap_err();
        assert!(
            matches!(err, Error::InternalInvariant(ref m)
                if m.contains("validated COMPUTE program for 'v' is invalid")),
            "got {err:?}"
        );
    }

    // --- DCOUNTER value contract ---

    #[test]
    fn plan_update_accepts_dcounter_fractional_nonfinite_and_boundary_values() {
        let st = dcounter_state();
        let res = resolved(1010, 10, 10);
        for (value, want_last_ds) in [
            (1.5, "1.5"),
            (1e28, "10000000000000000000000000000"),
            (-0.0, "-0"),
            (f64::NAN, "NaN"),
            (f64::INFINITY, "inf"),
            (f64::NEG_INFINITY, "-inf"),
        ] {
            let plan = plan_update(&st, &res, &[UpdateValue::Value(value)]).unwrap();
            assert_eq!(plan.pdp_preps[0].last_ds, want_last_ds, "value={value}");
        }
    }

    #[test]
    fn plan_update_rejects_dcounter_values_longer_than_last_ds_field() {
        let st = dcounter_state();
        let res = resolved(1010, 10, 10);
        for bad in [1e29, -1e29, 1e30, 1e-29] {
            let err = plan_update(&st, &res, &[UpdateValue::Value(bad)]).unwrap_err();
            assert!(
                matches!(err, Error::InvalidSpec(ref m) if m.contains("DCOUNTER")),
                "{bad}: got {err:?}"
            );
        }
    }

    #[test]
    fn plan_update_propagates_dcounter_unparseable_last_ds() {
        let mut st = dcounter_state();
        st.pdp_preps[0].last_ds = "garbage".into();
        let res = resolved(1010, 10, 10);
        let err = plan_update(&st, &res, &[UpdateValue::Value(10.0)]).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("last_ds 'garbage'")),
            "got {err:?}"
        );
    }

    // --- plan_update: single DS, single RRA, pdp_cnt=1 ---
    #[test]
    fn plan_update_single_step_writes_one_cdp_and_advances_row() {
        let st = minimal_state();
        // at 1025: elapsed 25, 2 steps crossed, pre_int 20, post_int 5.
        let res = resolved(1025, 25, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(42.0)]).unwrap();
        assert_eq!(plan.last_up, 1025);
        assert_eq!(plan.rra_ptrs, vec![2]);
        assert_eq!(plan.ring_runs.len(), 1);
        let run = &plan.ring_runs[0];
        assert_eq!(run.rra_idx, 0);
        assert_eq!(run.first_row, 1, "cur_row advances before write");
        assert_eq!(run.steps, 2); // rows 1 and 2
                                  // pdp_temp = (42*25/25*20) / (2*10) = 42; both rows get 42
                                  // (elapsed_pdp_st == 2 → primary and secondary = pdp_temp).
        assert_eq!(run.values, vec![(42.0, 42.0)]);
        // pdp_prep updated: PDP_val keeps rate*post_int = 42*5 = 210.
        assert_eq!(plan.pdp_preps[0].last_ds, "42");
        assert_eq!(plan.pdp_preps[0].scratch[1], 210.0);
        assert_eq!(plan.pdp_preps[0].scratch[0], 0.0);
    }

    #[test]
    fn plan_update_zero_steps_elapsed_writes_nothing() {
        let st = minimal_state();
        // elapsed = 5 < step = 10 → 0 steps
        let res = resolved(1005, 5, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(42.0)]).unwrap();
        assert_eq!(plan.last_up, 1005);
        assert_eq!(plan.rra_ptrs, vec![0]);
        assert!(plan.ring_runs.is_empty());
        // simple_update: PDP_val accumulates rate*interval = 42*5.
        assert_eq!(plan.pdp_preps[0].scratch[1], 210.0);
    }

    #[test]
    fn plan_update_unknown_value_writes_nan_cdp() {
        let st = minimal_state();
        let res = resolved(1010, 10, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Unknown]).unwrap();
        assert_eq!(plan.ring_runs.len(), 1);
        assert_eq!(plan.ring_runs[0].steps, 1);
        assert!(plan.ring_runs[0].values[0].0.is_nan()); // primary = unknown
        assert_eq!(plan.pdp_preps[0].last_ds, "U");
        assert!(plan.pdp_preps[0].scratch[1].is_nan());
        // post_int = 1010 % 10 = 0 → unknown seconds of the new step = 0.
        assert_eq!(plan.pdp_preps[0].scratch[0], 0.0);
    }

    // --- plan_update: multi-step (time jump) ---

    #[test]
    fn plan_update_time_jump_pushes_multiple_steps() {
        let st = minimal_state();
        // elapsed = 35, step = 10 → 3 steps, pdp_cnt = 1 → 3 CDPs written
        let res = resolved(1035, 35, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(7.0)]).unwrap();
        assert_eq!(plan.ring_runs.len(), 1);
        assert_eq!(plan.rra_ptrs, vec![3]);
        let run = &plan.ring_runs[0];
        assert_eq!(run.first_row, 1, "row advances before the first write");
        assert_eq!(run.steps, 3);
        assert_eq!(run.values, vec![(7.0, 7.0)]);
    }

    #[test]
    fn plan_update_ring_wraps_around() {
        let dir = test_dir("wrap");
        let path = dir.join("w.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].rows = 3; // small ring
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        let st = RrdState::open(&path).unwrap();
        // elapsed = 50, step = 10 → 5 steps, pdp_cnt = 1, rows = 3 →
        // rra_step_cnt is capped at row_cnt (oracle min(..., row_cnt)) → 3
        // writes, wrapping around the ring.
        let res = resolved(1050, 50, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(1.0)]).unwrap();
        assert_eq!(plan.ring_runs.len(), 1);
        assert_eq!(plan.ring_runs[0].steps, 3);
        let run = &plan.ring_runs[0];
        let rows: Vec<u64> = (0..run.steps)
            .map(|k| (run.first_row + k) % st.rra_defs[0].row_cnt)
            .collect();
        // cur_row starts at 0, advances before each write: 1,2,0
        assert_eq!(rows, vec![1, 2, 0]);
        assert_eq!(plan.rra_ptrs, vec![0]); // (0 + 3) % 3 = 0
    }

    // --- plan_update: pdp_cnt > 1 (accumulation across steps) ---

    #[test]
    fn plan_update_pdp_cnt_3_consolidates_at_window_boundary() {
        let dir = test_dir("pdp3");
        let path = dir.join("p3.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].pdp_per_cdp = 3;
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        let st = RrdState::open(&path).unwrap();
        // create: cdp unkn_pdp_cnt = (1000 % 30) / 10 = 1, proc_pdp_cnt = 100.

        // at 1020: elapsed_pdp_st = 2, start_pdp_offset = 3 - 100%3 = 2 →
        // rra_step_cnt = (2-2)/3+1 = 1 row. pdp_temp = 10.
        // primary = (0 + 10*2) / (3 - 1) = 10 (AVERAGE, unkn=1).
        let res = resolved(1020, 20, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(10.0)]).unwrap();
        assert_eq!(plan.ring_runs.len(), 1);
        assert_eq!(plan.ring_runs[0].first_row, 1);
        assert_eq!(plan.ring_runs[0].steps, 1);
        assert_eq!(plan.ring_runs[0].values[0].0, 10.0); // primary
        assert_eq!(plan.rra_ptrs, vec![1]);
        // carry-over: (2-2)%3 == 0 → AVERAGE → 0; unkn reset to 0.
        assert_eq!(plan.cdp_preps[0].scratch[CDP_VAL], 0.0);
        assert_eq!(plan.cdp_preps[0].scratch[CDP_UNKN_PDP_CNT], 0.0);

        // at 1030 (from the fresh state): elapsed_pdp_st = 3, start_off = 2 →
        // 1 row, pdp_temp = 20, primary = (0 + 20*2)/(3-1) = 20.
        let res2 = resolved(1030, 30, 10);
        let plan2 = plan_update(&st, &res2, &[UpdateValue::Value(20.0)]).unwrap();
        assert_eq!(plan2.ring_runs.len(), 1);
        assert_eq!(plan2.ring_runs[0].first_row, 1);
        assert_eq!(plan2.ring_runs[0].steps, 1);
        assert_eq!(plan2.ring_runs[0].values[0].0, 20.0); // primary
        assert_eq!(plan2.rra_ptrs, vec![1]);
        // carry-over: (3-2)%3 = 1 → AVERAGE → 20*1 = 20.
        assert_eq!(plan2.cdp_preps[0].scratch[CDP_VAL], 20.0);
    }

    #[test]
    fn plan_update_no_completed_cdp_writes_no_ring_run() {
        let dir = test_dir("pdp3zero");
        let path = dir.join("p3z.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].pdp_per_cdp = 3;
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        let st = RrdState::open(&path).unwrap();
        // One step elapsed, start_pdp_offset = 2 > 1 → rra_step_cnt = 0: the
        // CDP only accumulates, no row is written and no run is planned (P107).
        let res = resolved(1010, 10, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(10.0)]).unwrap();
        assert!(plan.ring_runs.is_empty());
        assert_eq!(plan.rra_ptrs, vec![0]);
    }

    // --- plan_update: multi-DS, multi-RRA ---

    #[test]
    fn plan_update_multi_ds_multi_rra() {
        let dir = test_dir("multi");
        let path = dir.join("m.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources.push(DataSourceSpec::Input {
            name: "w".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        });
        spec.archives.push(crate::api::ArchiveSpec {
            cf: ConsolidationFunction::Maximum,
            xff: 0.5,
            pdp_per_cdp: 2,
            rows: 5,
        });
        crate::create_with_cur_row(&spec, &[0, 0]).unwrap();
        let st = RrdState::open(&path).unwrap();

        // 2 steps elapsed, RRA[1] has pdp_cnt=2 → 1 consolidation per DS
        let res = resolved(1020, 20, 10);
        let plan = plan_update(
            &st,
            &res,
            &[UpdateValue::Value(10.0), UpdateValue::Value(99.0)],
        )
        .unwrap();

        // RRA 0 (pdp_cnt=1): one run of 2 rows (rows 1,2) for both DS.
        // RRA 1 (pdp_cnt=2): one run of 1 row (row 1) for both DS.
        let rra0: Vec<&RingRun> = plan.ring_runs.iter().filter(|r| r.rra_idx == 0).collect();
        let rra1: Vec<&RingRun> = plan.ring_runs.iter().filter(|r| r.rra_idx == 1).collect();
        assert_eq!(rra0.len(), 1);
        assert_eq!((rra0[0].first_row, rra0[0].steps), (1, 2));
        assert_eq!(rra0[0].values, vec![(10.0, 10.0), (99.0, 99.0)]);
        assert_eq!(rra1.len(), 1);
        assert_eq!((rra1[0].first_row, rra1[0].steps), (1, 1));
        assert_eq!(plan.rra_ptrs, vec![2, 1]);
        // RRA 1 MAX of (10,10) = 10 for DS 0, MAX of (99,99) = 99 for DS 1
        // (primary values of the single written row).
        assert_eq!(rra1[0].values[0].0, 10.0);
        assert_eq!(rra1[0].values[1].0, 99.0);
    }

    // --- apply_plan_to_bytes: patch correctness ---

    #[test]
    fn apply_plan_patches_all_sections() {
        let dir = test_dir("patch");
        let path = dir.join("p.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let state = RrdState::from_bytes(&bytes).unwrap();
        let res = resolved(1010, 10, 10);
        let plan = plan_update(&state, &res, &[UpdateValue::Value(42.0)]).unwrap();
        apply_plan_to_bytes(&mut bytes, &state, &plan).unwrap();

        // Re-parse the patched bytes: must be a valid file with updated state.
        let st2 = RrdState::from_bytes(&bytes).unwrap();
        assert_eq!(st2.last_up, 1010);
        assert_eq!(st2.pdp_preps[0].last_ds, "42");
        // post_int = 1010 % 10 = 0 → PDP_val = rate * 0 = 0.
        assert_eq!(st2.pdp_preps[0].scratch[1], 0.0);
        assert_eq!(st2.rra_ptrs, vec![1]);

        // Check the ring write: data_off + row 1 * ds_cnt * 8 (cur_row advanced to 1)
        let off = st2.layout.data_off + 8;
        let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        assert_eq!(v, 42.0);
    }

    #[test]
    fn apply_plan_patches_every_ds_pdp_prep_with_multi_ds() {
        // Guards `i * PdpPrep::ENCODED_LEN` against `i / PdpPrep::ENCODED_LEN`:
        // with 2 DS, i=1 must write at pdp_prep_off + ENCODED_LEN, not at
        // pdp_prep_off + 0.
        let dir = test_dir("patch_multi");
        let path = dir.join("m.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources.push(DataSourceSpec::Input {
            name: "w".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        });
        crate::create_with_cur_row(&spec, &[0]).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let state = RrdState::from_bytes(&bytes).unwrap();
        // at 1025: elapsed 25, post_int 5 → PDP_val = rate * 5 = 55 / 110.
        let res = resolved(1025, 25, 10);
        let plan = plan_update(
            &state,
            &res,
            &[UpdateValue::Value(11.0), UpdateValue::Value(22.0)],
        )
        .unwrap();
        apply_plan_to_bytes(&mut bytes, &state, &plan).unwrap();

        let st2 = RrdState::from_bytes(&bytes).unwrap();
        assert_eq!(st2.pdp_preps[0].last_ds, "11");
        assert_eq!(st2.pdp_preps[0].scratch[1], 55.0);
        assert_eq!(st2.pdp_preps[1].last_ds, "22");
        assert_eq!(
            st2.pdp_preps[1].scratch[1], 110.0,
            "DS 1 pdp_prep must be patched"
        );
    }

    // --- update: end-to-end on a real file ---

    #[test]
    fn update_end_to_end_single_value() {
        let dir = test_dir("e2e");
        let path = dir.join("e.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();

        // at 1025: elapsed 25, 2 steps crossed → 2 ring rows, PDP_val = 42*5.
        update(&path, Timestamp::At(1025), &[UpdateValue::Value(42.0)]).unwrap();

        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1025);
        assert_eq!(st.pdp_preps[0].last_ds, "42");
        assert_eq!(st.pdp_preps[0].scratch[1], 210.0);
        assert_eq!(st.rra_ptrs, vec![2]);
    }

    #[test]
    fn update_end_to_end_sequence_of_updates() {
        let dir = test_dir("seq");
        let path = dir.join("s.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();

        update(&path, Timestamp::At(1010), &[UpdateValue::Value(10.0)]).unwrap();
        update(&path, Timestamp::At(1020), &[UpdateValue::Value(20.0)]).unwrap();
        update(&path, Timestamp::At(1030), &[UpdateValue::Unknown]).unwrap();

        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1030);
        assert_eq!(st.pdp_preps[0].last_ds, "U");
        assert!(st.pdp_preps[0].scratch[1].is_nan());
        assert_eq!(st.rra_ptrs, vec![3]);
    }

    #[test]
    fn update_rejects_timestamp_not_after_last_up() {
        let dir = test_dir("badts");
        let path = dir.join("b.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        // last_up = 1000, try 1000 (equal) and 999 (before)
        let err = update(&path, Timestamp::At(1000), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
        let err = update(&path, Timestamp::At(999), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
        // File must be unchanged
        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1000);
    }

    #[test]
    fn update_rejects_wrong_value_count() {
        let dir = test_dir("badcount");
        let path = dir.join("c.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        let err = update(&path, Timestamp::At(1010), &[]).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    #[test]
    fn update_missing_file_is_io_error() {
        let dir = test_dir("missing");
        let path = dir.join("nope.rrd");
        let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
    }

    #[test]
    fn update_corrupt_file_is_corrupt_error() {
        let dir = test_dir("corrupt");
        let path = dir.join("bad.rrd");
        std::fs::write(&path, b"not an rrd file").unwrap();
        let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
    }

    #[test]
    fn update_rejects_non_regular_and_oversized_files_without_touching_them() {
        // P101: the bounded read rejects before any temp file is created.
        let dir = test_dir("bounded");
        let subdir = dir.join("sub");
        std::fs::create_dir(&subdir).unwrap();
        let err = update(&subdir, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(
            matches!(err, Error::Io(ref e) if e.kind() == std::io::ErrorKind::InvalidInput),
            "got {err:?}"
        );
        let path = dir.join("huge.rrd");
        let f = std::fs::File::create(&path).unwrap();
        f.set_len(MAX_FILE_SIZE + 1).unwrap();
        drop(f);
        let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(
            matches!(err, Error::CorruptFile(ref m) if m.contains("exceeds maximum allowed")),
            "got {err:?}"
        );
        // Untouched and no temporary file left behind.
        assert_eq!(std::fs::metadata(&path).unwrap().len(), MAX_FILE_SIZE + 1);
        let mut names: Vec<_> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name())
            .collect();
        names.sort();
        assert_eq!(
            names,
            vec![
                std::ffi::OsString::from("huge.rrd"),
                std::ffi::OsString::from("sub")
            ],
            "only sub/ and huge.rrd must remain: no temp file leak"
        );
    }

    #[test]
    fn update_leaves_no_temp_file_on_success() {
        let dir = test_dir("notmp");
        let path = dir.join("n.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap();
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        // Only the .rrd remains: no temp file leak.
        assert_eq!(entries.len(), 1, "only n.rrd must remain");
        assert_eq!(
            entries[0].as_ref().unwrap().file_name(),
            std::ffi::OsString::from("n.rrd")
        );
    }

    #[test]
    fn update_with_time_jump_writes_unknown_intermediate_cdps() {
        let dir = test_dir("jump");
        let path = dir.join("j.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        // Jump from 1000 to 1050: 5 steps, all carrying the submitted value
        // (in this model every elapsed step gets the same PDP value).
        update(&path, Timestamp::At(1050), &[UpdateValue::Value(5.0)]).unwrap();
        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1050);
        assert_eq!(st.rra_ptrs, vec![5]);
        // All 5 ring rows (1..=5) should hold 5.0
        let bytes = std::fs::read(&path).unwrap();
        for row in 1..=5usize {
            let off = st.layout.data_off + row * DOUBLE_SIZE;
            let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
            assert_eq!(v, 5.0, "row {row}");
        }
    }

    // --- poke helpers ---

    #[test]
    fn poke_ulong_and_time_t_round_trip() {
        let mut buf = vec![0u8; 64];
        poke_ulong(&mut buf, 0, 42).unwrap();
        assert_eq!(&buf[0..ULONG_SIZE], &42u64.to_le_bytes()[..ULONG_SIZE]);
        poke_time_t(&mut buf, 32, -1).unwrap();
        let back = format::encode_time_t(-1, format::TIME_T_SIZE).unwrap();
        assert_eq!(
            &buf[32..32 + format::TIME_T_SIZE],
            &back[..format::TIME_T_SIZE]
        );
    }

    #[test]
    fn poke_f64_writes_little_endian() {
        let mut buf = vec![0u8; 8];
        poke_f64(&mut buf, 0, 3.5);
        assert_eq!(&buf[..], &3.5f64.to_le_bytes());
    }

    // 32-bit only: on 64-bit, u64::MAX fits in a native ulong, so the error
    // path of poke_ulong is unreachable. Covered by the i686 target run (docs/testing-strategy.md).
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn poke_ulong_rejects_values_above_native_range_on_32_bit() {
        let mut buf = vec![0u8; 8];
        let err = poke_ulong(&mut buf, 0, u64::MAX).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
    }

    // 32-bit only: same reasoning for poke_time_t.
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn poke_time_t_rejects_values_above_native_range_on_32_bit() {
        let mut buf = vec![0u8; 8];
        let err = poke_time_t(&mut buf, 0, i64::MAX).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
    }

    #[test]
    fn apply_plan_rejects_too_long_last_ds() {
        // compute_pdp truncates last_ds to 29 chars, so this can only happen
        // with a hand-crafted plan; still, the error path must be covered.
        let st = minimal_state();
        let mut plan =
            plan_update(&st, &resolved(1010, 10, 10), &[UpdateValue::Value(1.0)]).unwrap();
        plan.pdp_preps[0].last_ds = "x".repeat(31); // > LAST_DS_LEN (30)
        let mut bytes = vec![0u8; st.layout.total_len];
        let err = apply_plan_to_bytes(&mut bytes, &st, &plan).unwrap_err();
        assert!(matches!(err, Error::InternalInvariant(_)), "got {err:?}");
    }

    // --- P46: fault injection at each phase of the atomic write ---
    // (InjectSink / open_real_then_inject live in `crate::atomic::testkit`;
    // the pure helper tests live in `src/atomic.rs`.)

    /// P46 invariants after a failed atomic write on a real RRD file:
    /// I/O error returned, original file byte-identical and still a valid
    /// RRD, and no temporary file left in the directory.
    fn assert_write_failure_invariants(dir: &Path, path: &Path, before: &[u8], err: Error) {
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        let after = std::fs::read(path).unwrap();
        assert_eq!(before, after, "original file must be byte-identical");
        let st = RrdState::open(path).unwrap();
        assert_eq!(st.last_up, 1000, "file must still be a valid RRD");
        let leaks: Vec<_> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| {
                let name = e.unwrap().file_name();
                let name = name.to_str().unwrap();
                name.contains("rrrdb-tmp").then(|| name.to_string())
            })
            .collect();
        assert!(leaks.is_empty(), "temp file leak: {leaks:?}");
    }

    #[test]
    fn write_failure_at_create_phase_leaves_file_untouched() {
        let dir = test_dir("p46_fail_create");
        let path = dir.join("x.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err = write_bytes_atomic_with::<std::fs::File, _>(&path, b"new content", |_tmp| {
            // EACCES: simulated permission error when creating the temp file.
            Err(std::io::Error::from_raw_os_error(13))
        })
        .unwrap_err();
        assert_write_failure_invariants(&dir, &path, &before, err);
    }

    #[test]
    fn write_failure_at_write_phase_leaves_file_untouched() {
        let dir = test_dir("p46_fail_write");
        let path = dir.join("x.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err =
            write_bytes_atomic_with(&path, b"new content", open_real_then_inject(true, false))
                .unwrap_err();
        assert_write_failure_invariants(&dir, &path, &before, err);
    }

    #[test]
    fn write_failure_at_sync_phase_leaves_file_untouched() {
        let dir = test_dir("p46_fail_sync");
        let path = dir.join("x.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err =
            write_bytes_atomic_with(&path, b"new content", open_real_then_inject(false, true))
                .unwrap_err();
        assert_write_failure_invariants(&dir, &path, &before, err);
    }

    #[test]
    fn write_through_injected_sink_without_failure_replaces_file() {
        // Covers the success path of write_bytes_atomic_with (and the
        // non-failing arms of InjectSink): the rename must happen.
        let dir = test_dir("p46_inject_ok");
        let path = dir.join("x.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();

        write_bytes_atomic_with(&path, b"replacement", open_real_then_inject(false, false))
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "no temp file must remain");
    }

    #[test]
    fn failed_atomic_write_then_real_update_recovers() {
        // P46 recovery: after an injected failure the file is still valid
        // and a subsequent real `update` applies on top of the old state.
        let dir = test_dir("p46_recover");
        let path = dir.join("x.rrd");
        crate::create_with_cur_row(&minimal_spec(&path), &[0]).unwrap();
        update(&path, Timestamp::At(1010), &[UpdateValue::Value(42.0)]).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err = write_bytes_atomic_with(&path, b"garbage", open_real_then_inject(false, true))
            .unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        assert_eq!(std::fs::read(&path).unwrap(), before, "file untouched");

        // Recovery: the next update sees last_up = 1010 and applies at 1020.
        update(&path, Timestamp::At(1020), &[UpdateValue::Value(7.0)]).unwrap();
        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1020);
        assert_eq!(st.pdp_preps[0].last_ds, "7");
        // post_int = 1020 % 10 = 0 → PDP_val = 0.
        assert_eq!(st.pdp_preps[0].scratch[1], 0.0);
        assert_eq!(st.rra_ptrs, vec![2], "row 1 kept 42, row 2 gets 7");
    }

    #[test]
    fn temp_path_for_is_reexported_from_the_shared_atomic_module() {
        // The temp-name logic now lives in `crate::atomic` (P64 A1); this
        // keeps a wiring test that `update`'s tests use the shared helper.
        let p = temp_path_for(Path::new("/some/dir/x.rrd")).unwrap();
        let name = p.file_name().unwrap().to_str().unwrap();
        assert!(name.starts_with(".x.rrd.rrrdb-tmp-"), "got {name}");
    }
}
