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
//! file. See `docs/update-integrity.md` for the full guarantee and its
//! limits (power loss, concurrency).

use std::io::Write;
use std::path::Path;

use crate::api::{Timestamp, UpdateValue};
use crate::error::Error;
use crate::format::{
    self, CdpPrep, FixedStr, PdpPrep, RraPtr, DOUBLE_SIZE, LAST_DS_LEN, ULONG_SIZE,
};
use crate::pdp::compute_pdp;
use crate::reader::{CdpPrepState, PdpPrepState, RrdState, SCRATCH_LEN};
use crate::rra::{accumulate_pdp, consolidate, reset_scratch, CDP_PDP_CNT};
use crate::time_seq::ResolvedTime;

/// One CDP value to write into a ring-buffer row.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct RingWrite {
    /// Index of the RRA.
    pub rra_idx: usize,
    /// Row in the ring buffer.
    pub row: u64,
    /// Index of the DS within the row.
    pub ds_idx: usize,
    /// CDP value (NaN = unknown).
    pub value: f64,
}

/// The computed result of an update, before it is written to disk.
#[derive(Debug, Clone)]
pub(crate) struct UpdatePlan {
    /// New `last_up` timestamp.
    pub last_up: i64,
    /// New per-DS preparation states.
    pub pdp_preps: Vec<PdpPrepState>,
    /// New per-(DS, RRA) consolidation states (DS-major order).
    pub cdp_preps: Vec<CdpPrepState>,
    /// New ring pointers.
    pub rra_ptrs: Vec<u64>,
    /// CDP values to write into the ring buffers.
    pub ring_writes: Vec<RingWrite>,
}

/// Computes the full update plan from a validated file state.
///
/// This is the pure computation part of [`update`], separated so it can be
/// unit-tested without touching the filesystem.
pub(crate) fn plan_update(
    state: &RrdState,
    resolved: &ResolvedTime,
    values: &[UpdateValue],
) -> Result<UpdatePlan, Error> {
    let ds_cnt = state.ds_defs.len();
    if values.len() != ds_cnt {
        return Err(Error::InvalidSpec(format!(
            "expected {ds_cnt} update values, got {}",
            values.len()
        )));
    }

    // P42/P43: compute the PDP for each DS.
    let mut pdp_results = Vec::with_capacity(ds_cnt);
    for (i, v) in values.iter().enumerate() {
        pdp_results.push(compute_pdp(
            &state.ds_defs[i],
            &state.pdp_preps[i],
            *v,
            resolved,
        ));
    }

    // P44: push the PDPs into every RRA. Each RRA has a single `cur_row`
    // shared by all DS, so we accumulate step by step: at each step we
    // accumulate one PDP per DS; when every DS reaches `pdp_cnt`, we
    // consolidate all of them, write one CDP per DS at `cur_row`, and
    // advance `cur_row` once.
    let rra_cnt = state.rra_defs.len();
    let mut cdp_preps = state.cdp_preps.clone();
    let mut rra_ptrs = state.rra_ptrs.clone();
    let mut ring_writes = Vec::new();

    for (rra_idx, rra) in state.rra_defs.iter().enumerate() {
        let mut cur_row = rra_ptrs[rra_idx];
        for _step in 0..resolved.steps_elapsed {
            let mut all_full = true;
            for (ds_idx, pdp) in pdp_results.iter().enumerate() {
                let cdp_idx = ds_idx * rra_cnt + rra_idx;
                cdp_preps[cdp_idx].scratch =
                    accumulate_pdp(rra.cf, &cdp_preps[cdp_idx].scratch, pdp.value);
                let cnt = cdp_preps[cdp_idx].scratch[CDP_PDP_CNT].max(0.0) as u64;
                if cnt < rra.pdp_cnt {
                    all_full = false;
                }
            }
            if all_full {
                // rrdtool semantics: advance cur_row first, then write the
                // CDP at the new cur_row (the row `cur_row` carries the
                // timestamp `last_up`).
                cur_row = (cur_row + 1) % rra.row_cnt;
                for (ds_idx, _) in pdp_results.iter().enumerate() {
                    let cdp_idx = ds_idx * rra_cnt + rra_idx;
                    let cdp =
                        consolidate(rra.cf, &cdp_preps[cdp_idx].scratch, rra.pdp_cnt, rra.xff);
                    ring_writes.push(RingWrite {
                        rra_idx,
                        row: cur_row,
                        ds_idx,
                        value: cdp,
                    });
                    cdp_preps[cdp_idx].scratch = reset_scratch();
                }
            }
        }
        rra_ptrs[rra_idx] = cur_row;
    }

    // Build the new pdp_prep states from the PDP results.
    let pdp_preps: Vec<PdpPrepState> = pdp_results
        .iter()
        .map(|r| {
            let mut scratch = [0.0; SCRATCH_LEN];
            scratch[0] = r.unknown_sec as f64;
            scratch[1] = r.value;
            PdpPrepState {
                last_ds: r.last_ds.clone(),
                scratch,
            }
        })
        .collect();

    Ok(UpdatePlan {
        last_up: resolved.at,
        pdp_preps,
        cdp_preps,
        rra_ptrs,
        ring_writes,
    })
}

/// Writes a native `unsigned long` into `buf` at `off` (little-endian).
fn poke_ulong(buf: &mut [u8], off: usize, v: u64) -> Result<(), Error> {
    let bytes = format::encode_ulong(v, ULONG_SIZE).ok_or_else(|| {
        Error::InvalidSpec(format!("value {v} does not fit in a native unsigned long"))
    })?;
    buf[off..off + ULONG_SIZE].copy_from_slice(&bytes);
    Ok(())
}

/// Writes a native `time_t` into `buf` at `off` (little-endian).
fn poke_time_t(buf: &mut [u8], off: usize, v: i64) -> Result<(), Error> {
    let bytes = format::encode_time_t(v, format::TIME_T_SIZE).ok_or_else(|| {
        Error::InvalidSpec(format!("timestamp {v} does not fit in a native time_t"))
    })?;
    buf[off..off + format::TIME_T_SIZE].copy_from_slice(&bytes);
    Ok(())
}

/// Writes an `f64` into `buf` at `off` (little-endian).
fn poke_f64(buf: &mut [u8], off: usize, v: f64) {
    buf[off..off + DOUBLE_SIZE].copy_from_slice(&v.to_le_bytes());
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
    let pdp_scratch_off = format::align_up(LAST_DS_LEN, format::DOUBLE_ALIGN);
    for (i, pdp) in plan.pdp_preps.iter().enumerate() {
        let base = layout.pdp_prep_off + i * PdpPrep::ENCODED_LEN;
        let last_ds = FixedStr::<LAST_DS_LEN>::new(&pdp.last_ds)
            .map_err(|e| Error::InvalidSpec(e.to_string()))?;
        buf[base..base + LAST_DS_LEN].copy_from_slice(last_ds.as_bytes());
        for (k, &v) in pdp.scratch.iter().enumerate() {
            poke_f64(buf, base + pdp_scratch_off + k * DOUBLE_SIZE, v);
        }
    }

    // cdp_prep[idx]: scratch[10] (DS-major order: idx = ds_idx * rra_cnt + rra_idx).
    for (idx, cdp) in plan.cdp_preps.iter().enumerate() {
        let base = layout.cdp_prep_off + idx * CdpPrep::ENCODED_LEN;
        for (k, &v) in cdp.scratch.iter().enumerate() {
            poke_f64(buf, base + k * DOUBLE_SIZE, v);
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
    for w in &plan.ring_writes {
        let off = rra_bases[w.rra_idx] + (w.row as usize * ds_cnt + w.ds_idx) * DOUBLE_SIZE;
        poke_f64(buf, off, w.value);
    }

    Ok(())
}

/// A writable sink that can also be flushed to stable storage.
///
/// `std::fs::File` implements it via `fsync`. Tests implement it with a
/// sink that can be told to fail at the write or sync phase, so each
/// phase of the atomic write can be fault-injected (P46).
pub(crate) trait SyncWrite: Write {
    /// Flushes all buffered data to stable storage.
    fn sync_all(&mut self) -> std::io::Result<()>;
}

impl SyncWrite for std::fs::File {
    fn sync_all(&mut self) -> std::io::Result<()> {
        std::fs::File::sync_all(self)
    }
}

/// Builds the temporary-file path used by the atomic write: same directory
/// as `path` (same filesystem, so `rename` is atomic), hidden, and unique
/// per process and per call.
fn temp_path_for(path: &Path) -> Result<std::path::PathBuf, Error> {
    use std::sync::atomic::{AtomicU64, Ordering};

    let dir = path.parent().unwrap_or_else(|| Path::new(""));
    let file_name = path
        .file_name()
        .and_then(|n| n.to_str())
        .ok_or_else(|| Error::InvalidSpec(format!("invalid target path: {}", path.display())))?;
    static COUNTER: AtomicU64 = AtomicU64::new(0);
    Ok(dir.join(format!(
        ".{file_name}.rrrdb-tmp-{}-{}",
        std::process::id(),
        COUNTER.fetch_add(1, Ordering::Relaxed)
    )))
}

/// Core of [`write_bytes_atomic`], with an injectable temp-file opener so
/// tests can fail each phase independently (P46 fault injection).
///
/// Phases: create the temp file through `open_tmp`, write all of `bytes`,
/// `sync_all` it, then `rename` it over `path`. The `rename` is atomic
/// because the temp file lives in the same directory as `path`. On any
/// error the temp file is removed and `path` is left untouched: the file
/// at `path` is always either the complete previous state or the
/// complete new state, never a partial mix.
fn write_bytes_atomic_with<W, F>(path: &Path, bytes: &[u8], open_tmp: F) -> Result<(), Error>
where
    W: SyncWrite,
    F: FnOnce(&Path) -> std::io::Result<W>,
{
    let tmp = temp_path_for(path)?;
    let result = (|| -> Result<(), Error> {
        let mut file = open_tmp(&tmp)?;
        file.write_all(bytes)?;
        file.sync_all()?;
        std::fs::rename(&tmp, path)?;
        Ok(())
    })();
    if result.is_err() {
        // Best-effort cleanup: never leak the temporary file.
        let _ = std::fs::remove_file(&tmp);
    }
    result
}

/// Writes `bytes` atomically to `path`: temp file in the same directory,
/// fully written and fsync'd, then renamed over `path`. On error the temp
/// file is removed and the original file is left untouched (P46).
fn write_bytes_atomic(path: &Path, bytes: &[u8]) -> Result<(), Error> {
    use std::fs::OpenOptions;

    write_bytes_atomic_with(path, bytes, |tmp| {
        OpenOptions::new().write(true).create_new(true).open(tmp)
    })
}

/// Applies one update to an RRD file (P45).
///
/// Reads and validates the file at `path` (P40), resolves and validates
/// `ts` against the file's `last_up` (P41), computes one PDP per data
/// source from `values` (P42/P43), pushes the elapsed steps into every
/// RRA (P44), and writes the modified file back **atomically** (temp file
/// + rename, like [`crate::create`]).
///
/// `values` must contain exactly one [`UpdateValue`] per data source, in
/// file order. Returns [`Error::InvalidSpec`] on a count mismatch,
/// [`Error::InvalidTimestamp`] when `ts` is not strictly after the file's
/// `last_up`, [`Error::CorruptFile`] when the file is not a valid RRD, and
/// [`Error::Io`] on filesystem errors.
///
/// # Integrity (P46)
///
/// The whole file image is patched in memory and swapped in a single
/// atomic `rename`, so the file at `path` is always either the complete
/// previous state or the complete new state: a ring pointer is never
/// advanced without its CDP data, because both live in the same image.
/// Any error before the rename (read, validation, planning, temp-file
/// creation, write, fsync, rename) leaves the original file untouched
/// and removes the temporary file, so the file stays a valid RRD and the
/// update can simply be retried. Durability limit: the temp file is
/// fsync'd before the rename, but the parent directory is not fsync'd,
/// so a power loss right after a successful return may lose the rename
/// (the update then appears not applied) — the file is never partial.
/// See `docs/update-integrity.md`.
pub fn update(path: &Path, ts: Timestamp, values: &[UpdateValue]) -> Result<(), Error> {
    let mut bytes = std::fs::read(path)?;
    let state = RrdState::from_bytes(&bytes)?;
    let resolved = state.resolve_time(ts)?;
    let plan = plan_update(&state, &resolved, values)?;
    apply_plan_to_bytes(&mut bytes, &state, &plan)?;
    write_bytes_atomic(path, &bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::api::{ConsolidationFunction, CreateSpec, DataSourceSpec, DsType};
    use crate::rra::CDP_VAL;

    fn test_dir(tag: &str) -> std::path::PathBuf {
        let base = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("target/tmp");
        let dir = base.join(format!("rrrdb_p45_{tag}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn minimal_spec(path: &Path) -> CreateSpec {
        CreateSpec {
            path: path.to_path_buf(),
            start: Timestamp::At(1000),
            step: 10,
            data_sources: vec![DataSourceSpec {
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
        ResolvedTime {
            at,
            elapsed,
            steps_elapsed: elapsed / step,
            step_offset: elapsed % step,
        }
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
        crate::create(&minimal_spec(&path)).unwrap();
        let st = RrdState::open(&path).unwrap();
        let _ = std::fs::remove_dir_all(&dir);
        st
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

    // --- plan_update: single DS, single RRA, pdp_cnt=1 ---

    #[test]
    fn plan_update_single_step_writes_one_cdp_and_advances_row() {
        let st = minimal_state();
        let res = resolved(1010, 10, 10); // 1 step elapsed
        let plan = plan_update(&st, &res, &[UpdateValue::Value(42.0)]).unwrap();
        assert_eq!(plan.last_up, 1010);
        assert_eq!(plan.rra_ptrs, vec![1]);
        assert_eq!(plan.ring_writes.len(), 1);
        assert_eq!(plan.ring_writes[0].rra_idx, 0);
        assert_eq!(plan.ring_writes[0].row, 1, "cur_row advances before write");
        assert_eq!(plan.ring_writes[0].ds_idx, 0);
        assert_eq!(plan.ring_writes[0].value, 42.0);
        // pdp_prep updated
        assert_eq!(plan.pdp_preps[0].last_ds, "42");
        assert_eq!(plan.pdp_preps[0].scratch[1], 42.0);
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
        assert!(plan.ring_writes.is_empty());
        // pdp_prep still updated with the new value
        assert_eq!(plan.pdp_preps[0].scratch[1], 42.0);
    }

    #[test]
    fn plan_update_unknown_value_writes_nan_cdp() {
        let st = minimal_state();
        let res = resolved(1010, 10, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Unknown]).unwrap();
        assert_eq!(plan.ring_writes.len(), 1);
        assert!(plan.ring_writes[0].value.is_nan());
        assert_eq!(plan.pdp_preps[0].last_ds, "U");
        assert!(plan.pdp_preps[0].scratch[1].is_nan());
        assert_eq!(plan.pdp_preps[0].scratch[0], 10.0);
    }

    // --- plan_update: multi-step (time jump) ---

    #[test]
    fn plan_update_time_jump_pushes_multiple_steps() {
        let st = minimal_state();
        // elapsed = 35, step = 10 → 3 steps, pdp_cnt = 1 → 3 CDPs written
        let res = resolved(1035, 35, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(7.0)]).unwrap();
        assert_eq!(plan.ring_writes.len(), 3);
        assert_eq!(plan.rra_ptrs, vec![3]);
        for (k, w) in plan.ring_writes.iter().enumerate() {
            assert_eq!(w.row, (k + 1) as u64, "row advances before each write");
            assert_eq!(w.value, 7.0);
        }
    }

    #[test]
    fn plan_update_ring_wraps_around() {
        let dir = test_dir("wrap");
        let path = dir.join("w.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].rows = 3; // small ring
        crate::create(&spec).unwrap();
        let st = RrdState::open(&path).unwrap();
        // elapsed = 50, step = 10 → 5 steps, pdp_cnt = 1, rows = 3 → wraps
        let res = resolved(1050, 50, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(1.0)]).unwrap();
        assert_eq!(plan.ring_writes.len(), 5);
        let rows: Vec<u64> = plan.ring_writes.iter().map(|w| w.row).collect();
        // cur_row starts at 0, advances before each write: 1,2,0,1,2
        assert_eq!(rows, vec![1, 2, 0, 1, 2]);
        assert_eq!(plan.rra_ptrs, vec![2]); // (0 + 5) % 3 = 2
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- plan_update: pdp_cnt > 1 (accumulation across steps) ---

    #[test]
    fn plan_update_pdp_cnt_3_accumulates_before_consolidating() {
        let dir = test_dir("pdp3");
        let path = dir.join("p3.rrd");
        let mut spec = minimal_spec(&path);
        spec.archives[0].pdp_per_cdp = 3;
        crate::create(&spec).unwrap();
        let st = RrdState::open(&path).unwrap();

        // 2 steps: no consolidation yet
        let res = resolved(1020, 20, 10);
        let plan = plan_update(&st, &res, &[UpdateValue::Value(10.0)]).unwrap();
        assert!(plan.ring_writes.is_empty());
        assert_eq!(plan.rra_ptrs, vec![0]);
        assert_eq!(plan.cdp_preps[0].scratch[CDP_PDP_CNT], 2.0);
        assert_eq!(plan.cdp_preps[0].scratch[CDP_VAL], 20.0);

        // 1 more step (total 3): consolidation fires
        let res2 = resolved(1030, 30, 10);
        let plan2 = plan_update(&st, &res2, &[UpdateValue::Value(20.0)]).unwrap();
        // 3 steps with pdp_cnt=3 → 1 CDP = (20+20+20)/3 = 20 at row 1
        assert_eq!(plan2.ring_writes.len(), 1);
        assert_eq!(plan2.ring_writes[0].row, 1);
        assert_eq!(plan2.ring_writes[0].value, 20.0);
        assert_eq!(plan2.rra_ptrs, vec![1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- plan_update: multi-DS, multi-RRA ---

    #[test]
    fn plan_update_multi_ds_multi_rra() {
        let dir = test_dir("multi");
        let path = dir.join("m.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources.push(DataSourceSpec {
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
        crate::create(&spec).unwrap();
        let st = RrdState::open(&path).unwrap();

        // 2 steps elapsed, RRA[1] has pdp_cnt=2 → 1 consolidation per DS
        let res = resolved(1020, 20, 10);
        let plan = plan_update(
            &st,
            &res,
            &[UpdateValue::Value(10.0), UpdateValue::Value(99.0)],
        )
        .unwrap();

        // RRA 0 (pdp_cnt=1): 2 CDPs per DS at rows 1,2
        // RRA 1 (pdp_cnt=2): 1 CDP per DS at row 1
        let rra0: Vec<&RingWrite> = plan.ring_writes.iter().filter(|w| w.rra_idx == 0).collect();
        let rra1: Vec<&RingWrite> = plan.ring_writes.iter().filter(|w| w.rra_idx == 1).collect();
        assert_eq!(rra0.len(), 4); // 2 steps × 2 DS
        assert_eq!(rra1.len(), 2); // 1 consolidation × 2 DS
        assert_eq!(plan.rra_ptrs, vec![2, 1]);
        // RRA 1 MAX of (10,10) = 10 for DS 0, MAX of (99,99) = 99 for DS 1
        let rra1_ds0 = rra1.iter().find(|w| w.ds_idx == 0).unwrap();
        let rra1_ds1 = rra1.iter().find(|w| w.ds_idx == 1).unwrap();
        assert_eq!(rra1_ds0.value, 10.0);
        assert_eq!(rra1_ds1.value, 99.0);
        assert_eq!(rra1_ds0.row, 1);
        assert_eq!(rra1_ds1.row, 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- apply_plan_to_bytes: patch correctness ---

    #[test]
    fn apply_plan_patches_all_sections() {
        let dir = test_dir("patch");
        let path = dir.join("p.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let state = RrdState::from_bytes(&bytes).unwrap();
        let res = resolved(1010, 10, 10);
        let plan = plan_update(&state, &res, &[UpdateValue::Value(42.0)]).unwrap();
        apply_plan_to_bytes(&mut bytes, &state, &plan).unwrap();

        // Re-parse the patched bytes: must be a valid file with updated state.
        let st2 = RrdState::from_bytes(&bytes).unwrap();
        assert_eq!(st2.last_up, 1010);
        assert_eq!(st2.pdp_preps[0].last_ds, "42");
        assert_eq!(st2.pdp_preps[0].scratch[1], 42.0);
        assert_eq!(st2.rra_ptrs, vec![1]);

        // Check the ring write: data_off + row 1 * ds_cnt * 8 (cur_row advanced to 1)
        let off = st2.layout.data_off + 8;
        let v = f64::from_le_bytes(bytes[off..off + 8].try_into().unwrap());
        assert_eq!(v, 42.0);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn apply_plan_patches_every_ds_pdp_prep_with_multi_ds() {
        // Guards `i * PdpPrep::ENCODED_LEN` against `i / PdpPrep::ENCODED_LEN`:
        // with 2 DS, i=1 must write at pdp_prep_off + ENCODED_LEN, not at
        // pdp_prep_off + 0.
        let dir = test_dir("patch_multi");
        let path = dir.join("m.rrd");
        let mut spec = minimal_spec(&path);
        spec.data_sources.push(DataSourceSpec {
            name: "w".into(),
            ds_type: DsType::Gauge,
            heartbeat: 600,
            min: None,
            max: None,
        });
        crate::create(&spec).unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        let state = RrdState::from_bytes(&bytes).unwrap();
        let res = resolved(1010, 10, 10);
        let plan = plan_update(
            &state,
            &res,
            &[UpdateValue::Value(11.0), UpdateValue::Value(22.0)],
        )
        .unwrap();
        apply_plan_to_bytes(&mut bytes, &state, &plan).unwrap();

        let st2 = RrdState::from_bytes(&bytes).unwrap();
        assert_eq!(st2.pdp_preps[0].last_ds, "11");
        assert_eq!(st2.pdp_preps[0].scratch[1], 11.0);
        assert_eq!(st2.pdp_preps[1].last_ds, "22");
        assert_eq!(
            st2.pdp_preps[1].scratch[1], 22.0,
            "DS 1 pdp_prep must be patched"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- update: end-to-end on a real file ---

    #[test]
    fn update_end_to_end_single_value() {
        let dir = test_dir("e2e");
        let path = dir.join("e.rrd");
        crate::create(&minimal_spec(&path)).unwrap();

        update(&path, Timestamp::At(1010), &[UpdateValue::Value(42.0)]).unwrap();

        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1010);
        assert_eq!(st.pdp_preps[0].last_ds, "42");
        assert_eq!(st.pdp_preps[0].scratch[1], 42.0);
        assert_eq!(st.rra_ptrs, vec![1]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_end_to_end_sequence_of_updates() {
        let dir = test_dir("seq");
        let path = dir.join("s.rrd");
        crate::create(&minimal_spec(&path)).unwrap();

        update(&path, Timestamp::At(1010), &[UpdateValue::Value(10.0)]).unwrap();
        update(&path, Timestamp::At(1020), &[UpdateValue::Value(20.0)]).unwrap();
        update(&path, Timestamp::At(1030), &[UpdateValue::Unknown]).unwrap();

        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1030);
        assert_eq!(st.pdp_preps[0].last_ds, "U");
        assert!(st.pdp_preps[0].scratch[1].is_nan());
        assert_eq!(st.rra_ptrs, vec![3]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_rejects_timestamp_not_after_last_up() {
        let dir = test_dir("badts");
        let path = dir.join("b.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
        // last_up = 1000, try 1000 (equal) and 999 (before)
        let err = update(&path, Timestamp::At(1000), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
        let err = update(&path, Timestamp::At(999), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::InvalidTimestamp(_)), "got {err:?}");
        // File must be unchanged
        let st = RrdState::open(&path).unwrap();
        assert_eq!(st.last_up, 1000);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_rejects_wrong_value_count() {
        let dir = test_dir("badcount");
        let path = dir.join("c.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
        let err = update(&path, Timestamp::At(1010), &[]).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_missing_file_is_io_error() {
        let dir = test_dir("missing");
        let path = dir.join("nope.rrd");
        let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_corrupt_file_is_corrupt_error() {
        let dir = test_dir("corrupt");
        let path = dir.join("bad.rrd");
        std::fs::write(&path, b"not an rrd file").unwrap();
        let err = update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap_err();
        assert!(matches!(err, Error::CorruptFile(_)), "got {err:?}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_leaves_no_temp_file_on_success() {
        let dir = test_dir("notmp");
        let path = dir.join("n.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
        update(&path, Timestamp::At(1010), &[UpdateValue::Value(1.0)]).unwrap();
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "only the .rrd file must remain");
        assert_eq!(entries[0].as_ref().unwrap().file_name(), "n.rrd");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn update_with_time_jump_writes_unknown_intermediate_cdps() {
        let dir = test_dir("jump");
        let path = dir.join("j.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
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
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- poke helpers ---

    #[test]
    fn poke_ulong_and_time_t_round_trip() {
        let mut buf = vec![0u8; 64];
        poke_ulong(&mut buf, 0, 42).unwrap();
        assert_eq!(&buf[0..ULONG_SIZE], &42u64.to_le_bytes()[..ULONG_SIZE]);
        poke_time_t(&mut buf, 32, -1).unwrap();
        let back = format::encode_time_t(-1, format::TIME_T_SIZE).unwrap();
        assert_eq!(&buf[32..32 + format::TIME_T_SIZE], &back[..]);
    }

    #[test]
    fn poke_f64_writes_little_endian() {
        let mut buf = vec![0u8; 8];
        poke_f64(&mut buf, 0, 3.5);
        assert_eq!(&buf[..], &3.5f64.to_le_bytes());
    }

    // 32-bit only: on 64-bit, u64::MAX fits in a native ulong, so the error
    // path of poke_ulong is unreachable. Covered by the i686 proxy run (ADR-013).
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn poke_ulong_rejects_values_above_native_range_on_32_bit() {
        let mut buf = vec![0u8; 8];
        let err = poke_ulong(&mut buf, 0, u64::MAX).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    // 32-bit only: same reasoning for poke_time_t.
    #[cfg(target_pointer_width = "32")]
    #[test]
    fn poke_time_t_rejects_values_above_native_range_on_32_bit() {
        let mut buf = vec![0u8; 8];
        let err = poke_time_t(&mut buf, 0, i64::MAX).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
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
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    #[test]
    fn write_bytes_atomic_rejects_path_without_file_name() {
        // "/" has no file_name → InvalidSpec, no temp file created.
        let err = write_bytes_atomic(Path::new("/"), b"x").unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }

    #[test]
    fn write_bytes_atomic_cleans_up_temp_file_on_rename_failure() {
        // Target is an existing directory: rename fails, temp must be removed.
        let dir = test_dir("atomic_rename_fail");
        let target = dir.join("occupied");
        std::fs::create_dir(&target).unwrap();
        let err = write_bytes_atomic(&target, b"data").unwrap_err();
        assert!(matches!(err, Error::Io(_)), "got {err:?}");
        // Only the directory remains: no temp file leak.
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "no temp file must remain");
        assert_eq!(entries[0].as_ref().unwrap().file_name(), "occupied");
        let _ = std::fs::remove_dir_all(&dir);
    }

    // --- P46: fault injection at each phase of the atomic write ---

    /// Test sink wrapping a real temp file, able to fail at the write or
    /// sync phase on demand.
    struct InjectSink {
        file: std::fs::File,
        fail_write: bool,
        fail_sync: bool,
    }

    impl Write for InjectSink {
        fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
            if self.fail_write {
                // EIO: simulated disk error during write.
                return Err(std::io::Error::from_raw_os_error(5));
            }
            self.file.write(data)
        }
        fn flush(&mut self) -> std::io::Result<()> {
            self.file.flush()
        }
    }

    impl SyncWrite for InjectSink {
        fn sync_all(&mut self) -> std::io::Result<()> {
            if self.fail_sync {
                // EIO: simulated disk error during fsync.
                return Err(std::io::Error::from_raw_os_error(5));
            }
            self.file.sync_all()
        }
    }

    /// Opens a real temp file (so cleanup of a real temp is exercised),
    /// then wraps it in an [`InjectSink`] with the requested failure flags.
    fn open_real_then_inject(
        fail_write: bool,
        fail_sync: bool,
    ) -> impl FnOnce(&Path) -> std::io::Result<InjectSink> {
        move |tmp| {
            let file = std::fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(tmp)?;
            Ok(InjectSink {
                file,
                fail_write,
                fail_sync,
            })
        }
    }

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
        crate::create(&minimal_spec(&path)).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err = write_bytes_atomic_with::<std::fs::File, _>(&path, b"new content", |_tmp| {
            // EACCES: simulated permission error when creating the temp file.
            Err(std::io::Error::from_raw_os_error(13))
        })
        .unwrap_err();
        assert_write_failure_invariants(&dir, &path, &before, err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_failure_at_write_phase_leaves_file_untouched() {
        let dir = test_dir("p46_fail_write");
        let path = dir.join("x.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err =
            write_bytes_atomic_with(&path, b"new content", open_real_then_inject(true, false))
                .unwrap_err();
        assert_write_failure_invariants(&dir, &path, &before, err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_failure_at_sync_phase_leaves_file_untouched() {
        let dir = test_dir("p46_fail_sync");
        let path = dir.join("x.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
        let before = std::fs::read(&path).unwrap();

        let err =
            write_bytes_atomic_with(&path, b"new content", open_real_then_inject(false, true))
                .unwrap_err();
        assert_write_failure_invariants(&dir, &path, &before, err);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_through_injected_sink_without_failure_replaces_file() {
        // Covers the success path of write_bytes_atomic_with (and the
        // non-failing arms of InjectSink): the rename must happen.
        let dir = test_dir("p46_inject_ok");
        let path = dir.join("x.rrd");
        crate::create(&minimal_spec(&path)).unwrap();

        write_bytes_atomic_with(&path, b"replacement", open_real_then_inject(false, false))
            .unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), b"replacement");
        let entries: Vec<_> = std::fs::read_dir(&dir).unwrap().collect();
        assert_eq!(entries.len(), 1, "no temp file must remain");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn failed_atomic_write_then_real_update_recovers() {
        // P46 recovery: after an injected failure the file is still valid
        // and a subsequent real `update` applies on top of the old state.
        let dir = test_dir("p46_recover");
        let path = dir.join("x.rrd");
        crate::create(&minimal_spec(&path)).unwrap();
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
        assert_eq!(st.pdp_preps[0].scratch[1], 7.0);
        assert_eq!(st.rra_ptrs, vec![2], "row 1 kept 42, row 2 gets 7");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn temp_path_for_builds_hidden_unique_name_in_same_dir() {
        let p1 = temp_path_for(Path::new("/some/dir/x.rrd")).unwrap();
        let p2 = temp_path_for(Path::new("/some/dir/x.rrd")).unwrap();
        assert_eq!(p1.parent().unwrap(), Path::new("/some/dir"));
        let name = p1.file_name().unwrap().to_str().unwrap();
        assert!(
            name.starts_with(".x.rrd.rrrdb-tmp-"),
            "unexpected temp name: {name}"
        );
        assert_ne!(p1, p2, "temp names must be unique per call");
    }

    #[test]
    fn temp_path_for_rejects_path_without_file_name() {
        let err = temp_path_for(Path::new("/")).unwrap_err();
        assert!(matches!(err, Error::InvalidSpec(_)), "got {err:?}");
    }
}
