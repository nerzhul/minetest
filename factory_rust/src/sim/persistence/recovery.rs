// Recovery decision engine (F08 §6.1): the normative recovery table as a pure
// function over the decoded snapshot/journal state plus a live native-store
// probe. Startup runs this BEFORE any new mutation; the plan it returns
// decides what the adapter executes (load committed state, roll forward a
// prepared batch, finish a compaction, truncate a proven-unprepared tail, or
// quarantine the whole world read-only).
//
// Normative invariants implemented here:
// - start read-only; once a valid `prepared` record exists, recovery either
//   completes that exact batch or quarantines — there is no `aborted` branch;
// - a `prepared` record with no valid committed record for the same
//   `batch_id` is rolled forward idempotently only when each durable store
//   matches its recorded preimage or postimage; any store matching neither or
//   unreadable quarantines the whole world — never overwrite, clamp or guess;
// - a valid committed record never rolls newer native state back;
// - a backup is used only when every store in its recorded native baseline
//   manifest matches the current durable native stores AND no newer valid
//   committed journal delta exists;
// - only a proven legitimate new world with neither primary nor backup nor
//   journal starts fresh; an existing/unmarked world without Rust files takes
//   legacy migration or read-only quarantine, never an empty fresh
//   simulation.
//
// Journal tail handling (§4.2): an incomplete/corrupt tail is never durable
// data. When a VALID prepared record exists in the valid prefix, the tail is
// at most a partial commit marker ("no valid committed record"): recovery runs
// the §6.1 pre/post table and the plan carries `journal_valid_bytes` so the
// adapter truncates the non-durable tail bytes before the sole commit append
// (the prepared record itself — the batch evidence — is preserved). When no
// valid prepared record exists and the durable baseline verifies, the plan
// carries `TruncateUnpreparedTail`. Any other damaged-tail case follows the
// backup/quarantine ladder.

use super::journal::{CommitPayload, JournalAnchor, PreparedPayload};
use super::journal_file::{scan_journal, JournalRecordRef, JournalScan, JournalTail};
use super::manifest::{DurableHashManifest, ManifestEntry};
use super::native_store::{canonical_store_hash, StoreImage, StoreImageList};
use super::operation_results::OperationResults;
use super::rust_delta::RustDelta;
use super::snapshot_file::parse_snapshot_record;
use super::snapshot_payload::SectionData;
use super::{sha256, PersistenceError, RECORD_TYPE_COMMITTED, SHA256_LEN};

/// Why the world was proven a legitimate new world (§6.1 last row): the
/// engine supplied origin evidence that the world directory did not exist
/// before creation (main-menu and dedicated-server creation paths).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WorldOrigin {
    /// The world was just created by the engine: no prior state exists.
    ProvenNew,
    /// The world existed before (or its origin is unknown/uncertain).
    Existing,
}

/// The verdict of comparing one live durable native store against a prepared
/// record's recorded images (§6.1).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StoreVerdict {
    /// The live store hashes to the recorded preimage: no batch write
    /// survived for this store.
    MatchesPreimage,
    /// The live store hashes to the recorded postimage: the batch write is
    /// already durable.
    MatchesPostimage,
    /// The live store matches neither image: the work was lost or altered.
    Neither,
    /// The store cannot be read (or is absent): never guessed.
    Unreadable,
}

/// Quarantine reasons (§6.1): every row that ends in read-only quarantine
/// carries an explicit reason for the operator.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum QuarantineReason {
    /// A touched store matches neither its preimage nor its postimage.
    StoreNeitherImage,
    /// A touched store (or a baseline store) could not be read.
    StoreUnreadable,
    /// The journal chain/framing is damaged in a way that prevents validating
    /// the records (including a hidden prepared record).
    JournalDamaged,
    /// The prepared record's payload failed validation.
    PreparedPayloadInvalid,
    /// The newest snapshot is invalid/corrupt/newer-unsupported and no
    /// qualifying backup exists.
    SnapshotInvalid,
    /// The backup's recorded native baseline does not match durable stores.
    BackupBaselineMismatch,
    /// A newer valid committed journal delta exists: the backup would erase
    /// newer Rust-only state.
    BackupNewerDeltaExists,
    /// A newer primary snapshot sits on an older/mismatched journal anchor
    /// and coverage cannot be proven.
    AnchorMismatchUnprovable,
    /// An existing/unmarked world has no Rust snapshot/journal and no tested
    /// legacy migrator is available in this build.
    LegacyWorldNoRustState,
    /// A size cap would be exceeded (read-only, never truncate state).
    CapExceeded,
}

impl QuarantineReason {
    /// Stable numeric discriminants for the FFI POD (append-only order;
    /// never renumber — the C++ side logs them).
    pub fn discriminant(&self) -> u32 {
        match self {
            Self::StoreNeitherImage => 0,
            Self::StoreUnreadable => 1,
            Self::JournalDamaged => 2,
            Self::PreparedPayloadInvalid => 3,
            Self::SnapshotInvalid => 4,
            Self::BackupBaselineMismatch => 5,
            Self::BackupNewerDeltaExists => 6,
            Self::AnchorMismatchUnprovable => 7,
            Self::LegacyWorldNoRustState => 8,
            Self::CapExceeded => 9,
        }
    }
}

/// A decoded, validated snapshot ready for restoration (§6.1 row 1).
#[derive(Debug, Clone, PartialEq)]
pub struct LoadedSnapshot {
    pub snapshot_id: u64,
    /// The snapshot's committed-through batch ID (header `batch_id`).
    pub committed_through_batch: u64,
    /// The durable `next_intent_id` high-water at snapshot time.
    pub next_intent_id: u64,
    /// The snapshot record's trailer hash (anchor binding, §4.3).
    pub record_sha256: [u8; SHA256_LEN],
    /// The embedded native baseline manifest (§4.5).
    pub manifest: DurableHashManifest,
    /// The Rust-owned sections (§4.3).
    pub sections: Vec<SectionData>,
}

/// Everything needed to append the sole committed record for a prepared batch
/// (§6.1): the same `batch_id`, Rust poststate/delta hash and `next_intent_id`
/// as the prepared record. `factory_batch_recover_locked` invokes
/// `factory_batch_commit_locked` with exactly these values; there is no
/// recovery-specific second append.
#[derive(Debug, Clone, PartialEq)]
pub struct PreparedCommitSpec {
    pub batch_id: u64,
    /// The prepared record's trailer hash (referenced by the commit payload).
    pub prepared_record_sha256: [u8; SHA256_LEN],
    /// The complete touched Rust poststate delta from the prepared payload.
    pub rust_delta: RustDelta,
    /// The durable completed/replay high-water at commit.
    pub next_intent_id: u64,
    /// Hash of the poststate manifest after the batch applied (§4.6): the
    /// baseline manifest with every touched store advanced to its postimage
    /// hash. Deterministic from the prepared payload and the store verdicts.
    pub poststate_manifest_hash: [u8; SHA256_LEN],
}

/// How an unresolved prepared batch is completed (§6.1 rows 2–4).
#[derive(Debug, Clone, PartialEq)]
pub enum PreparedResolution {
    /// Roll forward: write the postimage to every store that still matches
    /// its preimage (all-pre or mixed), leave postimage-matching stores
    /// unchanged, durably save, verify, then commit. `stores` lists exactly
    /// the stores the adapter must write.
    RollForward {
        stores: Vec<StoreImage>,
        commit: PreparedCommitSpec,
    },
    /// Commit only: every touched store already matches its postimage (the
    /// native apply is durable); verify hashes/readback, then commit. No
    /// second native apply.
    CommitOnly { commit: PreparedCommitSpec },
}

/// The recovery plan (§6.1). The caller executes the plan; nothing here
/// mutates native state.
#[derive(Debug, Clone, PartialEq)]
pub enum RecoveryPlan {
    /// Proven legitimate new world with no files: initialize fresh Rust-owned
    /// state (the only fresh-start case).
    FreshStart,
    /// Load the latest valid committed snapshot, apply the committed journal
    /// deltas above its committed-through batch, and load current native
    /// stores (native-wins for their data classes).
    LoadCommitted {
        snapshot: LoadedSnapshot,
        /// Committed Rust deltas in batch order (complete poststates; each
        /// overwrites its touched sections, so application is idempotent).
        deltas: Vec<RustDelta>,
        /// The durable high-water after replay (the snapshot's when no
        /// deltas were replayed).
        next_intent_id: u64,
    },
    /// A newer valid primary snapshot sits on an older journal anchor and
    /// coverage is proven (no unresolved prepared record, every journal
    /// record covered by the primary's committed-through batch): finish the
    /// compaction — install the new anchor bound to the primary. No record
    /// can be retained across a re-anchor: `record_sha256` covers the header
    /// (including `previous_record_sha256`), so re-chaining a retained record
    /// changes its hash and breaks the commit→prepared reference. Records
    /// above the committed-through batch therefore quarantine instead
    /// (`AnchorMismatchUnprovable`).
    FinishCompaction {
        snapshot: LoadedSnapshot,
        next_intent_id: u64,
    },
    /// The journal's valid tail ends mid-record with no unresolved prepared
    /// record and the durable baseline verified: the proven unprepared tail
    /// may be removed (§4.2). `valid_bytes` is the length of the valid
    /// prefix; the caller proves the baseline through the adapter, truncates,
    /// then re-runs recovery.
    TruncateUnpreparedTail { valid_bytes: u64 },
    /// Complete or quarantine the single unresolved prepared batch.
    /// `journal_valid_bytes` is the length of the journal's valid prefix: when
    /// the file is longer (an incomplete/corrupt tail after the valid
    /// prepared record), the adapter truncates the non-durable tail bytes
    /// before executing the resolution, so the sole commit append chains
    /// cleanly (§4.2: only complete records are durable).
    ResolvePrepared {
        journal_valid_bytes: u64,
        resolution: PreparedResolution,
        /// Every touched store with its recorded postimage hash: the adapter
        /// verifies each live store against it before the sole commit append
        /// (§6.1: "verify hashes/readback, then commit").
        verification_stores: Vec<StoreImage>,
    },
    /// Quarantine the whole world read-only. Never overwrite, clamp or guess.
    Quarantine { reason: QuarantineReason },
}

/// The inputs of one recovery decision (§6.1): the durable file images and
/// the live native-store probe. `probe` returns the canonical bytes of the
/// store's current durable contents, or `None` when the store is unreadable
/// or absent.
pub struct RecoveryInput<'a> {
    /// The raw bytes of `<world>/factuanti_sim.dat` (None = absent).
    pub snapshot_primary: Option<&'a [u8]>,
    /// The raw bytes of `<world>/factuanti_sim.dat.bak` (None = absent).
    pub snapshot_backup: Option<&'a [u8]>,
    /// The raw bytes of `<world>/factuanti_journal.log` (None = absent).
    pub journal: Option<&'a [u8]>,
    /// The engine's world-origin evidence.
    pub world_origin: WorldOrigin,
    /// The live native-store probe (canonical bytes per store class/key).
    pub probe: super::StoreProbe<'a>,
}

/// Validate + decode a snapshot record image.
fn load_snapshot(bytes: &[u8]) -> Result<LoadedSnapshot, PersistenceError> {
    let (header, payload) = parse_snapshot_record(bytes)?;
    let record_sha256 = bytes[bytes.len() - SHA256_LEN..]
        .try_into()
        .map_err(|_| PersistenceError::Truncated)?;
    Ok(LoadedSnapshot {
        snapshot_id: payload.snapshot_id,
        committed_through_batch: header.batch_id,
        next_intent_id: header.next_intent_id,
        record_sha256,
        manifest: payload.manifest,
        sections: payload.sections,
    })
}

/// Whether every store in the manifest matches the live durable native stores
/// (§4.5 backup rule): each entry's recorded hash must equal the domain-
/// separated hash of the probed canonical bytes.
fn baseline_matches(probe: super::StoreProbe, manifest: &DurableHashManifest) -> bool {
    manifest.entries.iter().all(|entry| {
        let Some(live) = probe(entry.store_class, &entry.key) else {
            return false;
        };
        match canonical_store_hash(entry.store_class, &live) {
            Ok(hash) => hash == entry.last_durable_hash,
            Err(_) => false,
        }
    })
}

/// Whether any valid committed journal record exists above `batch_id`
/// (§4.5/§6.1: a newer valid committed delta invalidates a backup fallback).
fn newer_committed_delta_exists(scan: &JournalScan, batch_id: u64) -> bool {
    scan.records
        .iter()
        .any(|r| r.header.record_type == RECORD_TYPE_COMMITTED && r.header.batch_id > batch_id)
}

/// A journal chain bound to "no snapshot yet": a fresh world whose first
/// checkpoint has not run (or crashed before it) holds an anchor with
/// `snapshot_id = 0` and a zero snapshot record hash. Such a chain is
/// self-contained — every committed delta lives in the journal — so recovery
/// adopts a virtual empty snapshot bound to the anchor and processes the
/// journal normally, instead of treating the missing snapshot file as loss.
/// Returns `None` when the journal is not a zero-bound clean chain.
fn zero_bound_virtual_snapshot(scan: &Option<JournalScan>) -> Option<LoadedSnapshot> {
    let scan = scan.as_ref()?;
    let anchor = scan.anchor.as_ref()?;
    let payload = JournalAnchor::from_canonical_bytes(&anchor.payload).ok()?;
    if payload.snapshot_id != 0 || payload.snapshot_record_sha256 != [0; SHA256_LEN] {
        return None;
    }
    Some(LoadedSnapshot {
        snapshot_id: 0,
        committed_through_batch: payload.committed_through_batch_id,
        next_intent_id: payload.next_intent_id,
        record_sha256: [0; SHA256_LEN],
        manifest: DurableHashManifest::new(),
        sections: Vec::new(),
    })
}

/// The decoded canonical sub-codecs of a prepared record.
struct PreparedParts {
    payload: PreparedPayload,
    delta: RustDelta,
    #[allow(dead_code)] // staged: F04 consumes the operation results.
    results: OperationResults,
    images: StoreImageList,
}

fn decode_prepared(record: &JournalRecordRef) -> Result<PreparedParts, PersistenceError> {
    let payload = PreparedPayload::from_canonical_bytes(&record.payload)?;
    let delta = RustDelta::from_canonical_bytes(&payload.rust_delta)?;
    let results = OperationResults::from_canonical_bytes(&payload.operation_results)?;
    let images = StoreImageList::from_canonical_bytes(&payload.store_images)?;
    Ok(PreparedParts {
        payload,
        delta,
        results,
        images,
    })
}

/// Compute the poststate manifest hash for a prepared batch (§4.6): the
/// baseline manifest with every touched store advanced to its postimage hash
/// (the engine save acknowledgement is whatever the baseline recorded; the
/// adapter refreshes it at commit).
pub fn poststate_manifest_hash(
    baseline: &DurableHashManifest,
    images: &StoreImageList,
) -> Result<[u8; SHA256_LEN], PersistenceError> {
    poststate_manifest(baseline, images)?.manifest_hash()
}

/// The poststate native manifest (§4.6): the baseline manifest with every
/// touched store advanced to its postimage hash. Shared by the recovery
/// engine and the batch boundary (the commit adopts it as the new baseline).
pub fn poststate_manifest(
    baseline: &DurableHashManifest,
    images: &StoreImageList,
) -> Result<DurableHashManifest, PersistenceError> {
    let mut poststate = baseline.clone();
    for image in &images.images {
        if let Some(entry) = poststate
            .entries
            .iter_mut()
            .find(|e| e.store_class == image.store_class && e.key == image.key)
        {
            entry.last_durable_hash = image.postimage_sha256;
        } else {
            // A touched store missing from the baseline manifest: append the
            // entry so the poststate manifest covers every touched store.
            poststate.entries.push(ManifestEntry {
                store_class: image.store_class,
                store_version: image.store_version,
                key: image.key.clone(),
                last_durable_hash: image.postimage_sha256,
                durable_save_id: 0,
            });
        }
    }
    Ok(poststate)
}

/// Replay the committed deltas above a snapshot's committed-through batch
/// (§6.1 row 1). Each batch's delta comes from its prepared record (the
/// committed record references it by hash); the delta bytes are verified
/// against the commit's `rust_delta_sha256` before acceptance, and the
/// prepared record's base plus the delta's own base must agree with the
/// snapshot being replayed onto (§4.3: "Every prepared record's
/// base_snapshot_id, Rust delta base, and anchor must agree" — a delta based
/// on another snapshot could never be applied consistently).
fn replay_committed_deltas(
    scan: &JournalScan,
    snapshot: &LoadedSnapshot,
) -> Result<(Vec<RustDelta>, u64), PersistenceError> {
    let above_batch = snapshot.committed_through_batch;
    let mut deltas = Vec::new();
    let mut next_intent_id = None;
    let mut batch_ids: Vec<u64> = scan
        .records
        .iter()
        .filter(|r| {
            r.header.record_type == RECORD_TYPE_COMMITTED && r.header.batch_id > above_batch
        })
        .map(|r| r.header.batch_id)
        .collect();
    batch_ids.sort_unstable();
    batch_ids.dedup();
    // §4.3 chain: each delta builds on the previous committed batch (the
    // snapshot's committed-through for the first) — a delta based on another
    // chain, or a gap in the batch sequence, is journal damage, never a
    // silent mis-apply.
    let mut expected_base = snapshot.committed_through_batch;
    for batch_id in batch_ids {
        let Some(prepared) = scan.prepared_for(batch_id) else {
            // A committed record without its prepared record: the delta
            // cannot be validated. Journal damage.
            return Err(PersistenceError::ChecksumMismatch);
        };
        let parts = decode_prepared(prepared)?;
        // §4.3 base agreement: the prepared record's header base and the
        // delta's own base must both match the replayed-onto snapshot, and
        // the delta's base batch must chain from the previous batch.
        if prepared.header.base_snapshot_id != snapshot.snapshot_id
            || parts.delta.base_snapshot_id != snapshot.snapshot_id
            || parts.delta.base_batch_id != expected_base
        {
            return Err(PersistenceError::ChecksumMismatch);
        }
        expected_base = batch_id;
        let delta_bytes = parts.payload.rust_delta.clone();
        let commit = CommitPayload::from_canonical_bytes(
            scan.committed_for(batch_id)
                .expect("batch id derived from committed records")
                .payload
                .as_slice(),
        )?;
        // The commit must reference the exact prepared record and delta.
        if commit.prepared_record_sha256 != prepared.record_sha256 {
            return Err(PersistenceError::ChecksumMismatch);
        }
        if commit.rust_delta_sha256 != sha256(&delta_bytes) {
            return Err(PersistenceError::ChecksumMismatch);
        }
        if commit.next_intent_id != prepared.header.next_intent_id {
            return Err(PersistenceError::ChecksumMismatch);
        }
        next_intent_id = Some(commit.next_intent_id);
        deltas.push(parts.delta);
    }
    Ok((deltas, next_intent_id.unwrap_or(0)))
}

/// Plan the recovery of one world state (§6.1). Pure: no mutation, no I/O —
/// the caller supplies the durable file images and the live probe.
pub fn plan_recovery(input: &RecoveryInput) -> RecoveryPlan {
    let probe = input.probe;
    let has_any_file = input.snapshot_primary.is_some()
        || input.snapshot_backup.is_some()
        || input.journal.is_some();

    // Row: no files at all.
    if !has_any_file {
        return match input.world_origin {
            WorldOrigin::ProvenNew => RecoveryPlan::FreshStart,
            WorldOrigin::Existing => RecoveryPlan::Quarantine {
                reason: QuarantineReason::LegacyWorldNoRustState,
            },
        };
    }

    // --- Resolve the snapshot candidate: primary, else qualifying backup,
    // else a zero-bound journal chain (virtual empty snapshot).
    let journal_scan: Option<JournalScan> = input.journal.map(scan_journal);
    let mut candidate: Option<LoadedSnapshot> = None;
    if let Some(bytes) = input.snapshot_primary {
        if let Ok(loaded) = load_snapshot(bytes) {
            candidate = Some(loaded);
        }
    }

    if candidate.is_none() {
        // Primary absent or invalid: try the backup under the §4.5 rule —
        // usable only when every baseline store matches AND no newer valid
        // committed journal delta exists.
        if let Some(backup_bytes) = input.snapshot_backup {
            if let Ok(loaded) = load_snapshot(backup_bytes) {
                if !baseline_matches(probe, &loaded.manifest) {
                    return RecoveryPlan::Quarantine {
                        reason: QuarantineReason::BackupBaselineMismatch,
                    };
                }
                let newer_delta = journal_scan
                    .as_ref()
                    .map(|scan| newer_committed_delta_exists(scan, loaded.committed_through_batch))
                    .unwrap_or(false);
                if newer_delta {
                    return RecoveryPlan::Quarantine {
                        reason: QuarantineReason::BackupNewerDeltaExists,
                    };
                }
                candidate = Some(loaded);
            }
        }
    }

    if candidate.is_none() {
        // No usable snapshot file: a zero-bound journal chain (a fresh world
        // before its first checkpoint) is self-contained — adopt a virtual
        // empty snapshot bound to the anchor and process the journal normally
        // (damaged tails, unresolved prepared records and committed replays
        // all keep their §6.1 semantics).
        match zero_bound_virtual_snapshot(&journal_scan) {
            Some(zero_bound) => candidate = Some(zero_bound),
            None => {
                return RecoveryPlan::Quarantine {
                    reason: QuarantineReason::SnapshotInvalid,
                };
            }
        }
    }
    let snapshot = candidate.expect("candidate resolved above");

    // --- Journal handling.
    if input.journal.is_none() {
        // Valid snapshot, no journal: load committed state, no deltas.
        let next_intent_id = snapshot.next_intent_id;
        return RecoveryPlan::LoadCommitted {
            snapshot,
            deltas: Vec::new(),
            next_intent_id,
        };
    }
    let journal_bytes = input.journal.expect("journal present");
    if journal_bytes.is_empty() {
        // A 0-byte journal file carries nothing: load committed state.
        let next_intent_id = snapshot.next_intent_id;
        return RecoveryPlan::LoadCommitted {
            snapshot,
            deltas: Vec::new(),
            next_intent_id,
        };
    }
    let scan = journal_scan.expect("journal bytes present");

    // A non-empty file with no valid record: either a fully dangling
    // unprepared tail (removable after the baseline verifies, §4.2) or
    // framing damage (quarantine — never guess).
    if scan.anchor.is_none() && scan.records.is_empty() {
        if matches!(scan.tail, JournalTail::Incomplete { .. })
            && baseline_matches(probe, &snapshot.manifest)
        {
            return RecoveryPlan::TruncateUnpreparedTail { valid_bytes: 0 };
        }
        return RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged,
        };
    }

    // The valid prefix ends at the last record the scanner accepted.
    let valid_bytes = scan
        .records
        .last()
        .map(|r| r.end)
        .or_else(|| scan.anchor.as_ref().map(|a| a.end))
        .unwrap_or(0);

    // --- Damaged tail (§4.2): incomplete or corrupt.
    if !matches!(scan.tail, JournalTail::Complete) || scan.anchor.is_none() {
        // The anchor must still bind to the resolved snapshot for anything
        // to be resolvable (§4.3); a damaged or mismatched anchor quarantines.
        let Some(anchor) = scan.anchor.as_ref() else {
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::JournalDamaged,
            };
        };
        let Ok(anchor_payload) = JournalAnchor::from_canonical_bytes(&anchor.payload) else {
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::JournalDamaged,
            };
        };
        if anchor_payload.snapshot_id != snapshot.snapshot_id
            || anchor_payload.committed_through_batch_id != snapshot.committed_through_batch
            || anchor_payload.snapshot_record_sha256 != snapshot.record_sha256
        {
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::JournalDamaged,
            };
        }
        return match scan.unresolved_prepared() {
            Some(prepared) => {
                // A valid prepared record exists: the damaged tail is at most
                // a partial commit marker ("no valid committed record"), not
                // automatic quarantine — run the §6.1 pre/post table with the
                // truncation point carried in the plan (§4.2: only complete
                // records are durable, so the adapter truncates the
                // non-durable tail before the sole commit append).
                resolve_unprepared(prepared, &snapshot, valid_bytes, probe)
            }
            None => {
                if matches!(scan.tail, JournalTail::Incomplete { .. })
                    && baseline_matches(probe, &snapshot.manifest)
                {
                    // No valid prepared record and the durable baseline
                    // verifies: the proven unprepared tail may be removed
                    // (§4.2).
                    RecoveryPlan::TruncateUnpreparedTail {
                        valid_bytes: match scan.tail {
                            JournalTail::Incomplete { offset, .. } => offset,
                            _ => unreachable!(),
                        },
                    }
                } else {
                    // Damaged in a way that prevents validation (or the
                    // baseline does not verify): backup/quarantine ladder —
                    // never guess.
                    RecoveryPlan::Quarantine {
                        reason: QuarantineReason::JournalDamaged,
                    }
                }
            }
        };
    }

    // --- Clean tail: the anchor must bind to the resolved snapshot.
    let anchor = scan.anchor.as_ref().expect("anchor validated");
    let anchor_payload = match JournalAnchor::from_canonical_bytes(&anchor.payload) {
        Ok(payload) => payload,
        Err(_) => {
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::JournalDamaged,
            }
        }
    };

    // The anchor must bind to the snapshot and repeat its header values
    // (§4.3): "Every prepared record's base_snapshot_id, Rust delta base, and
    // anchor must agree."
    if anchor_payload.snapshot_id != snapshot.snapshot_id
        || anchor_payload.committed_through_batch_id != snapshot.committed_through_batch
        || anchor_payload.snapshot_record_sha256 != snapshot.record_sha256
        || anchor_payload.next_intent_id != snapshot.next_intent_id
    {
        if anchor_payload.snapshot_id < snapshot.snapshot_id {
            // Older anchor + newer primary: the compaction-crash row (§6.1).
            // Finish the compaction only when coverage is provable: no
            // unresolved prepared record and every committed record covered
            // by the primary's committed-through batch.
            let unresolved = scan.unresolved_prepared();
            let all_covered = scan
                .records
                .iter()
                .all(|r| r.header.batch_id <= snapshot.committed_through_batch);
            if unresolved.is_none() && all_covered {
                let next_intent_id = snapshot.next_intent_id;
                return RecoveryPlan::FinishCompaction {
                    snapshot,
                    next_intent_id,
                };
            }
            // Coverage unprovable: a newer valid committed delta makes the
            // backup invalid too — quarantine rather than guess.
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::AnchorMismatchUnprovable,
            };
        }
        // A newer/mismatched anchor that is not the compaction case: the
        // journal references a snapshot state we cannot validate.
        return RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged,
        };
    }

    // --- Unresolved prepared record: the §6.1 pre/post table.
    if let Some(prepared) = scan.unresolved_prepared() {
        // Clean tail: no truncation needed (journal_valid_bytes = file size).
        return resolve_unprepared(prepared, &snapshot, valid_bytes, probe);
    }

    // --- Clean state: load the snapshot + replay committed deltas.
    let (deltas, replayed_next) = match replay_committed_deltas(&scan, &snapshot) {
        Ok(pair) => pair,
        Err(_) => {
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::JournalDamaged,
            }
        }
    };
    let next_intent_id = snapshot.next_intent_id.max(replayed_next);
    RecoveryPlan::LoadCommitted {
        snapshot,
        deltas,
        next_intent_id,
    }
}

/// The §6.1 pre/post table for one unresolved prepared record: probe every
/// touched store, then roll forward (all-pre/mixed) or commit only (all-post);
/// any neither/unreadable store quarantines the whole world. `journal_valid_bytes`
/// is the truncation point when the file carries a non-durable tail (§4.2).
fn resolve_unprepared(
    prepared: &JournalRecordRef,
    snapshot: &LoadedSnapshot,
    journal_valid_bytes: u64,
    probe: super::StoreProbe,
) -> RecoveryPlan {
    // The prepared record's Rust delta base must agree with the resolved
    // snapshot (§4.3): a delta based on another snapshot could never be
    // applied consistently.
    if prepared.header.base_snapshot_id != snapshot.snapshot_id {
        return RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged,
        };
    }
    let parts = match decode_prepared(prepared) {
        Ok(parts) => parts,
        Err(_) => {
            // The prepared record's payload failed validation: ladder.
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::PreparedPayloadInvalid,
            };
        }
    };
    let mut rollforward_stores = Vec::new();
    let mut all_post = true;
    for image in &parts.images.images {
        let verdict = match probe(image.store_class, &image.key) {
            None => StoreVerdict::Unreadable,
            Some(live) => match canonical_store_hash(image.store_class, &live) {
                Err(_) => StoreVerdict::Unreadable,
                Ok(hash) => {
                    if hash == image.preimage_sha256 {
                        StoreVerdict::MatchesPreimage
                    } else if hash == image.postimage_sha256 {
                        StoreVerdict::MatchesPostimage
                    } else {
                        StoreVerdict::Neither
                    }
                }
            },
        };
        match verdict {
            StoreVerdict::MatchesPostimage => {}
            StoreVerdict::MatchesPreimage => {
                all_post = false;
                rollforward_stores.push(image.clone());
            }
            StoreVerdict::Neither => {
                return RecoveryPlan::Quarantine {
                    reason: QuarantineReason::StoreNeitherImage,
                };
            }
            StoreVerdict::Unreadable => {
                return RecoveryPlan::Quarantine {
                    reason: QuarantineReason::StoreUnreadable,
                };
            }
        }
    }
    let poststate_hash = match poststate_manifest_hash(&parts.payload.manifest, &parts.images) {
        Ok(hash) => hash,
        Err(_) => {
            return RecoveryPlan::Quarantine {
                reason: QuarantineReason::PreparedPayloadInvalid,
            };
        }
    };
    let spec = PreparedCommitSpec {
        batch_id: prepared.header.batch_id,
        prepared_record_sha256: prepared.record_sha256,
        rust_delta: parts.delta,
        next_intent_id: prepared.header.next_intent_id,
        poststate_manifest_hash: poststate_hash,
    };
    if all_post {
        // Every touched store already matches its postimage: the native apply
        // is durable; commit only (no second native apply).
        RecoveryPlan::ResolvePrepared {
            journal_valid_bytes,
            resolution: PreparedResolution::CommitOnly { commit: spec },
            verification_stores: parts.images.images.clone(),
        }
    } else {
        // All-pre or mixed: roll forward only the preimage-matching stores,
        // verify, then commit (§6.1 rows 2–4).
        RecoveryPlan::ResolvePrepared {
            journal_valid_bytes,
            resolution: PreparedResolution::RollForward {
                stores: rollforward_stores,
                commit: spec,
            },
            verification_stores: parts.images.images.clone(),
        }
    }
}

#[cfg(test)]
mod tests;
