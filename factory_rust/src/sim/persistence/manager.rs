// Persistence manager (F08 §5 / convergence plan 12): the Rust-side owner of
// the snapshot/journal lifecycle for one world — `<world>/factuanti.db`
// (the SQLite snapshot home: current + single backup) and
// `<world>/factuanti_journal.log` (the append-only WAL). The legacy
// `factuanti_sim.dat`/`.bak` file pair migrates into the database once
// (recovery), then the files are retired by rename.
//
// Responsibilities (guide 11a F08 §5 steps 2–12, Rust side):
// - startup recovery: read the durable file images, run the §6.1 decision
//   engine, execute the Rust-side actions (tail truncation, compaction
//   completion, fresh anchor) and hand the caller the state to restore;
// - batch journaling: append the prepared/committed records under the caps
//   (16 MiB journal, 8 MiB prepared+commit pair);
// - snapshots: atomic replacement with the single validated backup (32 MiB
//   cap);
// - checkpoint/compaction: at the 8 MiB journal trigger or the 60 s deadline,
//   write a new snapshot and a compacted journal with a fresh anchor bound to
//   it, resetting the deadline only after the journal replacement is durable;
// - retention: total Factuanti persistence ≤ 80 MiB; a cap excess stops
//   mutation read-only rather than truncating state;
// - read-only recovery mode: every mutator refuses explicitly while the world
//   is quarantined.
//
// The C++ adapter owns the native engine stores (grouped per-database durable
// saves, readback verification) and the stock-packet publication; this manager
// owns the Rust save format only and never claims a native mutation succeeded.

use rusqlite::Connection;

use super::journal::{CommitPayload, JournalAnchor, PreparedPayload};
use super::journal_file::{
    build_compacted_journal, scan_journal, write_journal_atomic, JournalWriter, COMMIT_RECORD_LEN,
};
use super::manifest::DurableHashManifest;
use super::native_store::StoreImageList;
use super::recovery::{
    plan_recovery, poststate_manifest, LoadedSnapshot, PreparedResolution, QuarantineReason,
    RecoveryInput, RecoveryPlan, WorldOrigin,
};
use super::rust_delta::RustDelta;
use super::snapshot_db;
use super::snapshot_file::{build_snapshot_record, SnapshotContext};
use super::snapshot_payload::{SectionData, SnapshotPayload};
use super::{sha256, PersistenceError, RECORD_HEADER_LEN, RECORD_TRAILER_LEN, SHA256_LEN};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Steady-state Factuanti persistence cap (§4.1): 32 MiB snapshot + 32 MiB
/// backup + 16 MiB journal = 80 MiB, excluding native engine saves.
pub const RETENTION_CAP: u64 = 80 * 1024 * 1024;

/// The checkpoint deadline (§4.1/§5 step 7): 60 s between durable checkpoints,
/// measured from the last durable completed checkpoint (initially world
/// recovery/creation completion). Milestone/admin/shutdown events do not reset
/// it; only a durable journal replacement does.
pub const CHECKPOINT_INTERVAL: Duration = Duration::from_secs(60);

/// The legacy physical file names inside the world directory (§4.1): the
/// migration source of the SQLite snapshot home (`snapshot_db::DB_FILE`),
/// kept for the one-time file → database migration and the `.retired` names.
pub const SNAPSHOT_FILE: &str = "factuanti_sim.dat";
pub const BACKUP_FILE: &str = "factuanti_sim.dat.bak";
/// The append-only journal file (§4.1): the WAL stays a file (plan §3.2).
pub const JOURNAL_FILE: &str = "factuanti_journal.log";

/// The final recovery outcome handed to the caller (FFI/adapter).
#[derive(Debug, Clone)]
pub enum RecoveryStatus {
    /// Proven legitimate new world: fresh Rust-owned state, journal anchored.
    Fresh,
    /// Load the committed state: the caller restores `snapshot` (when Some)
    /// and replays `deltas` into the simulation; native stores are loaded by
    /// the engine (native-wins for their data classes).
    Loaded {
        snapshot: Option<LoadedSnapshot>,
        deltas: Vec<RustDelta>,
        next_intent_id: u64,
        committed_through_batch: u64,
    },
    /// The single unresolved prepared batch must be completed: for
    /// `RollForward`, the caller writes the listed native postimages (grouped
    /// per-database durable saves + readback verification) and then calls
    /// `finish_prepared`; `CommitOnly` needs no native write.
    /// `verification_stores` lists every touched store with its recorded
    /// postimage hash: the adapter verifies each live store before the sole
    /// commit append (§6.1).
    ///
    /// State contract: `recover` has already adopted the validated baseline
    /// (snapshot/batch high-waters, manifest) into the manager, but the
    /// journal writer stays uninstalled until `finish_prepared` — prepare
    /// and commit refuse while the resolution is pending (at most one
    /// unresolved prepared batch, §4.2). Once `finish_prepared` returns Ok,
    /// the SAME manager keeps journaling: the next allocated batch id is
    /// above the completed batch and `current_snapshot_id()` is the
    /// anchor-bound base (§4.3).
    Prepared {
        journal_valid_bytes: u64,
        resolution: PreparedResolution,
        verification_stores: Vec<super::native_store::StoreImage>,
    },
    /// The world is quarantined read-only: mutations are refused, native data
    /// stays intact for inspection/repair.
    Quarantined { reason: QuarantineReason },
}

/// The result of one `recover` call.
#[derive(Debug, Clone)]
pub struct RecoveryOutcome {
    pub status: RecoveryStatus,
    pub read_only: bool,
}

/// The Rust-side persistence manager for one world (§4.1).
/// Test-only fault-injection points (WP3 increment 2.1 crash-point suite).
/// The manager's `fault` field is `None` in production (the setter is
/// `#[cfg(test)]`), so these never fire outside the test harness; they let a
/// test drive an operation's failure path (e.g. a failed commit append) and
/// assert the engine leaves no in-memory mutation behind for recovery.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FaultPoint {
    /// The commit append fails: `commit_batch` errors out before advancing
    /// any in-memory state, leaving the prepared record unresolved so
    /// recovery rolls it forward (§6.1 "no in-memory mutation after an
    /// append failure").
    CommitAppendFails,
    /// The checkpoint/compaction fails: `maybe_checkpoint` errors out before
    /// the snapshot write / journal replacement, so the previous snapshot
    /// stays the recovered baseline and no state advances.
    CheckpointFails,
}

pub struct PersistenceManager {
    world_dir: PathBuf,
    /// The SQLite snapshot home (`<world>/factuanti.db`).
    db_path: PathBuf,
    /// The legacy snapshot files: the one-time migration source (recovery
    /// retires them by rename). Not read in the steady state.
    snapshot_path: PathBuf,
    backup_path: PathBuf,
    journal_path: PathBuf,
    /// The open snapshot database (None until recovery finds it; the first
    /// snapshot write creates it on a fresh world).
    db: Option<Connection>,
    read_only: bool,
    quarantine_reason: Option<QuarantineReason>,
    /// The latest allocated snapshot ID (monotonic; 0 when none exists — the
    /// next allocation is this value + 1).
    next_snapshot_id: u64,
    /// The next batch ID to allocate (monotonic u64, Rust-owned).
    next_batch_id: u64,
    /// The last durable completed checkpoint (the 60 s deadline origin).
    last_checkpoint: Instant,
    checkpoint_interval: Duration,
    /// The retention cap (§4.1); a field so tests can collapse it — same
    /// seam as `checkpoint_interval`.
    retention_cap: u64,
    /// The append-only journal writer (created during recovery; required for
    /// every batch operation afterwards).
    journal: Option<JournalWriter>,
    /// The committed-through batch ID and durable high-water of the loaded
    /// state (advanced by commits and checkpoints).
    committed_through_batch: u64,
    next_intent_id: u64,
    /// The current native baseline manifest (§4.5): adopted from the loaded
    /// snapshot, advanced to the poststate manifest at every commit.
    manifest: DurableHashManifest,
    /// Test-only fault injection (WP3 2.1); always `None` in production.
    fault: Option<FaultPoint>,
}

impl PersistenceManager {
    /// A manager for the world at `world_dir` (not yet recovered).
    pub fn new(world_dir: impl Into<PathBuf>) -> Self {
        let world_dir = world_dir.into();
        Self {
            db_path: snapshot_db::db_path(&world_dir),
            snapshot_path: world_dir.join(SNAPSHOT_FILE),
            backup_path: world_dir.join(BACKUP_FILE),
            journal_path: world_dir.join(JOURNAL_FILE),
            world_dir,
            db: None,
            read_only: false,
            quarantine_reason: None,
            next_snapshot_id: 0,
            next_batch_id: 1,
            last_checkpoint: Instant::now(),
            checkpoint_interval: CHECKPOINT_INTERVAL,
            retention_cap: RETENTION_CAP,
            journal: None,
            committed_through_batch: 0,
            next_intent_id: 0,
            manifest: DurableHashManifest::new(),
            fault: None,
        }
    }

    // === Accessors ===========================================================

    pub fn world_dir(&self) -> &Path {
        &self.world_dir
    }

    pub fn snapshot_path(&self) -> &Path {
        &self.snapshot_path
    }

    pub fn journal_path(&self) -> &Path {
        &self.journal_path
    }

    /// Whether the world is in read-only recovery mode (§5 step 9).
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// The quarantine reason while read-only (None otherwise).
    pub fn quarantine_reason(&self) -> Option<&QuarantineReason> {
        self.quarantine_reason.as_ref()
    }

    /// The current durable high-water `next_intent_id` (§6.4).
    pub fn next_intent_id(&self) -> u64 {
        self.next_intent_id
    }

    /// The committed-through batch ID of the loaded state.
    pub fn committed_through_batch(&self) -> u64 {
        self.committed_through_batch
    }

    /// The current native baseline manifest (§4.5).
    pub fn current_manifest(&self) -> &DurableHashManifest {
        &self.manifest
    }

    /// Adopt a new baseline manifest (the poststate manifest after a commit).
    pub fn set_manifest(&mut self, manifest: DurableHashManifest) {
        self.manifest = manifest;
    }

    /// The ID of the current (latest written) snapshot; 0 when none exists.
    /// This is the base_snapshot_id every new prepared record must repeat
    /// (§4.3: base, delta and anchor must agree).
    pub fn current_snapshot_id(&self) -> u64 {
        self.next_snapshot_id
    }

    /// Allocate the next monotonic batch ID (§4.6).
    pub fn allocate_batch_id(&mut self) -> u64 {
        let id = self.next_batch_id;
        self.next_batch_id = self.next_batch_id.saturating_add(1);
        id
    }

    /// Total Factuanti persistence bytes (snapshot database + journal),
    /// excluding native engine saves (§4.1 retention accounting). The
    /// database file holds the current snapshot AND its single backup, so
    /// the retired legacy files no longer count.
    pub fn retention_bytes(&self) -> u64 {
        snapshot_db::db_size(&self.db_path) + file_len(&self.journal_path)
    }

    // === Recovery (§5 step 8) =================================================

    /// Run startup recovery: read the durable file images, execute the §6.1
    /// decision engine (including the Rust-side actions: tail truncation,
    /// compaction completion, fresh anchor), and return the outcome. Call this
    /// before any new mutation. The `probe` supplies the live canonical bytes
    /// of each native store (the adapter reads them from the engine).
    pub fn recover(
        &mut self,
        world_origin: WorldOrigin,
        probe: super::StoreProbe,
    ) -> Result<RecoveryOutcome, PersistenceError> {
        // Storage convergence (plan 12): the snapshot home is the SQLite
        // database. The legacy file pair migrates once (records inserted
        // as-is — the §6.1 ladder owns validity), then the files are retired
        // by rename. A crash left a schema-only database re-migrates
        // (idempotent).
        if !snapshot_db::is_migrated(&self.db_path)?
            && (self.snapshot_path.exists() || self.backup_path.exists())
        {
            if let snapshot_db::MigrationOutcome::Migrated { .. } = snapshot_db::migrate_from_files(
                &self.db_path,
                &self.snapshot_path,
                &self.backup_path,
            )? {
                eprintln!(
                    "Factuanti: persistence: migrated the snapshot files to {} \
                     (legacy files retired as .retired)",
                    self.db_path.display()
                );
            }
        }
        // Recovery reads never CREATE the database: a fresh or quarantined
        // world leaves no Factuanti file behind until the first snapshot
        // write (the §6.1 ladder is unchanged: absent images = None).
        if self.db_path.exists() {
            self.db = Some(snapshot_db::open(&self.db_path)?);
        }
        let primary = match &self.db {
            Some(conn) => snapshot_db::load_current(conn)?,
            None => None,
        };
        let backup = match &self.db {
            Some(conn) => snapshot_db::load_backup(conn)?,
            None => None,
        };
        let mut journal = read_optional_file(&self.journal_path)?;

        // The truncation/resolve loop: Rust-side actions re-run the engine
        // until the plan is stable. Bounded to avoid an infinite loop on a
        // pathological file state (quarantine is the fallback).
        let mut iterations = 0u32;
        loop {
            iterations += 1;
            if iterations > 8 {
                self.enter_read_only(QuarantineReason::JournalDamaged);
                return Ok(RecoveryOutcome {
                    status: RecoveryStatus::Quarantined {
                        reason: QuarantineReason::JournalDamaged,
                    },
                    read_only: true,
                });
            }
            let input = RecoveryInput {
                snapshot_primary: primary.as_deref(),
                snapshot_backup: backup.as_deref(),
                journal: journal.as_deref(),
                world_origin,
                probe,
            };
            match plan_recovery(&input) {
                RecoveryPlan::FreshStart => {
                    self.initialize_fresh()?;
                    return Ok(RecoveryOutcome {
                        status: RecoveryStatus::Fresh,
                        read_only: false,
                    });
                }
                RecoveryPlan::LoadCommitted {
                    snapshot,
                    deltas,
                    next_intent_id,
                } => {
                    self.adopt_loaded_state(&snapshot, next_intent_id)?;
                    return Ok(RecoveryOutcome {
                        status: RecoveryStatus::Loaded {
                            snapshot: Some(snapshot),
                            deltas,
                            next_intent_id,
                            committed_through_batch: self.committed_through_batch,
                        },
                        read_only: false,
                    });
                }
                RecoveryPlan::FinishCompaction {
                    snapshot,
                    next_intent_id,
                } => {
                    let committed = snapshot.committed_through_batch;
                    self.finish_compaction(&snapshot, next_intent_id)?;
                    return Ok(RecoveryOutcome {
                        status: RecoveryStatus::Loaded {
                            snapshot: Some(snapshot),
                            deltas: Vec::new(),
                            next_intent_id,
                            committed_through_batch: committed,
                        },
                        read_only: false,
                    });
                }
                RecoveryPlan::TruncateUnpreparedTail { valid_bytes } => {
                    // Execute the proven-unprepared tail removal (§4.2) and
                    // re-plan against the truncated journal.
                    let mut writer = JournalWriter::open_unchecked(&self.journal_path)?;
                    writer.truncate_invalid_tail(valid_bytes)?;
                    drop(writer);
                    // Re-read the journal for the next iteration.
                    journal = read_optional_file(&self.journal_path)?;
                    continue;
                }
                RecoveryPlan::ResolvePrepared {
                    journal_valid_bytes,
                    resolution,
                    verification_stores,
                } => {
                    // Hand the resolution to the caller: native postimages
                    // (RollForward) are applied + durably saved + verified by
                    // the adapter, then `finish_prepared` appends the sole
                    // committed record. Adopt the validated baseline first so
                    // the SAME manager can keep journaling afterwards; the
                    // engine proved the anchor binding and the prepared
                    // payload when it produced this plan, so the adoption
                    // re-derives the state from that validated image.
                    let bytes = journal.as_deref().ok_or(PersistenceError::BadHeader)?;
                    self.adopt_prepared_baseline(bytes)?;
                    self.journal = None;
                    return Ok(RecoveryOutcome {
                        status: RecoveryStatus::Prepared {
                            journal_valid_bytes,
                            resolution,
                            verification_stores,
                        },
                        read_only: false,
                    });
                }
                RecoveryPlan::Quarantine { reason } => {
                    self.enter_read_only(reason.clone());
                    return Ok(RecoveryOutcome {
                        status: RecoveryStatus::Quarantined { reason },
                        read_only: true,
                    });
                }
            }
        }
    }

    // === Prepared-batch completion (recovery) ================================

    /// Complete an unresolved prepared batch after the caller applied and
    /// durably saved its native postimages (RollForward) or verified them
    /// (CommitOnly): truncate any non-durable journal tail, then append the
    /// sole committed record for the batch (§6.1: `factory_batch_commit_locked`
    /// is the single commit/close path; no recovery-specific second append).
    ///
    /// Error policy: only a PROVEN invalid tail (the validating open refused
    /// it with ChecksumMismatch) may be truncated; any other open failure —
    /// a transient I/O error above all — propagates without touching the
    /// file, because truncating on an unproven tail could destroy a durable
    /// commit. The retention cap is pre-checked BEFORE the durable append,
    /// and the poststate manifest is verified against the resolution before
    /// anything is written: every failure returns before the append, never
    /// after it.
    pub fn finish_prepared(
        &mut self,
        journal_valid_bytes: u64,
        resolution: &PreparedResolution,
    ) -> Result<(), PersistenceError> {
        if self.read_only {
            return Err(PersistenceError::ReadOnly);
        }
        let spec = match resolution {
            PreparedResolution::RollForward { commit, .. } => commit,
            PreparedResolution::CommitOnly { commit } => commit,
        };
        // Reopen the journal: a validated open derives the unresolved
        // prepared state from disk (the crash happened in another process,
        // so this writer never appended the prepared record itself).
        let mut writer = match JournalWriter::open_append(&self.journal_path) {
            Ok(writer) => writer,
            Err(e) => {
                let mut writer = JournalWriter::open_unchecked(&self.journal_path)?;
                prepared_open_fallback(e, writer.journal_bytes(), journal_valid_bytes)?;
                writer.truncate_invalid_tail(journal_valid_bytes)?;
                writer
            }
        };
        // The prepared record's header carries the generation and the base
        // snapshot the commit must repeat.
        let bytes = fs::read(&self.journal_path).map_err(io_error)?;
        let scan = scan_journal(&bytes);
        let prepared = scan
            .prepared_for(spec.batch_id)
            .ok_or(PersistenceError::BadHeader)?;
        // Recompute the poststate manifest from the on-disk prepared payload
        // and cross-check it against the resolution BEFORE writing: a
        // mismatch means the file changed since the recovery scan — fail
        // closed. On success it becomes the new baseline manifest (§4.6).
        let payload = PreparedPayload::from_canonical_bytes(&prepared.payload)?;
        let images = StoreImageList::from_canonical_bytes(&payload.store_images)?;
        let poststate = poststate_manifest(&payload.manifest, &images)?;
        if poststate.manifest_hash()? != spec.poststate_manifest_hash {
            return Err(PersistenceError::ChecksumMismatch);
        }
        // Retention pre-check (§4.1): refuse BEFORE the durable append — a
        // post-append CapExceeded would report failure for a record already
        // fsynced, and the caller's in-memory rollback would diverge from
        // the journal recovery replays.
        self.precheck_retention(COMMIT_RECORD_LEN as u64)?;
        let delta_bytes = spec.rust_delta.canonical_bytes()?;
        let commit = CommitPayload {
            batch_id: spec.batch_id,
            prepared_record_sha256: spec.prepared_record_sha256,
            rust_delta_sha256: sha256(&delta_bytes),
            next_intent_id: spec.next_intent_id,
            poststate_manifest_hash: spec.poststate_manifest_hash,
        };
        writer.append_committed(
            &commit,
            prepared.header.generation,
            prepared.header.base_snapshot_id,
        )?;
        // The commit is durable: install the writer and resynchronize every
        // high-water so the SAME manager keeps journaling consistently (the
        // next batch id must stay above the completed batch).
        self.journal = Some(writer);
        self.committed_through_batch = self.committed_through_batch.max(commit.batch_id);
        self.next_intent_id = self.next_intent_id.max(commit.next_intent_id);
        self.next_batch_id = self.next_batch_id.max(commit.batch_id.saturating_add(1));
        self.manifest = poststate;
        Ok(())
    }

    // === Batch journaling (§5 steps 4–6) =====================================

    /// Append the prepared record of a batch (§5 step 4). Refuses while
    /// read-only or while another prepared record is unresolved. Returns the
    /// prepared record's trailer hash (referenced by the commit).
    pub fn prepare_batch(
        &mut self,
        batch_id: u64,
        generation: u64,
        next_intent_id: u64,
        base_snapshot_id: u64,
        payload: &PreparedPayload,
    ) -> Result<[u8; SHA256_LEN], PersistenceError> {
        if self.read_only {
            return Err(PersistenceError::ReadOnly);
        }
        // Encode once: the exact on-disk record size feeds the retention
        // pre-check, which must run BEFORE any durable append (§4.1) — a
        // post-append CapExceeded would report failure for a record already
        // fsynced (see precheck_retention).
        let body = payload.canonical_bytes()?;
        let record_len = (RECORD_HEADER_LEN + body.len() + RECORD_TRAILER_LEN) as u64;
        self.precheck_retention(record_len)?;
        let writer = self.journal_mut()?;
        writer.append_prepared_body(
            batch_id,
            generation,
            next_intent_id,
            base_snapshot_id,
            &body,
        )
    }

    /// Append the sole committed record of a batch (§5 step 6) — the only
    /// commit/close path after every native postimage is durable and read
    /// back. The caller never appends a second record for the batch.
    pub fn commit_batch(
        &mut self,
        commit: &CommitPayload,
        generation: u64,
        base_snapshot_id: u64,
    ) -> Result<(), PersistenceError> {
        if self.read_only {
            return Err(PersistenceError::ReadOnly);
        }
        // WP3 2.1 fault injection (test-only seam; `fault` is None in
        // production): simulate the commit append failing — the journal
        // write errors out and NO in-memory state advances, so the prepared
        // record stays unresolved for recovery to roll forward (§6.1 "no
        // in-memory mutation after an append failure").
        if self.fault == Some(FaultPoint::CommitAppendFails) {
            return Err(PersistenceError::Io(
                "fault injection: commit append failed".to_string(),
            ));
        }
        // The commit record has a fixed on-disk size (§4.6): pre-check the
        // retention cap BEFORE the durable append (see precheck_retention).
        self.precheck_retention(COMMIT_RECORD_LEN as u64)?;
        let writer = self.journal_mut()?;
        writer.append_committed(commit, generation, base_snapshot_id)?;
        self.committed_through_batch = self.committed_through_batch.max(commit.batch_id);
        self.next_intent_id = self.next_intent_id.max(commit.next_intent_id);
        Ok(())
    }

    // === Snapshots (§5 step 2) ===============================================

    /// Write a new snapshot transactionally into the database (validated
    /// current → single-backup slot rotation) under the 32 MiB cap. Returns
    /// the new snapshot ID and its record trailer hash (the anchor binding).
    pub fn save_snapshot(
        &mut self,
        sections: Vec<SectionData>,
        manifest: &DurableHashManifest,
        committed_through_batch: u64,
        next_intent_id: u64,
    ) -> Result<(u64, [u8; SHA256_LEN]), PersistenceError> {
        if self.read_only {
            return Err(PersistenceError::ReadOnly);
        }
        let snapshot_id = self.next_snapshot_id.saturating_add(1);
        let payload = SnapshotPayload {
            snapshot_id,
            manifest: manifest.clone(),
            sections,
        };
        let ctx = SnapshotContext {
            committed_through_batch,
            next_intent_id,
            base_snapshot_id: self.next_snapshot_id,
            previous_record_sha256: [0; SHA256_LEN],
        };
        let record = build_snapshot_record(&payload, &ctx)?;
        // The first snapshot write creates the database (a fresh world leaves
        // no Factuanti file behind until it first snapshots). The 32 MiB cap
        // is enforced by the writer before any replacement; a cap excess stops
        // mutation read-only (§5 step 9).
        if self.db.is_none() {
            self.db = Some(snapshot_db::open(&self.db_path)?);
        }
        let conn = self.db.as_mut().expect("database opened above");
        let record_sha256 = record[record.len() - SHA256_LEN..]
            .try_into()
            .map_err(|_| PersistenceError::Truncated)?;
        snapshot_db::write_snapshot(
            conn,
            &record,
            &snapshot_db::SnapshotMeta {
                snapshot_id,
                record_sha256,
                committed_through_batch,
                next_intent_id,
                base_snapshot_id: self.next_snapshot_id,
            },
        )?;
        self.next_snapshot_id = snapshot_id;
        self.check_retention()?;
        Ok((snapshot_id, record_sha256))
    }

    // === Checkpoint / compaction (§5 step 7) =================================

    /// Checkpoint when the 8 MiB journal trigger or the 60 s deadline is
    /// reached and no prepared record is unresolved: write the new snapshot,
    /// then atomically replace the journal with a compacted image whose first
    /// record is a fresh anchor bound to the new snapshot. The deadline resets
    /// only after the journal replacement is durable. Returns whether a
    /// checkpoint ran.
    pub fn maybe_checkpoint(
        &mut self,
        sections: Vec<SectionData>,
        manifest: &DurableHashManifest,
        now: Instant,
    ) -> Result<bool, PersistenceError> {
        if self.read_only {
            return Err(PersistenceError::ReadOnly);
        }
        // Evaluate the triggers without holding the journal borrow across
        // the mutable snapshot write.
        let (trigger, deadline_ok, unresolved) = {
            let Some(journal) = self.journal.as_ref() else {
                // Not recovered yet: nothing to checkpoint.
                return Ok(false);
            };
            (
                journal.needs_checkpoint(),
                now.duration_since(self.last_checkpoint) >= self.checkpoint_interval,
                journal.has_unresolved_prepared(),
            )
        };
        if (!trigger && !deadline_ok) || unresolved {
            return Ok(false);
        }
        // WP3 2.1 fault injection (test-only seam; `fault` is None in
        // production): simulate the checkpoint failing — the snapshot write /
        // journal replacement errors out and NO state advances, so the
        // previous snapshot stays the recovered baseline.
        if self.fault == Some(FaultPoint::CheckpointFails) {
            return Err(PersistenceError::Io(
                "fault injection: checkpoint failed".to_string(),
            ));
        }
        // 1. The new snapshot (durable before the journal replacement).
        let (snapshot_id, record_sha256) = self.save_snapshot(
            sections,
            manifest,
            self.committed_through_batch,
            self.next_intent_id,
        )?;
        // 2. The compacted journal: a fresh anchor bound to the new snapshot
        //    record hash + only the proven later records (normally none: the
        //    checkpoint runs between one commit and the next prepare).
        let anchor = JournalAnchor {
            snapshot_id,
            snapshot_record_sha256: record_sha256,
            committed_through_batch_id: self.committed_through_batch,
            next_intent_id: self.next_intent_id,
            native_manifest_hash: manifest.manifest_hash()?,
        };
        let retained = self.retained_records()?;
        let image = build_compacted_journal(&anchor, &retained)?;
        write_journal_atomic(&self.journal_path, &image)?;
        // 3. Reopen the writer on the compacted journal.
        self.journal = Some(JournalWriter::open_append(&self.journal_path)?);
        // 4. Reset the deadline only after the journal replacement is durable.
        self.last_checkpoint = now;
        self.check_retention()?;
        Ok(true)
    }

    // === Internals ===========================================================

    fn journal_mut(&mut self) -> Result<&mut JournalWriter, PersistenceError> {
        self.journal.as_mut().ok_or_else(|| {
            PersistenceError::Io("persistence journal not initialized (run recover first)".into())
        })
    }

    /// The records above the committed-through batch that a compaction retains
    /// (§5 step 7: "followed only by proven later valid records").
    fn retained_records(
        &self,
    ) -> Result<Vec<super::journal_file::JournalRecordRef>, PersistenceError> {
        let bytes = fs::read(&self.journal_path).map_err(io_error)?;
        let scan = scan_journal(&bytes);
        Ok(scan
            .records
            .iter()
            .filter(|r| r.header.batch_id > self.committed_through_batch)
            .cloned()
            .collect())
    }

    /// Enter read-only recovery mode (§5 step 9): every mutator refuses; the
    /// engine's native data stays intact for inspection/repair.
    fn enter_read_only(&mut self, reason: QuarantineReason) {
        self.read_only = true;
        self.quarantine_reason = Some(reason);
    }

    /// Fresh-world initialization (§6.1 last row): anchor a new journal chain
    /// bound to "no snapshot yet" (snapshot ID 0, zero record hash) and reset
    /// the durable high-waters. Absent native deposits stay `Uninitialized` —
    /// the manager never creates or initializes deposit metadata.
    fn initialize_fresh(&mut self) -> Result<(), PersistenceError> {
        let empty_manifest = DurableHashManifest::new();
        let anchor = JournalAnchor {
            snapshot_id: 0,
            snapshot_record_sha256: [0; SHA256_LEN],
            committed_through_batch_id: 0,
            next_intent_id: 0,
            native_manifest_hash: empty_manifest.manifest_hash()?,
        };
        let mut writer = JournalWriter::open_append(&self.journal_path)?;
        writer.write_anchor(&anchor)?;
        self.journal = Some(writer);
        self.next_snapshot_id = 0;
        self.next_batch_id = 1;
        self.committed_through_batch = 0;
        self.next_intent_id = 0;
        self.last_checkpoint = Instant::now();
        self.check_retention()
    }

    /// Adopt a loaded state: open the journal for appending (creating a fresh
    /// chain bound to the snapshot when the journal file is absent) and sync
    /// the manager's IDs.
    fn adopt_loaded_state(
        &mut self,
        snapshot: &LoadedSnapshot,
        next_intent_id: u64,
    ) -> Result<(), PersistenceError> {
        self.next_snapshot_id = snapshot.snapshot_id;
        self.committed_through_batch = snapshot.committed_through_batch;
        self.next_intent_id = next_intent_id;
        self.manifest = snapshot.manifest.clone();
        self.next_batch_id = snapshot.committed_through_batch.saturating_add(1);
        self.last_checkpoint = Instant::now();
        // Open (or continue) the journal chain.
        if file_len(&self.journal_path) == 0 {
            // No journal file content: anchor a fresh chain bound to the
            // loaded snapshot.
            let anchor = JournalAnchor {
                snapshot_id: snapshot.snapshot_id,
                snapshot_record_sha256: snapshot.record_sha256,
                committed_through_batch_id: snapshot.committed_through_batch,
                next_intent_id,
                native_manifest_hash: snapshot.manifest.manifest_hash()?,
            };
            let mut writer = JournalWriter::open_append(&self.journal_path)?;
            writer.write_anchor(&anchor)?;
            self.journal = Some(writer);
        } else {
            self.journal = Some(JournalWriter::open_append(&self.journal_path)?);
            // Keep the batch allocator above every committed record.
            let bytes = fs::read(&self.journal_path).map_err(io_error)?;
            let scan = scan_journal(&bytes);
            let highest = scan
                .records
                .iter()
                .map(|r| r.header.batch_id)
                .max()
                .unwrap_or(snapshot.committed_through_batch);
            self.next_batch_id = highest.saturating_add(1);
        }
        self.check_retention()
    }

    /// Adopt the validated baseline of an unresolved prepared batch (§6.1
    /// ResolvePrepared): sync the manager's high-waters from the journal
    /// image the recovery engine validated (anchor binding + decoded
    /// prepared payload). `next_batch_id` moves above every record on disk
    /// so the next prepare can never reuse a batch id the scanner would
    /// flag as a replay.
    ///
    /// The journal writer stays UNINSTALLED on purpose: while the resolution
    /// is pending, prepare/commit refuse (the at-most-one-unresolved-prepared
    /// invariant, §4.2) until `finish_prepared` truncates any non-durable
    /// tail, appends the sole commit and installs the writer.
    fn adopt_prepared_baseline(&mut self, journal_bytes: &[u8]) -> Result<(), PersistenceError> {
        let scan = scan_journal(journal_bytes);
        let anchor = scan.anchor.as_ref().ok_or(PersistenceError::BadHeader)?;
        let anchor_payload = JournalAnchor::from_canonical_bytes(&anchor.payload)?;
        let prepared = scan
            .unresolved_prepared()
            .ok_or(PersistenceError::BadHeader)?;
        let payload = PreparedPayload::from_canonical_bytes(&prepared.payload)?;
        self.next_snapshot_id = anchor_payload.snapshot_id;
        self.committed_through_batch = anchor_payload.committed_through_batch_id;
        self.next_intent_id = anchor_payload.next_intent_id;
        self.manifest = payload.manifest;
        let highest = scan
            .records
            .iter()
            .map(|r| r.header.batch_id)
            .max()
            .unwrap_or(anchor_payload.committed_through_batch_id);
        self.next_batch_id = highest.saturating_add(1);
        self.last_checkpoint = Instant::now();
        self.check_retention()
    }

    /// Finish a compaction-crash recovery (§6.1 anchor-mismatch row): install
    /// the new anchor bound to the primary snapshot and retain only the proven
    /// later records, atomically.
    fn finish_compaction(
        &mut self,
        snapshot: &LoadedSnapshot,
        next_intent_id: u64,
    ) -> Result<(), PersistenceError> {
        let anchor = JournalAnchor {
            snapshot_id: snapshot.snapshot_id,
            snapshot_record_sha256: snapshot.record_sha256,
            committed_through_batch_id: snapshot.committed_through_batch,
            next_intent_id,
            native_manifest_hash: snapshot.manifest.manifest_hash()?,
        };
        // The recovery plan proved every journal record covered by the
        // snapshot: nothing is retained across the re-anchor (a retained
        // record's re-chained hash would break its commit reference).
        let image = build_compacted_journal(&anchor, &[])?;
        write_journal_atomic(&self.journal_path, &image)?;
        self.journal = Some(JournalWriter::open_append(&self.journal_path)?);
        self.next_snapshot_id = snapshot.snapshot_id;
        self.committed_through_batch = snapshot.committed_through_batch;
        self.next_intent_id = next_intent_id;
        self.manifest = snapshot.manifest.clone();
        self.next_batch_id = snapshot.committed_through_batch.saturating_add(1);
        self.last_checkpoint = Instant::now();
        self.check_retention()
    }

    /// Test-only: collapse the checkpoint interval so the deadline trigger
    /// fires on the next `maybe_checkpoint` (deterministic deadline tests).
    #[cfg(test)]
    pub fn force_checkpoint_deadline_for_test(&mut self) {
        self.checkpoint_interval = Duration::ZERO;
    }

    /// Test-only fault injection (WP3 2.1 crash-point suite): arm a fault
    /// point so the next matching operation takes its failure path. The
    /// setter is `#[cfg(test)]`, so production builds can never arm it (the
    /// field stays `None`).
    #[cfg(test)]
    pub fn set_fault_for_test(&mut self, point: FaultPoint) {
        self.fault = Some(point);
    }

    /// Test-only: collapse the retention cap so cap-excess paths are
    /// reachable without writing 80 MiB (deterministic cap tests).
    #[cfg(test)]
    pub fn set_retention_cap_for_test(&mut self, cap: u64) {
        self.retention_cap = cap;
    }

    /// Pre-check the retention cap (§4.1) against an incoming record: a
    /// record that would push total persistence over the cap is refused
    /// BEFORE it is appended. Checking after the durable append would
    /// return CapExceeded for a record already fsynced — the caller would
    /// roll back in memory while recovery replays the batch from disk
    /// (memory/disk divergence). The current state stays writable: only
    /// the incoming record is refused.
    fn precheck_retention(&self, incoming_bytes: u64) -> Result<(), PersistenceError> {
        if self.retention_bytes().saturating_add(incoming_bytes) > self.retention_cap {
            return Err(PersistenceError::CapExceeded);
        }
        Ok(())
    }

    /// Enforce the 80 MiB retention cap (§4.1): a cap excess stops mutation
    /// read-only rather than truncating state.
    fn check_retention(&mut self) -> Result<(), PersistenceError> {
        if self.retention_bytes() > self.retention_cap {
            self.enter_read_only(QuarantineReason::CapExceeded);
            return Err(PersistenceError::CapExceeded);
        }
        Ok(())
    }
}

/// The prepared-completion open policy (§4.2): when the validating journal
/// open fails, ONLY a proven-invalid tail (ChecksumMismatch) with bytes
/// beyond the recovery plan's valid prefix may be truncated. Anything else
/// — a transient I/O error above all, or a file that no longer matches the
/// recovery scan — propagates: truncating on an unproven tail could destroy
/// a durable commit.
fn prepared_open_fallback(
    error: PersistenceError,
    journal_bytes: u64,
    journal_valid_bytes: u64,
) -> Result<(), PersistenceError> {
    match error {
        PersistenceError::ChecksumMismatch if journal_bytes > journal_valid_bytes => Ok(()),
        other => Err(other),
    }
}

/// Read a file as an owned image; `Ok(None)` when absent (other I/O errors
/// propagate — a readable-file failure is never silently treated as absence).
fn read_optional_file(path: &Path) -> Result<Option<Vec<u8>>, PersistenceError> {
    match fs::read(path) {
        Ok(bytes) => Ok(Some(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(io_error(e)),
    }
}

fn file_len(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

fn io_error(error: std::io::Error) -> PersistenceError {
    PersistenceError::Io(error.to_string())
}
#[cfg(test)]
mod tests {
    use super::super::journal::{CommitPayload, JournalAnchor, PreparedPayload};
    use super::super::journal_file::{scan_journal, JournalTail, ANCHOR_RECORD_LEN};
    use super::super::manifest::DurableHashManifest;
    use super::super::native_store::{canonical_store_hash, StoreImage, StoreImageList};
    use super::super::rust_delta::{section_version_for, DeltaSection, RustDelta};
    use super::super::snapshot_file::parse_snapshot_record;
    use super::super::snapshot_payload::SectionData;
    use super::*;
    use std::collections::HashMap;

    /// A unique temporary world directory per test, removed on drop.
    struct TempWorld(PathBuf);

    impl TempWorld {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "factuanti_f08_manager_{tag}_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp world");
            TempWorld(path)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempWorld {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A live native store probe over an in-memory map (interior mutability:
    /// the test "adapter" updates the store between recovery phases).
    type StoreMap = HashMap<(u32, Vec<u8>), Vec<u8>>;
    struct ProbeStores(std::cell::RefCell<StoreMap>);

    impl ProbeStores {
        fn probe(&self, class: u32, key: &[u8]) -> Option<Vec<u8>> {
            self.0.borrow().get(&(class, key.to_vec())).cloned()
        }

        fn set(&self, class: u32, key: &[u8], bytes: &[u8]) {
            self.0
                .borrow_mut()
                .insert((class, key.to_vec()), bytes.to_vec());
        }
    }

    fn sample_delta(base_snapshot: u64, base_batch: u64, next_intent: u64) -> Vec<u8> {
        RustDelta {
            base_snapshot_id: base_snapshot,
            base_batch_id: base_batch,
            next_intent_id: next_intent,
            sections: vec![DeltaSection {
                section_id: 5,
                version: section_version_for(5).unwrap(),
                bytes: vec![0x50, 0x02],
            }],
        }
        .canonical_bytes()
        .unwrap()
    }

    fn sample_prepared(delta: &[u8], images: &StoreImageList) -> PreparedPayload {
        PreparedPayload {
            operation_count: 1,
            store_count: images.images.len() as u32,
            manifest: DurableHashManifest::new(),
            rust_delta: delta.to_vec(),
            // The canonical encoding of the (empty) operation results — an
            // empty byte slice is not valid framing.
            operation_results: super::super::operation_results::OperationResults::default()
                .canonical_bytes()
                .unwrap(),
            store_images: images.canonical_bytes().unwrap(),
        }
    }

    #[test]
    fn fresh_world_anchors_the_journal() {
        let world = TempWorld::new("fresh");
        let mut manager = PersistenceManager::new(world.path());
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let outcome = manager
            .recover(WorldOrigin::ProvenNew, &|c, k| stores.probe(c, k))
            .unwrap();
        assert!(matches!(outcome.status, RecoveryStatus::Fresh));
        assert!(!manager.is_read_only());

        // The journal file exists and holds the zero-bound anchor.
        let bytes = fs::read(world.path().join(JOURNAL_FILE)).unwrap();
        let scan = scan_journal(&bytes);
        assert_eq!(scan.tail, JournalTail::Complete);
        let anchor = scan.anchor.unwrap();
        let payload = JournalAnchor::from_canonical_bytes(&anchor.payload).unwrap();
        assert_eq!(payload.snapshot_id, 0);
        assert_eq!(payload.committed_through_batch_id, 0);
        assert_eq!(payload.next_intent_id, 0);
        // Retention accounting starts at the anchor size: the database is
        // not created until the first snapshot write.
        assert_eq!(manager.retention_bytes(), bytes.len() as u64);
        assert!(!snapshot_db::db_path(world.path()).exists());
    }

    #[test]
    fn restart_restores_committed_state_without_duplication() {
        // The WP1 exit core: a batch commits, the process "restarts" (a fresh
        // manager over the same world), and recovery replays the committed
        // delta exactly once with the correct high-water.
        let world = TempWorld::new("restart");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        {
            let mut manager = PersistenceManager::new(world.path());
            manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
            // Production semantics on a fresh world: base_snapshot_id = 0
            // (current_snapshot_id), base_batch_id = 0 (committed-through).
            let delta = sample_delta(0, 0, 2);
            let payload = sample_prepared(&delta, &StoreImageList::default());
            let batch = manager.allocate_batch_id();
            let prepared_hash = manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
            let commit = CommitPayload {
                batch_id: batch,
                prepared_record_sha256: prepared_hash,
                rust_delta_sha256: sha256(&delta),
                next_intent_id: 2,
                poststate_manifest_hash: [0; SHA256_LEN],
            };
            manager.commit_batch(&commit, 1, 0).unwrap();
        }
        // Restart: a fresh manager over the same world directory.
        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Loaded {
                snapshot,
                deltas,
                next_intent_id,
                committed_through_batch,
            } => {
                // The zero-bound chain replays its single committed delta.
                assert_eq!(deltas.len(), 1);
                assert_eq!(next_intent_id, 2);
                assert_eq!(committed_through_batch, 0);
                assert_eq!(snapshot.unwrap().snapshot_id, 0);
            }
            other => panic!("expected Loaded, got {other:?}"),
        }
        // The manager continues the same journal chain.
        let batch = manager.allocate_batch_id();
        assert_eq!(batch, 2);
    }

    #[test]
    fn quarantined_legacy_world_rejects_every_mutator() {
        let world = TempWorld::new("legacy");
        // No Rust files: an existing world without snapshot/journal.
        let mut manager = PersistenceManager::new(world.path());
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let outcome = manager
            .recover(WorldOrigin::Existing, &|c, k| stores.probe(c, k))
            .unwrap();
        assert!(manager.is_read_only());
        match outcome.status {
            RecoveryStatus::Quarantined { reason } => {
                assert_eq!(reason, QuarantineReason::LegacyWorldNoRustState);
            }
            other => panic!("expected Quarantined, got {other:?}"),
        }
        // Every mutator refuses explicitly (§5 step 9).
        assert_eq!(
            manager.save_snapshot(Vec::new(), &DurableHashManifest::new(), 0, 0),
            Err(PersistenceError::ReadOnly)
        );
        assert_eq!(
            manager.prepare_batch(
                1,
                0,
                0,
                0,
                &sample_prepared(b"d", &StoreImageList::default())
            ),
            Err(PersistenceError::ReadOnly)
        );
        // No files were created or modified by the quarantined recovery.
        assert!(!world.path().join(SNAPSHOT_FILE).exists());
        assert!(!world.path().join(JOURNAL_FILE).exists());
        assert!(!snapshot_db::db_path(world.path()).exists());
    }

    #[test]
    fn checkpoint_writes_snapshot_and_compacts_journal() {
        let world = TempWorld::new("checkpoint");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        // Commit one batch.
        let delta = sample_delta(0, 1, 2);
        let payload = sample_prepared(&delta, &StoreImageList::default());
        let batch = manager.allocate_batch_id();
        let prepared_hash = manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
        let commit = CommitPayload {
            batch_id: batch,
            prepared_record_sha256: prepared_hash,
            rust_delta_sha256: sha256(&delta),
            next_intent_id: 2,
            poststate_manifest_hash: [0; SHA256_LEN],
        };
        manager.commit_batch(&commit, 1, 0).unwrap();

        // Below the deadline and the byte trigger: no checkpoint.
        let now = Instant::now();
        assert!(!manager
            .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), now)
            .unwrap());

        // Past the 60 s deadline: the checkpoint runs.
        let later = now + CHECKPOINT_INTERVAL + Duration::from_secs(1);
        assert!(manager
            .maybe_checkpoint(
                vec![SectionData {
                    section_id: 5,
                    version: section_version_for(5).unwrap(),
                    bytes: vec![0x50],
                }],
                &DurableHashManifest::new(),
                later
            )
            .unwrap());

        // The snapshot database holds the new snapshot (slot 0).
        let db_conn = snapshot_db::open(&snapshot_db::db_path(world.path())).unwrap();
        let snapshot_bytes = snapshot_db::load_current(&db_conn)
            .unwrap()
            .expect("the checkpointed snapshot is in the database");
        let (header, payload) = parse_snapshot_record(&snapshot_bytes).unwrap();
        assert_eq!(header.batch_id, 1, "committed-through batch");
        assert_eq!(payload.snapshot_id, 1);
        // The journal is compacted to its anchor: bound to snapshot 1.
        let journal_bytes = fs::read(world.path().join(JOURNAL_FILE)).unwrap();
        let scan = scan_journal(&journal_bytes);
        assert_eq!(scan.tail, JournalTail::Complete);
        assert!(scan.records.is_empty(), "covered records are discarded");
        let anchor = JournalAnchor::from_canonical_bytes(&scan.anchor.unwrap().payload).unwrap();
        assert_eq!(anchor.snapshot_id, 1);
        assert_eq!(anchor.committed_through_batch_id, 1);
        // An immediate second checkpoint does not run (deadline reset).
        assert!(!manager
            .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), later)
            .unwrap());
    }

    #[test]
    fn checkpoint_defers_with_unresolved_prepared() {
        let world = TempWorld::new("defer");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        let delta = sample_delta(0, 1, 2);
        let payload = sample_prepared(&delta, &StoreImageList::default());
        let batch = manager.allocate_batch_id();
        manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
        // An unresolved prepared record blocks the checkpoint (§5 step 7).
        let later = Instant::now() + CHECKPOINT_INTERVAL + Duration::from_secs(1);
        assert!(!manager
            .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), later)
            .unwrap());
        // A deferred checkpoint creates no database (no snapshot was written).
        assert!(!snapshot_db::db_path(world.path()).exists());
    }

    #[test]
    fn prepared_crash_recovers_and_completes() {
        // Crash after prepare (no commit): recovery resolves the batch.
        let world = TempWorld::new("prepared");
        let key = b"block-key";
        let pre = b"pre-bytes";
        let post = b"post-bytes";
        let mut stores_map = HashMap::new();
        stores_map.insert((0u32, key.to_vec()), pre.to_vec());
        let stores = ProbeStores(std::cell::RefCell::new(stores_map));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);

        let delta = sample_delta(0, 0, 2);
        let images = StoreImageList {
            images: vec![StoreImage::new(
                super::super::manifest::STORE_CLASS_MAP_BLOCK,
                super::super::native_store::STORE_VERSION,
                key.to_vec(),
                pre.to_vec(),
                post.to_vec(),
            )
            .unwrap()],
        };
        {
            let mut manager = PersistenceManager::new(world.path());
            manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
            let payload = sample_prepared(&delta, &images);
            let batch = manager.allocate_batch_id();
            manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
            // Crash: drop without committing.
        }

        // Recovery sees the unresolved prepared record; the live store still
        // matches its preimage, so the plan rolls it forward.
        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        let (journal_valid_bytes, resolution) = match outcome.status {
            RecoveryStatus::Prepared {
                journal_valid_bytes,
                resolution,
                ..
            } => (journal_valid_bytes, resolution),
            other => panic!("expected Prepared, got {other:?}"),
        };
        match &resolution {
            PreparedResolution::RollForward { stores, commit } => {
                assert_eq!(stores.len(), 1);
                assert_eq!(commit.batch_id, 1);
            }
            other => panic!("expected RollForward, got {other:?}"),
        }
        // The adapter applies + durably saves the postimage, then completion
        // appends the sole committed record.
        stores.set(0, key, post);
        manager
            .finish_prepared(journal_valid_bytes, &resolution)
            .unwrap();

        // A second restart now loads the committed state.
        let mut manager2 = PersistenceManager::new(world.path());
        let outcome = manager2
            .recover(WorldOrigin::Existing, &|c, k| stores.probe(c, k))
            .unwrap();
        match outcome.status {
            RecoveryStatus::Loaded { deltas, .. } => {
                assert_eq!(deltas.len(), 1, "the resolved batch replays once");
            }
            other => panic!("expected Loaded after completion, got {other:?}"),
        }
    }

    #[test]
    fn snapshot_crash_recovers_from_baseline() {
        // WP3 increment 2.1 (crash-point suite): crash AFTER a baseline
        // flush — the snapshot is durable and the journal holds only its
        // anchor (no committed records above it). Recovery must load the
        // snapshot as the committed baseline (§6.1 row 1, LoadedSnapshot),
        // never a fresh start and never a read-only quarantine.
        let world = TempWorld::new("snapshot_crash");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        {
            let mut manager = PersistenceManager::new(world.path());
            manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
            // Baseline flush: one durable snapshot (empty sections here —
            // the crash-point under test is the flush itself, not the
            // section contents).
            let (id, _) = manager
                .save_snapshot(Vec::new(), &DurableHashManifest::new(), 0, 0)
                .unwrap();
            assert_eq!(id, 1);
            // Crash: drop the manager after the snapshot is durable.
        }

        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        // The snapshot baseline loads; with no committed journal records
        // above it, nothing replays.
        match outcome.status {
            RecoveryStatus::Loaded {
                snapshot, deltas, ..
            } => {
                assert!(
                    deltas.is_empty(),
                    "no committed records above the snapshot baseline"
                );
                let snap = snapshot.expect("the durable snapshot is the recovered baseline");
                assert_eq!(snap.snapshot_id, 1);
            }
            other => panic!("expected Loaded from the snapshot baseline, got {other:?}"),
        }
        assert!(
            !manager.is_read_only(),
            "a valid snapshot baseline never quarantines"
        );
    }

    #[test]
    fn checkpoint_crash_recovers_from_checkpointed_state() {
        // WP3 increment 2.1 (crash-point suite): crash AFTER a checkpoint /
        // compaction — maybe_checkpoint wrote the new snapshot AND replaced
        // the journal with a compacted image bound to it. Recovery must load
        // the checkpointed state (the new snapshot + compacted journal),
        // never a fresh start and never a quarantine (§6.1
        // checkpoint/truncation row).
        let world = TempWorld::new("checkpoint_crash");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        {
            let mut manager = PersistenceManager::new(world.path());
            manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
            // Force the checkpoint deadline and run the checkpoint.
            manager.force_checkpoint_deadline_for_test();
            let ran = manager
                .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), Instant::now())
                .unwrap();
            assert!(ran, "the forced deadline checkpoints");
            // Crash: drop the manager after the checkpoint is durable.
        }

        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Loaded {
                snapshot, deltas, ..
            } => {
                assert!(
                    deltas.is_empty(),
                    "the compacted journal carries no records above the \
                     snapshot"
                );
                let snap = snapshot.expect("the checkpointed snapshot loads");
                assert_eq!(snap.snapshot_id, 1);
            }
            other => panic!("expected Loaded from the checkpoint, got {other:?}"),
        }
        assert!(
            !manager.is_read_only(),
            "a valid checkpoint never quarantines"
        );
    }

    #[test]
    fn checkpoint_compaction_p95_measured() {
        // WP3 increment 2.3 (I/O targets): measure the checkpoint/compaction
        // op latency (maybe_checkpoint -> snapshot write + journal recompact,
        // each fsynced) and report p95 against the roadmap's
        // "checkpoint/compaction p95 < 50 ms" target. The sections are EMPTY
        // here, so this is a LOWER-BOUND baseline — the structural overhead
        // (snapshot write + journal replacement + fsync), not the
        // data-dependent cost; realistic-section latency is higher and is
        // the server-harness follow-up. The assert is a loose regression
        // bound; the 50 ms target is reported above, not hard-asserted,
        // because fsync latency is hardware-dependent.
        let world = TempWorld::new("checkpoint_p95");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        // Collapse the checkpoint interval so every run triggers on the
        // deadline (deterministic repetition).
        manager.force_checkpoint_deadline_for_test();

        const N: usize = 50;
        let mut latencies_ms = Vec::with_capacity(N);
        for _ in 0..N {
            let start = Instant::now();
            let ran = manager
                .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), Instant::now())
                .unwrap();
            assert!(ran, "the forced deadline checkpoints every run");
            latencies_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p50 = latencies_ms[latencies_ms.len() / 2];
        let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
        eprintln!(
            "checkpoint/compaction latency over {} runs (empty sections, \
             lower-bound baseline): p50={:.3} ms, p95={:.3} ms \
             (roadmap target p95 < 50 ms)",
            N, p50, p95
        );
        // Loose regression bound: a pathological checkpoint (> 200 ms p95)
        // would indicate a regression, not the hardware-dependent 50 ms
        // target above.
        assert!(
            p95 < 200.0,
            "checkpoint p95 {:.3} ms is pathological (> 200 ms)",
            p95
        );
    }

    #[test]
    fn ordinary_commit_p95_measured() {
        // WP3 increment 2.3 (I/O targets): measure the ordinary durable
        // commit latency (commit_batch -> append + fsync) and report p95
        // against the roadmap's "ordinary commit p95 < 10 ms" target. Each
        // iteration is a fresh prepare+commit pair (append_committed
        // requires the prepared pairing). The poststate_manifest_hash is a
        // dummy — commit_batch only appends; the hash is validated at
        // recovery, not here. The assert is a loose regression bound; the
        // 10 ms target is reported above, not hard-asserted, because fsync
        // latency is hardware-dependent.
        let world = TempWorld::new("commit_p95");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();

        let delta = sample_delta(0, 1, 2);
        let images = StoreImageList {
            images: vec![StoreImage::new(
                super::super::manifest::STORE_CLASS_MAP_BLOCK,
                super::super::native_store::STORE_VERSION,
                b"bench-key".to_vec(),
                b"pre-bytes".to_vec(),
                b"post-bytes".to_vec(),
            )
            .unwrap()],
        };
        let payload = sample_prepared(&delta, &images);

        const N: usize = 100;
        let mut latencies_ms = Vec::with_capacity(N);
        for _ in 0..N {
            let batch = manager.allocate_batch_id();
            let prepared_hash = manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
            let commit = CommitPayload {
                batch_id: batch,
                prepared_record_sha256: prepared_hash,
                rust_delta_sha256: sha256(&delta),
                next_intent_id: 2,
                poststate_manifest_hash: [0; SHA256_LEN],
            };
            let start = Instant::now();
            manager.commit_batch(&commit, 1, 0).unwrap();
            latencies_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        }
        latencies_ms.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let p50 = latencies_ms[latencies_ms.len() / 2];
        let p95 = latencies_ms[(latencies_ms.len() * 95) / 100];
        eprintln!(
            "ordinary durable-commit latency over {} prepare+commit pairs: \
             p50={:.3} ms, p95={:.3} ms (roadmap target p95 < 10 ms)",
            N, p50, p95
        );
        // Loose regression bound: a pathological commit (> 200 ms p95) would
        // indicate a regression, not the hardware-dependent 10 ms target.
        assert!(
            p95 < 200.0,
            "commit p95 {:.3} ms is pathological (> 200 ms)",
            p95
        );
    }

    #[test]
    fn failed_commit_append_leaves_no_mutation_and_recovers() {
        // WP3 increment 2.1 (crash-point suite): the commit-append FAILURE
        // path (engine-level, via the test-only fault seam). A failed commit
        // must leave NO in-memory mutation behind (§6.1) and the unresolved
        // prepared record must recover by rolling forward — the journal keeps
        // the prepared record, the failed commit never lands.
        let world = TempWorld::new("commit_fail");
        let key = b"block-key";
        let pre = b"pre-bytes";
        let post = b"post-bytes";
        let mut stores_map = HashMap::new();
        stores_map.insert((0u32, key.to_vec()), pre.to_vec());
        let stores = ProbeStores(std::cell::RefCell::new(stores_map));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);

        let delta = sample_delta(0, 1, 2);
        let images = StoreImageList {
            images: vec![StoreImage::new(
                super::super::manifest::STORE_CLASS_MAP_BLOCK,
                super::super::native_store::STORE_VERSION,
                key.to_vec(),
                pre.to_vec(),
                post.to_vec(),
            )
            .unwrap()],
        };
        let payload = sample_prepared(&delta, &images);

        let committed_before;
        let intent_before;
        let batch;
        {
            let mut manager = PersistenceManager::new(world.path());
            manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
            batch = manager.allocate_batch_id();
            manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
            committed_before = manager.committed_through_batch();
            intent_before = manager.next_intent_id();
            // Arm the fault: the commit append fails.
            manager.set_fault_for_test(FaultPoint::CommitAppendFails);
            let commit = CommitPayload {
                batch_id: batch,
                prepared_record_sha256: [0; SHA256_LEN],
                rust_delta_sha256: sha256(&delta),
                next_intent_id: 2,
                poststate_manifest_hash: [0; SHA256_LEN],
            };
            let result = manager.commit_batch(&commit, 1, 0);
            assert!(result.is_err(), "the faulted commit append must fail");
            // No in-memory mutation after the append failure (§6.1).
            assert_eq!(
                manager.committed_through_batch(),
                committed_before,
                "a failed commit must not advance committed-through"
            );
            assert_eq!(
                manager.next_intent_id(),
                intent_before,
                "a failed commit must not advance the intent high-water"
            );
        }

        // Recovery: the prepared record is unresolved (the failed commit
        // never landed) -> roll forward.
        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Prepared { resolution, .. } => match &resolution {
                PreparedResolution::RollForward { .. } => {}
                other => panic!("expected RollForward, got {other:?}"),
            },
            other => panic!("expected Prepared after a failed commit, got {other:?}"),
        }
    }

    #[test]
    fn failed_checkpoint_leaves_no_mutation_and_recovers() {
        // WP3 increment 2.1 (crash-point suite): the checkpoint/truncation
        // FAILURE path (engine-level, via the test-only fault seam). A
        // successful checkpoint first (snapshot 1), then a faulted checkpoint
        // must fail WITHOUT advancing the snapshot — recovery still loads
        // snapshot 1 as the baseline (§6.1 checkpoint/truncation row).
        let world = TempWorld::new("checkpoint_fail");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        manager.force_checkpoint_deadline_for_test();
        let ran = manager
            .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), Instant::now())
            .unwrap();
        assert!(ran, "the first checkpoint runs");

        // Arm the fault: the next checkpoint fails.
        manager.set_fault_for_test(FaultPoint::CheckpointFails);
        manager.force_checkpoint_deadline_for_test();
        let result =
            manager.maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), Instant::now());
        assert!(result.is_err(), "the faulted checkpoint must fail");

        // Recovery: the failed checkpoint left no mutation — snapshot 1 is
        // still the recovered baseline (it did not advance to snapshot 2).
        let mut manager2 = PersistenceManager::new(world.path());
        let outcome = manager2.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Loaded {
                snapshot, deltas, ..
            } => {
                assert!(
                    deltas.is_empty(),
                    "the compacted journal carries no records above the snapshot"
                );
                let snap = snapshot.expect("the checkpointed snapshot loads");
                assert_eq!(
                    snap.snapshot_id, 1,
                    "the failed checkpoint did not advance the snapshot"
                );
            }
            other => panic!("expected Loaded after a failed checkpoint, got {other:?}"),
        }
        assert!(
            !manager2.is_read_only(),
            "a failed checkpoint never quarantines"
        );
    }

    #[test]
    fn retention_accounting_covers_db_and_journal() {
        let world = TempWorld::new("retention");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        let journal_len = fs::metadata(world.path().join(JOURNAL_FILE)).unwrap().len();
        // The database does not exist yet: the accounting is the journal only.
        assert_eq!(manager.retention_bytes(), journal_len);
        // A snapshot save creates the database and adds it to the accounting.
        let (id, _) = manager
            .save_snapshot(Vec::new(), &DurableHashManifest::new(), 0, 0)
            .unwrap();
        assert_eq!(id, 1);
        let db_len = snapshot_db::db_size(&snapshot_db::db_path(world.path()));
        assert!(db_len > 0);
        assert_eq!(manager.retention_bytes(), journal_len + db_len);
        // The cap constant matches the §4.1 arithmetic.
        assert_eq!(RETENTION_CAP, 32 * 1024 * 1024 * 2 + 16 * 1024 * 1024);
    }

    #[test]
    fn legacy_file_world_migrates_on_recover() {
        // A world written by the previous file-pair home: recovery migrates
        // the snapshot into the database (records as-is), retires the files
        // and loads the committed state through the UNCHANGED §6.1 ladder.
        let world = TempWorld::new("migrate_world");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);

        // Plant a valid snapshot record as the legacy primary file.
        let payload = SnapshotPayload {
            snapshot_id: 1,
            manifest: DurableHashManifest::new(),
            sections: Vec::new(),
        };
        let ctx = SnapshotContext {
            committed_through_batch: 0,
            next_intent_id: 0,
            base_snapshot_id: 0,
            previous_record_sha256: [0; SHA256_LEN],
        };
        let record = build_snapshot_record(&payload, &ctx).unwrap();
        fs::write(world.path().join(SNAPSHOT_FILE), &record).unwrap();

        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Loaded {
                snapshot, deltas, ..
            } => {
                let snap = snapshot.expect("the migrated snapshot is the baseline");
                assert_eq!(snap.snapshot_id, 1);
                assert!(deltas.is_empty());
            }
            other => panic!("expected Loaded from the migrated snapshot, got {other:?}"),
        }
        // The legacy files are retired; the database is the home.
        assert!(!world.path().join(SNAPSHOT_FILE).exists());
        assert!(world
            .path()
            .join(format!("{SNAPSHOT_FILE}.retired"))
            .exists());
        assert!(snapshot_db::db_path(world.path()).exists());
        assert!(!manager.is_read_only());
    }

    #[test]
    fn canonical_store_hash_matches_image_hashes() {
        // The probe/hash path used by recovery: the live canonical bytes hash
        // to the same domain-separated value the images recorded.
        let bytes = b"canonical-map-bytes";
        let hash = canonical_store_hash(0, bytes).unwrap();
        let image = StoreImage::new(0, 1, b"k".to_vec(), bytes.to_vec(), bytes.to_vec()).unwrap();
        assert_eq!(image.preimage_sha256, hash);
    }

    #[test]
    fn prepared_open_fallback_only_truncates_a_proven_invalid_tail() {
        // Regression: finish_prepared caught every open_append error with
        // Err(_) and truncated to journal_valid_bytes — a transient I/O
        // error would have destroyed a potentially valid tail (a durable
        // commit). Only a proven-invalid tail may be truncated now.
        // A proven-invalid tail beyond the plan's valid prefix: sanctioned.
        assert_eq!(
            prepared_open_fallback(PersistenceError::ChecksumMismatch, 200, 100),
            Ok(())
        );
        // A transient I/O failure propagates — never truncate unproven.
        assert_eq!(
            prepared_open_fallback(PersistenceError::Io("read failed".to_string()), 200, 100),
            Err(PersistenceError::Io("read failed".to_string()))
        );
        // Any other error class propagates.
        assert_eq!(
            prepared_open_fallback(PersistenceError::BadHeader, 200, 100),
            Err(PersistenceError::BadHeader)
        );
        // A file that no longer matches the recovery scan fails closed.
        assert_eq!(
            prepared_open_fallback(PersistenceError::ChecksumMismatch, 100, 100),
            Err(PersistenceError::ChecksumMismatch)
        );
        assert_eq!(
            prepared_open_fallback(PersistenceError::ChecksumMismatch, 50, 100),
            Err(PersistenceError::ChecksumMismatch)
        );
    }

    #[test]
    fn finish_prepared_truncates_only_the_proven_corrupt_tail() {
        // Companion integration test: a garbage tail beyond the valid prefix
        // is proven corrupt by the validating open, so completion truncates
        // exactly that tail and appends the sole commit cleanly.
        let world = TempWorld::new("finish_prepared_corrupt_tail");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let journal_path = world.path().join(JOURNAL_FILE);
        let delta = sample_delta(0, 0, 2);
        let payload = sample_prepared(&delta, &StoreImageList::default());
        {
            let mut manager = PersistenceManager::new(world.path());
            manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
            let batch = manager.allocate_batch_id();
            manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
            // Crash: drop without committing.
        }
        // Append a corrupted record copy after the prepared record: the
        // payload hash no longer matches, so the tail scans Corrupt.
        let mut bytes = fs::read(&journal_path).unwrap();
        let valid_bytes = bytes.len() as u64;
        let mut garbage = bytes[..ANCHOR_RECORD_LEN].to_vec();
        garbage[RECORD_HEADER_LEN + 8] ^= 0xFF;
        bytes.extend_from_slice(&garbage);
        fs::write(&journal_path, &bytes).unwrap();

        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        let (journal_valid_bytes, resolution) = match outcome.status {
            RecoveryStatus::Prepared {
                journal_valid_bytes,
                resolution,
                ..
            } => (journal_valid_bytes, resolution),
            other => panic!("expected Prepared, got {other:?}"),
        };
        assert_eq!(
            journal_valid_bytes, valid_bytes,
            "the valid prefix ends at the prepared record"
        );
        manager
            .finish_prepared(journal_valid_bytes, &resolution)
            .unwrap();
        let after = fs::read(&journal_path).unwrap();
        let scan = scan_journal(&after);
        assert_eq!(scan.tail, JournalTail::Complete);
        assert!(scan.committed_for(1).is_some(), "the sole commit appended");
        // Restart: the committed batch replays exactly once.
        let mut manager2 = PersistenceManager::new(world.path());
        let outcome = manager2.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Loaded { deltas, .. } => {
                assert_eq!(deltas.len(), 1, "the resolved batch replays once");
            }
            other => panic!("expected Loaded after completion, got {other:?}"),
        }
    }

    #[test]
    fn retention_precheck_refuses_prepare_before_the_durable_append() {
        // Regression: check_retention ran AFTER the durable append, so a cap
        // excess returned Err(CapExceeded) for a record already fsynced — the
        // caller rolled back in memory while recovery replayed the batch.
        let world = TempWorld::new("retention_precheck_prepare");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        let journal_path = world.path().join(JOURNAL_FILE);
        let before = fs::read(&journal_path).unwrap();
        // Cap = current retention + 1 byte: any record append exceeds it.
        let cap = manager.retention_bytes() + 1;
        manager.set_retention_cap_for_test(cap);
        let delta = sample_delta(0, 1, 2);
        let payload = sample_prepared(&delta, &StoreImageList::default());
        let batch = manager.allocate_batch_id();
        assert_eq!(
            manager.prepare_batch(batch, 1, 2, 0, &payload),
            Err(PersistenceError::CapExceeded)
        );
        // Nothing was appended, and the manager did NOT go read-only: the
        // current state is still within the cap — only the record was
        // refused, before any durable write.
        assert_eq!(fs::read(&journal_path).unwrap(), before);
        assert!(!manager.is_read_only());
        // Under the real cap the same prepare succeeds.
        manager.set_retention_cap_for_test(RETENTION_CAP);
        manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
    }

    #[test]
    fn retention_precheck_refuses_commit_before_the_durable_append() {
        let world = TempWorld::new("retention_precheck_commit");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        let journal_path = world.path().join(JOURNAL_FILE);
        let delta = sample_delta(0, 1, 2);
        let payload = sample_prepared(&delta, &StoreImageList::default());
        let batch = manager.allocate_batch_id();
        let prepared_hash = manager.prepare_batch(batch, 1, 2, 0, &payload).unwrap();
        let after_prepare = fs::read(&journal_path).unwrap();
        // Shrink the cap to the current retention: the fixed-size commit
        // record no longer fits.
        let cap = manager.retention_bytes();
        manager.set_retention_cap_for_test(cap);
        let commit = CommitPayload {
            batch_id: batch,
            prepared_record_sha256: prepared_hash,
            rust_delta_sha256: sha256(&delta),
            next_intent_id: 2,
            poststate_manifest_hash: [0; SHA256_LEN],
        };
        assert_eq!(
            manager.commit_batch(&commit, 1, 0),
            Err(PersistenceError::CapExceeded)
        );
        // The commit was NOT appended and no in-memory state advanced.
        assert_eq!(fs::read(&journal_path).unwrap(), after_prepare);
        assert_eq!(manager.committed_through_batch(), 0);
        // Under the real cap the same commit succeeds.
        manager.set_retention_cap_for_test(RETENTION_CAP);
        manager.commit_batch(&commit, 1, 0).unwrap();
        assert_eq!(manager.committed_through_batch(), batch);
    }

    #[test]
    fn prepared_completion_continues_on_the_same_manager() {
        // Regression (ResolvePrepared state contract): recover returned
        // Prepared WITHOUT adopting the loaded state, so on the same manager
        // next_snapshot_id stayed 0, the manifest was empty and next_batch_id
        // stayed 1 — the next prepare wrote a batch id below the
        // just-committed one and the scanner quarantined the journal at the
        // next restart. Completion must let the SAME manager continue.
        let world = TempWorld::new("prepared_same_manager");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        // Checkpoint first: snapshot 1 + compacted journal anchored to it,
        // so the baseline carries a real snapshot id.
        manager.force_checkpoint_deadline_for_test();
        assert!(manager
            .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), Instant::now())
            .unwrap());
        // Batch 1: prepare on the anchor-bound base, then crash.
        let base = manager.current_snapshot_id();
        assert_eq!(base, 1);
        let delta1 = sample_delta(base, 0, 2);
        let payload1 = sample_prepared(&delta1, &StoreImageList::default());
        let batch1 = manager.allocate_batch_id();
        manager
            .prepare_batch(batch1, 1, 2, base, &payload1)
            .unwrap();
        drop(manager);

        // Recovery resolves the unresolved prepared batch (CommitOnly: no
        // store images were touched).
        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        let (journal_valid_bytes, resolution) = match outcome.status {
            RecoveryStatus::Prepared {
                journal_valid_bytes,
                resolution,
                ..
            } => (journal_valid_bytes, resolution),
            other => panic!("expected Prepared, got {other:?}"),
        };
        // The baseline is adopted at RECOVER time, before completion: the
        // snapshot high-water matches the anchor and the batch allocator is
        // already above the pending prepared batch.
        assert_eq!(
            manager.current_snapshot_id(),
            1,
            "the anchor-bound snapshot id is adopted at recover"
        );
        manager
            .finish_prepared(journal_valid_bytes, &resolution)
            .unwrap();
        assert_eq!(manager.committed_through_batch(), 1);
        // The SAME manager continues: the next batch id is above the
        // completed batch, on the same anchor-bound base (§4.3).
        let batch2 = manager.allocate_batch_id();
        assert_eq!(
            batch2, 2,
            "the next batch id must exceed the resolved batch"
        );
        let base2 = manager.current_snapshot_id();
        assert_eq!(base2, 1);
        let delta2 = sample_delta(base2, 1, 3);
        let payload2 = sample_prepared(&delta2, &StoreImageList::default());
        let prepared2 = manager
            .prepare_batch(batch2, 1, 3, base2, &payload2)
            .unwrap();
        let commit2 = CommitPayload {
            batch_id: batch2,
            prepared_record_sha256: prepared2,
            rust_delta_sha256: sha256(&delta2),
            next_intent_id: 3,
            poststate_manifest_hash: [0; SHA256_LEN],
        };
        manager.commit_batch(&commit2, 1, 0).unwrap();
        // Restart: both batches replay exactly once, no quarantine.
        let mut manager2 = PersistenceManager::new(world.path());
        let outcome = manager2.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Loaded {
                deltas,
                next_intent_id,
                ..
            } => {
                assert_eq!(deltas.len(), 2, "both batches replay once");
                assert_eq!(next_intent_id, 3);
            }
            other => panic!("expected Loaded after same-manager continuation, got {other:?}"),
        }
    }

    #[test]
    fn prepare_after_snapshot_uses_the_anchor_bound_snapshot_id() {
        // Regression: current_snapshot_id() returned next_snapshot_id - 1,
        // so after a snapshot the next prepare wrote a base_snapshot_id
        // below the journal anchor's bound snapshot — an unresolved prepared
        // record then quarantined the world at recovery (§4.3 base/anchor
        // agreement, recovery.rs resolve_unprepared).
        let world = TempWorld::new("base_snapshot_id");
        let stores = ProbeStores(std::cell::RefCell::new(HashMap::new()));
        let probe = |c: u32, k: &[u8]| stores.probe(c, k);
        let mut manager = PersistenceManager::new(world.path());
        manager.recover(WorldOrigin::ProvenNew, &probe).unwrap();
        // Checkpoint: snapshot 1 + compacted journal anchored to it.
        manager.force_checkpoint_deadline_for_test();
        assert!(manager
            .maybe_checkpoint(Vec::new(), &DurableHashManifest::new(), Instant::now())
            .unwrap());
        assert_eq!(manager.current_snapshot_id(), 1);
        // Prepare on the same manager: the base must be the anchor-bound
        // snapshot id.
        let base = manager.current_snapshot_id();
        let delta = sample_delta(base, 0, 1);
        let payload = sample_prepared(&delta, &StoreImageList::default());
        let batch = manager.allocate_batch_id();
        manager.prepare_batch(batch, 1, 1, base, &payload).unwrap();
        // Crash with the prepared record unresolved: recovery must resolve
        // it, not quarantine on a base/anchor mismatch.
        drop(manager);
        let mut manager = PersistenceManager::new(world.path());
        let outcome = manager.recover(WorldOrigin::Existing, &probe).unwrap();
        match outcome.status {
            RecoveryStatus::Prepared { .. } => {}
            other => panic!("expected Prepared, got {other:?}"),
        }
    }
}
