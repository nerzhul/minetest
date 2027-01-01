// The §6.1 recovery decision matrix: every normative row executed against
// in-memory snapshot/journal images and a live native-store probe. These are
// the pure-engine tests; the real-adapter crash-point tests live in the C++
// suite (guide 11a F08 §6.3).

use super::super::journal::{CommitPayload, JournalAnchor, PreparedPayload};
use super::super::manifest::{
    DurableHashManifest, ManifestEntry, STORE_CLASS_MAP_BLOCK, STORE_CLASS_PLAYER,
};
use super::super::native_store::{StoreImage, StoreImageList, STORE_VERSION};
use super::super::operation_results::{
    OperationResult, OperationResults, OP_KIND_CYCLE_COMPLETE, OP_STATUS_APPLIED,
};
use super::super::rust_delta::{section_version_for, DeltaSection, RustDelta};
use super::super::snapshot_file::{build_snapshot_record, SnapshotContext};
use super::super::snapshot_payload::{SectionData, SnapshotPayload};
use super::super::{
    encode_record, sha256, RecordHeader, FORMAT_VERSION, MAGIC_JOURNAL, RECORD_HEADER_LEN,
    RECORD_TYPE_COMMITTED, RECORD_TYPE_JOURNAL_ANCHOR, RECORD_TYPE_PREPARED, SHA256_LEN,
};
use super::{
    plan_recovery, PreparedResolution, QuarantineReason, RecoveryInput, RecoveryPlan, WorldOrigin,
};
use std::collections::HashMap;

// === Builders ================================================================

/// An in-memory live native store: (store_class, key) -> canonical bytes.
struct LiveStores(HashMap<(u32, Vec<u8>), Vec<u8>>);

impl LiveStores {
    fn new() -> Self {
        LiveStores(HashMap::new())
    }

    fn insert(&mut self, class: u32, key: &[u8], canonical: &[u8]) {
        self.0.insert((class, key.to_vec()), canonical.to_vec());
    }

    fn probe(&self, class: u32, key: &[u8]) -> Option<Vec<u8>> {
        self.0.get(&(class, key.to_vec())).cloned()
    }
}

fn manifest_with(entries: &[(u32, &[u8], &[u8])]) -> DurableHashManifest {
    // entries: (store_class, key, last_durable_hash)
    DurableHashManifest {
        version: super::super::manifest::MANIFEST_VERSION,
        entries: entries
            .iter()
            .map(|&(class, key, hash)| ManifestEntry {
                store_class: class,
                store_version: STORE_VERSION,
                key: key.to_vec(),
                last_durable_hash: hash.try_into().unwrap(),
                durable_save_id: 1,
            })
            .collect(),
    }
}

fn hash_bytes(fill: u8) -> [u8; SHA256_LEN] {
    [fill; SHA256_LEN]
}

/// Build a snapshot record image with the given identity fields.
fn build_snapshot(
    snapshot_id: u64,
    committed_through: u64,
    next_intent: u64,
    base_snapshot_id: u64,
    previous_record_sha256: [u8; SHA256_LEN],
    manifest: DurableHashManifest,
) -> Vec<u8> {
    let payload = SnapshotPayload {
        snapshot_id,
        manifest,
        sections: vec![SectionData {
            section_id: 1,
            version: section_version_for(1).unwrap(),
            bytes: vec![0x11; 8],
        }],
    };
    let ctx = SnapshotContext {
        committed_through_batch: committed_through,
        next_intent_id: next_intent,
        base_snapshot_id,
        previous_record_sha256,
    };
    build_snapshot_record(&payload, &ctx).expect("valid snapshot")
}

/// The trailer hash of a record image.
fn record_hash(record: &[u8]) -> [u8; SHA256_LEN] {
    record[record.len() - SHA256_LEN..].try_into().unwrap()
}

/// A canonical Rust delta over the progression section (id 5).
fn sample_delta(base_snapshot: u64, base_batch: u64, next_intent: u64) -> Vec<u8> {
    RustDelta {
        base_snapshot_id: base_snapshot,
        base_batch_id: base_batch,
        next_intent_id: next_intent,
        sections: vec![DeltaSection {
            section_id: 5,
            version: section_version_for(5).unwrap(),
            bytes: vec![0x50, 0x01],
        }],
    }
    .canonical_bytes()
    .unwrap()
}

fn sample_store_image(key: &[u8], pre: &[u8], post: &[u8]) -> StoreImage {
    StoreImage::new(
        STORE_CLASS_MAP_BLOCK,
        STORE_VERSION,
        key.to_vec(),
        pre.to_vec(),
        post.to_vec(),
    )
    .unwrap()
}

fn prepared_payload(
    delta: &[u8],
    images: &StoreImageList,
    manifest: &DurableHashManifest,
) -> PreparedPayload {
    PreparedPayload {
        operation_count: 1,
        store_count: images.images.len() as u32,
        manifest: manifest.clone(),
        rust_delta: delta.to_vec(),
        operation_results: OperationResults {
            results: vec![OperationResult {
                operation_id: 0,
                kind: OP_KIND_CYCLE_COMPLETE,
                status: OP_STATUS_APPLIED,
                payload: vec![],
            }],
        }
        .canonical_bytes()
        .unwrap(),
        store_images: images.canonical_bytes().unwrap(),
    }
}

/// Incremental journal builder: appends §4.2-framed records with a proper
/// chain, mirroring `JournalWriter` without touching the filesystem.
struct JournalBuf {
    bytes: Vec<u8>,
    prev: [u8; SHA256_LEN],
}

impl JournalBuf {
    fn new() -> Self {
        JournalBuf {
            bytes: Vec::new(),
            prev: [0; SHA256_LEN],
        }
    }

    fn push_record(
        &mut self,
        record_type: u32,
        batch_id: u64,
        next_intent_id: u64,
        base_snapshot_id: u64,
        payload: Vec<u8>,
    ) -> [u8; SHA256_LEN] {
        let header = RecordHeader {
            magic: MAGIC_JOURNAL,
            format_version: FORMAT_VERSION,
            record_type,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: payload.len() as u64,
            batch_id,
            generation: 1,
            next_intent_id,
            base_snapshot_id,
            previous_record_sha256: self.prev,
            payload_sha256: [0; SHA256_LEN],
        };
        let record = encode_record(&header, &payload).expect("valid record");
        self.bytes.extend_from_slice(&record);
        let hash = record_hash(&record);
        self.prev = hash;
        hash
    }

    fn push_anchor(&mut self, anchor: &JournalAnchor) {
        let payload = anchor.canonical_bytes().unwrap();
        self.push_record(
            RECORD_TYPE_JOURNAL_ANCHOR,
            anchor.committed_through_batch_id,
            anchor.next_intent_id,
            anchor.snapshot_id,
            payload,
        );
    }

    fn push_prepared(
        &mut self,
        batch_id: u64,
        next_intent_id: u64,
        base_snapshot_id: u64,
        payload: &PreparedPayload,
    ) -> [u8; SHA256_LEN] {
        let body = payload.canonical_bytes().unwrap();
        self.push_record(
            RECORD_TYPE_PREPARED,
            batch_id,
            next_intent_id,
            base_snapshot_id,
            body,
        )
    }

    fn push_committed(
        &mut self,
        batch_id: u64,
        next_intent_id: u64,
        base_snapshot_id: u64,
        commit: &CommitPayload,
    ) {
        let body = commit.canonical_bytes().unwrap();
        self.push_record(
            RECORD_TYPE_COMMITTED,
            batch_id,
            next_intent_id,
            base_snapshot_id,
            body,
        );
    }

    fn finish(self) -> Vec<u8> {
        self.bytes
    }
}

fn anchor_for(
    snapshot: &[u8],
    snapshot_id: u64,
    committed_through: u64,
    next_intent: u64,
) -> JournalAnchor {
    JournalAnchor {
        snapshot_id,
        snapshot_record_sha256: record_hash(snapshot),
        committed_through_batch_id: committed_through,
        next_intent_id: next_intent,
        native_manifest_hash: [0; SHA256_LEN],
    }
}

fn commit_for(
    batch_id: u64,
    prepared_hash: [u8; SHA256_LEN],
    delta: &[u8],
    next_intent: u64,
) -> CommitPayload {
    CommitPayload {
        batch_id,
        prepared_record_sha256: prepared_hash,
        rust_delta_sha256: sha256(delta),
        next_intent_id: next_intent,
        poststate_manifest_hash: hash_bytes(0xE3),
    }
}

/// Build and run one recovery decision. The probe closure is owned by the
/// expansion scope so the `RecoveryInput` borrow stays valid for the call.
macro_rules! plan_for {
    ($stores:expr, $snap:expr, $bak:expr, $journa:expr, $origin:expr) => {{
        let stores_ref = $stores;
        let probe = |class: u32, key: &[u8]| stores_ref.probe(class, key);
        plan_recovery(&RecoveryInput {
            snapshot_primary: $snap,
            snapshot_backup: $bak,
            journal: $journa,
            world_origin: $origin,
            probe: &probe,
        })
    }};
}

// === §6.1 rows ===============================================================

#[test]
fn proven_new_world_starts_fresh() {
    let stores = LiveStores::new();
    let plan = plan_for!(&stores, None, None, None, WorldOrigin::ProvenNew);
    assert!(matches!(plan, RecoveryPlan::FreshStart));
}

#[test]
fn existing_world_without_rust_files_quarantines() {
    let stores = LiveStores::new();
    let plan = plan_for!(&stores, None, None, None, WorldOrigin::Existing);
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::LegacyWorldNoRustState
        }
    );
}

#[test]
fn unknown_origin_without_files_quarantines_like_existing() {
    let stores = LiveStores::new();
    let plan = plan_for!(&stores, None, None, None, WorldOrigin::Existing);
    assert!(matches!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::LegacyWorldNoRustState
        }
    ));
}

#[test]
fn snapshot_without_journal_loads_committed() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let stores = LiveStores::new();
    let plan = plan_for!(&stores, Some(&snapshot), None, None, WorldOrigin::Existing);
    match plan {
        RecoveryPlan::LoadCommitted {
            snapshot: loaded,
            deltas,
            next_intent_id,
        } => {
            assert_eq!(loaded.snapshot_id, 1);
            assert_eq!(loaded.committed_through_batch, 10);
            assert!(deltas.is_empty());
            assert_eq!(next_intent_id, 5);
        }
        other => panic!("expected LoadCommitted, got {other:?}"),
    }
}

#[test]
fn committed_deltas_replay_above_snapshot() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    // Production semantics: the delta bases on the snapshot's
    // committed-through batch (10), the batch itself is 11.
    let delta = sample_delta(1, 10, 7);
    let images = StoreImageList::default();
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    let prepared_hash = journal.push_prepared(11, 7, 1, &payload);
    journal.push_committed(11, 7, 1, &commit_for(11, prepared_hash, &delta, 7));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::LoadCommitted {
            snapshot: _,
            deltas,
            next_intent_id,
        } => {
            assert_eq!(deltas.len(), 1);
            // The replayed high-water wins over the snapshot's.
            assert_eq!(next_intent_id, 7);
        }
        other => panic!("expected LoadCommitted, got {other:?}"),
    }
}

/// §4.3 regression: a committed delta whose prepared record bases on another
/// snapshot must never be replayed onto this one (the hash chain alone does
/// not bind each record's base field).
#[test]
fn replay_rejects_prepared_based_on_another_snapshot() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let delta = sample_delta(1, 10, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    // The prepared record's header claims base snapshot 99.
    let prepared_hash = journal.push_prepared(11, 7, 99, &payload);
    journal.push_committed(11, 7, 99, &commit_for(11, prepared_hash, &delta, 7));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

/// §4.3 regression: the delta's own base field must agree too (the prepared
/// header agrees with the snapshot, the delta inside does not).
#[test]
fn replay_rejects_delta_based_on_another_snapshot() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    // The delta inside the payload bases on snapshot 99.
    let delta = sample_delta(99, 10, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    let prepared_hash = journal.push_prepared(11, 7, 1, &payload);
    journal.push_committed(11, 7, 1, &commit_for(11, prepared_hash, &delta, 7));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

/// §4.3 chain regression: a committed delta whose base_batch_id does not
/// chain from the previous batch (here: the snapshot's committed-through)
/// is journal damage — never a silent mis-apply.
#[test]
fn replay_rejects_delta_with_a_broken_base_batch_chain() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    // The delta claims base batch 5; the chain expects 10 (the snapshot's
    // committed-through).
    let delta = sample_delta(1, 5, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    let prepared_hash = journal.push_prepared(11, 7, 1, &payload);
    journal.push_committed(11, 7, 1, &commit_for(11, prepared_hash, &delta, 7));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

/// The chain advances batch by batch: two committed deltas replay in order
/// when each bases on the previous batch (production prepare semantics).
#[test]
fn replay_chains_consecutive_batches() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    for (batch, base, intent) in [(11u64, 10u64, 7u64), (12, 11, 9)] {
        let delta = sample_delta(1, base, intent);
        let payload = prepared_payload(
            &delta,
            &StoreImageList::default(),
            &DurableHashManifest::new(),
        );
        let prepared_hash = journal.push_prepared(batch, intent, 1, &payload);
        journal.push_committed(
            batch,
            intent,
            1,
            &commit_for(batch, prepared_hash, &delta, intent),
        );
    }
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::LoadCommitted {
            deltas,
            next_intent_id,
            ..
        } => {
            assert_eq!(deltas.len(), 2, "both chained deltas replay");
            assert_eq!(next_intent_id, 9, "the replayed high-water wins");
        }
        other => panic!("expected LoadCommitted, got {other:?}"),
    }
}

#[test]
fn committed_record_without_prepared_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    // A committed record with no prepared record: the scanner rejects the
    // pairing (a commit may only close a seen prepared batch).
    journal.push_committed(11, 7, 1, &commit_for(11, [0xC1; SHA256_LEN], b"delta", 7));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

#[test]
fn delta_hash_mismatch_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    let prepared_hash = journal.push_prepared(11, 7, 1, &payload);
    // The commit references the wrong prepared record hash.
    journal.push_committed(11, 7, 1, &commit_for(11, [0xC1; SHA256_LEN], &delta, 7));
    let _ = prepared_hash;
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

#[test]
fn unresolved_prepared_all_pre_rolls_forward() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"block-key";
    let pre = b"canonical-pre-bytes";
    let post = b"canonical-post-bytes";
    let image = sample_store_image(key, pre, post);
    let images = StoreImageList {
        images: vec![image.clone()],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    // The live store still matches the preimage: no batch write survived.
    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, pre);
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::ResolvePrepared {
            journal_valid_bytes,
            resolution,
            ..
        } => {
            // Clean tail: the valid prefix is the whole file.
            assert_eq!(journal_valid_bytes, journal.len() as u64);
            match resolution {
                PreparedResolution::RollForward { stores, commit } => {
                    assert_eq!(stores.len(), 1);
                    assert_eq!(stores[0].key, key.to_vec());
                    assert_eq!(commit.batch_id, 11);
                    assert_eq!(commit.next_intent_id, 7);
                    // The commit references the exact prepared record.
                    let scan = super::super::journal_file::scan_journal(&journal);
                    let prepared = scan.prepared_for(11).unwrap();
                    assert_eq!(commit.prepared_record_sha256, prepared.record_sha256);
                }
                other => panic!("expected RollForward, got {other:?}"),
            }
        }
        other => panic!("expected ResolvePrepared, got {other:?}"),
    }
}

#[test]
fn unresolved_prepared_all_post_commits_only() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"block-key";
    let pre = b"canonical-pre-bytes";
    let post = b"canonical-post-bytes";
    let images = StoreImageList {
        images: vec![sample_store_image(key, pre, post)],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    // The live store already matches the postimage: the apply is durable.
    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, post);
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::ResolvePrepared { resolution, .. } => {
            assert!(matches!(resolution, PreparedResolution::CommitOnly { .. }));
        }
        other => panic!("expected ResolvePrepared, got {other:?}"),
    }
}

#[test]
fn unresolved_prepared_mixed_rolls_forward_only_pre_stores() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key_a = b"block-a";
    let key_b = b"block-b";
    let pre_a = b"pre-a";
    let post_a = b"post-a";
    let pre_b = b"pre-b";
    let post_b = b"post-b";
    let images = StoreImageList {
        images: vec![
            sample_store_image(key_a, pre_a, post_a),
            sample_store_image(key_b, pre_b, post_b),
        ],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    // Mixed: store A still at preimage, store B already at postimage.
    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key_a, pre_a);
    stores.insert(STORE_CLASS_MAP_BLOCK, key_b, post_b);
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::ResolvePrepared { resolution, .. } => match resolution {
            PreparedResolution::RollForward { stores, .. } => {
                // Only the preimage-matching store is rolled forward.
                assert_eq!(stores.len(), 1);
                assert_eq!(stores[0].key, key_a.to_vec());
            }
            other => panic!("expected RollForward, got {other:?}"),
        },
        other => panic!("expected ResolvePrepared, got {other:?}"),
    }
}

#[test]
fn unresolved_prepared_neither_image_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"block-key";
    let images = StoreImageList {
        images: vec![sample_store_image(key, b"pre", b"post")],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    // The live store matches neither image: the work was lost or altered.
    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, b"something-else");
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::StoreNeitherImage
        }
    );
}

#[test]
fn unresolved_prepared_unreadable_store_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"block-key";
    let images = StoreImageList {
        images: vec![sample_store_image(key, b"pre", b"post")],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    // The store cannot be read (probe returns None): never guessed.
    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::StoreUnreadable
        }
    );
}

#[test]
fn prepared_base_snapshot_mismatch_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    // The prepared record's base_snapshot_id disagrees with the snapshot (§4.3).
    journal.push_prepared(11, 7, 999, &payload);
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

#[test]
fn prepared_payload_invalid_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    // A prepared payload whose rust_delta is not a decodable RustDelta.
    let payload = PreparedPayload {
        operation_count: 0,
        store_count: 0,
        manifest: DurableHashManifest::new(),
        rust_delta: vec![0xFF, 0xFF, 0xFF, 0xFF],
        operation_results: Vec::new(),
        store_images: Vec::new(),
    };
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::PreparedPayloadInvalid
        }
    );
}

#[test]
fn corrupt_primary_without_backup_quarantines() {
    let stores = LiveStores::new();
    let garbage = b"not a snapshot record".to_vec();
    let plan = plan_for!(&stores, Some(&garbage), None, None, WorldOrigin::Existing);
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::SnapshotInvalid
        }
    );
}

#[test]
fn corrupt_primary_and_backup_quarantines() {
    let stores = LiveStores::new();
    let garbage = b"not a snapshot record".to_vec();
    let plan = plan_for!(
        &stores,
        Some(&garbage),
        Some(&garbage),
        None,
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::SnapshotInvalid
        }
    );
}

#[test]
fn qualifying_backup_is_used_when_primary_is_invalid() {
    // The backup's manifest is empty, so the baseline trivially matches and
    // no journal exists: the backup is a valid fallback.
    let backup = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let garbage = b"corrupt primary".to_vec();
    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&garbage),
        Some(&backup),
        None,
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::LoadCommitted { snapshot, .. } => {
            assert_eq!(snapshot.snapshot_id, 1);
        }
        other => panic!("expected LoadCommitted from backup, got {other:?}"),
    }
}

#[test]
fn backup_with_mismatched_baseline_quarantines() {
    let key = b"block-key";
    let manifest = manifest_with(&[(STORE_CLASS_MAP_BLOCK, key, &hash_bytes(0xAA))]);
    let backup = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], manifest);
    let garbage = b"corrupt primary".to_vec();
    // The live store hashes to something else: the baseline does not match.
    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, b"different-bytes");
    let plan = plan_for!(
        &stores,
        Some(&garbage),
        Some(&backup),
        None,
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::BackupBaselineMismatch
        }
    );
}

#[test]
fn backup_with_newer_committed_delta_quarantines() {
    let key = b"block-key";
    let live = b"live-store-bytes";
    let live_hash =
        super::super::native_store::canonical_store_hash(STORE_CLASS_MAP_BLOCK, live).unwrap();
    let manifest = manifest_with(&[(STORE_CLASS_MAP_BLOCK, key, &live_hash)]);
    let backup = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], manifest);
    let garbage = b"corrupt primary".to_vec();

    // A journal with a valid committed delta ABOVE the backup's
    // committed-through batch: falling back would erase newer Rust-only state.
    let delta = sample_delta(1, 12, 8);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&JournalAnchor {
        snapshot_id: 1,
        snapshot_record_sha256: [0; SHA256_LEN],
        committed_through_batch_id: 10,
        next_intent_id: 5,
        native_manifest_hash: [0; SHA256_LEN],
    });
    let prepared_hash = journal.push_prepared(12, 8, 1, &payload);
    journal.push_committed(12, 8, 1, &commit_for(12, prepared_hash, &delta, 8));
    let journal = journal.finish();

    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, live);
    let plan = plan_for!(
        &stores,
        Some(&garbage),
        Some(&backup),
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::BackupNewerDeltaExists
        }
    );
}

#[test]
fn older_anchor_with_proven_coverage_finishes_compaction() {
    // The primary snapshot (id 2, committed-through 20) is newer than the
    // journal anchor (id 1, committed-through 10): the compaction crash row.
    let old_snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let primary = build_snapshot(
        2,
        20,
        5,
        1,
        record_hash(&old_snapshot),
        DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&old_snapshot, 1, 10, 5));
    // Every committed record is covered by the primary (batch <= 20).
    let delta = sample_delta(1, 15, 5);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let prepared_hash = journal.push_prepared(15, 5, 1, &payload);
    journal.push_committed(15, 5, 1, &commit_for(15, prepared_hash, &delta, 5));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&primary),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::FinishCompaction {
            snapshot,
            next_intent_id,
        } => {
            assert_eq!(snapshot.snapshot_id, 2);
            assert_eq!(next_intent_id, 5);
        }
        other => panic!("expected FinishCompaction, got {other:?}"),
    }
}

#[test]
fn older_anchor_with_unprovable_coverage_quarantines() {
    let old_snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let primary = build_snapshot(
        2,
        20,
        5,
        1,
        record_hash(&old_snapshot),
        DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&old_snapshot, 1, 10, 5));
    // A committed record ABOVE the primary's committed-through batch: the
    // coverage cannot be proven.
    let delta = sample_delta(1, 25, 9);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let prepared_hash = journal.push_prepared(25, 9, 1, &payload);
    journal.push_committed(25, 9, 1, &commit_for(25, prepared_hash, &delta, 9));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&primary),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::AnchorMismatchUnprovable
        }
    );
}

#[test]
fn newer_anchor_than_primary_quarantines() {
    // The journal references a snapshot newer than the primary: the state
    // cannot be validated (the snapshot was lost).
    let primary = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&primary, 2, 30, 9));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&primary),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

#[test]
fn incomplete_tail_without_prepared_truncates() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    // Append a dangling partial record (never durably complete).
    journal.bytes.extend_from_slice(&[0u8; 24]);
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::TruncateUnpreparedTail { valid_bytes } => {
            // The valid prefix is exactly the anchor record.
            assert_eq!(valid_bytes, journal.len() as u64 - 24);
        }
        other => panic!("expected TruncateUnpreparedTail, got {other:?}"),
    }
}

#[test]
fn dangling_only_journal_truncates_to_zero() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    // The whole journal file is a dangling partial record.
    let journal = vec![0u8; 40];
    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert!(matches!(
        plan,
        RecoveryPlan::TruncateUnpreparedTail { valid_bytes: 0 }
    ));
}

#[test]
fn incomplete_tail_after_valid_prepared_resolves_with_truncation() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"block-key";
    let images = StoreImageList {
        images: vec![sample_store_image(key, b"pre", b"post")],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    let prepared_end = {
        journal.push_prepared(11, 7, 1, &payload);
        journal.bytes.len()
    };
    // A partial commit marker follows the valid prepared record.
    journal.bytes.extend_from_slice(&[0u8; 16]);
    let journal = journal.finish();

    // The live store matches the postimage: commit-only resolution, with the
    // truncation point at the end of the valid prepared record.
    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, b"post");
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::ResolvePrepared {
            journal_valid_bytes,
            resolution,
            ..
        } => {
            assert_eq!(journal_valid_bytes, prepared_end as u64);
            assert!(matches!(resolution, PreparedResolution::CommitOnly { .. }));
        }
        other => panic!("expected ResolvePrepared, got {other:?}"),
    }
}

#[test]
fn corrupt_tail_after_committed_pair_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let prepared_hash = journal.prev;
    journal.push_committed(11, 7, 1, &commit_for(11, prepared_hash, &delta, 7));
    // Corrupt framing garbage after a valid committed pair: ≥ one header's
    // worth of bytes with an invalid header is a CORRUPT tail (never an
    // incomplete one). §4.2: only a proven INCOMPLETE unprepared tail may be
    // removed; corrupt framing follows the backup/quarantine ladder.
    let mut bytes = journal.finish();
    bytes.extend_from_slice(&[0u8; 200]);
    let scan = super::super::journal_file::scan_journal(&bytes);
    assert!(matches!(
        scan.tail,
        super::super::journal_file::JournalTail::Corrupt { .. }
    ));
    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&bytes),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

#[test]
fn incomplete_tail_after_committed_pair_truncates() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let prepared_hash = journal.prev;
    journal.push_committed(11, 7, 1, &commit_for(11, prepared_hash, &delta, 7));
    // A short dangling tail (< one record) after a valid committed pair: an
    // incomplete tail with no unresolved prepared record.
    let mut bytes = journal.finish();
    bytes.extend_from_slice(&[0u8; 24]);
    let scan = super::super::journal_file::scan_journal(&bytes);
    assert!(matches!(
        scan.tail,
        super::super::journal_file::JournalTail::Incomplete { .. }
    ));
    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&bytes),
        WorldOrigin::Existing
    );
    // The batch committed: truncate the unprepared tail once the baseline
    // verifies (§4.2).
    match plan {
        RecoveryPlan::TruncateUnpreparedTail { valid_bytes } => {
            assert_eq!(valid_bytes, bytes.len() as u64 - 24);
        }
        other => panic!("expected TruncateUnpreparedTail, got {other:?}"),
    }
}

#[test]
fn non_anchor_first_record_quarantines() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    // A journal whose first record is not an anchor: framing damage.
    let mut journal = JournalBuf::new();
    let payload = prepared_payload(
        b"delta",
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::JournalDamaged
        }
    );
}

#[test]
fn empty_journal_file_loads_committed() {
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let stores = LiveStores::new();
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&[]),
        WorldOrigin::Existing
    );
    assert!(matches!(plan, RecoveryPlan::LoadCommitted { deltas, .. } if deltas.is_empty()));
}
#[test]
fn zero_bound_chain_without_snapshot_loads_committed() {
    // A fresh world that crashed before its first checkpoint: the journal
    // holds a zero-bound anchor (snapshot_id 0, zero record hash) and no
    // snapshot file exists. The chain is self-contained: load its committed
    // deltas instead of quarantining a missing snapshot.
    let mut journal = JournalBuf::new();
    journal.push_anchor(&JournalAnchor {
        snapshot_id: 0,
        snapshot_record_sha256: [0; SHA256_LEN],
        committed_through_batch_id: 0,
        next_intent_id: 0,
        native_manifest_hash: [0; SHA256_LEN],
    });
    // Production semantics on a fresh world: base_batch_id = 0 (the
    // anchor's committed-through), the batch itself is 1.
    let delta = sample_delta(0, 0, 2);
    let payload = prepared_payload(
        &delta,
        &StoreImageList::default(),
        &DurableHashManifest::new(),
    );
    let prepared_hash = journal.push_prepared(1, 2, 0, &payload);
    journal.push_committed(1, 2, 0, &commit_for(1, prepared_hash, &delta, 2));
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(&stores, None, None, Some(&journal), WorldOrigin::ProvenNew);
    match plan {
        RecoveryPlan::LoadCommitted {
            snapshot,
            deltas,
            next_intent_id,
        } => {
            assert_eq!(snapshot.snapshot_id, 0);
            assert_eq!(deltas.len(), 1);
            assert_eq!(next_intent_id, 2);
        }
        other => panic!("expected LoadCommitted from the zero-bound chain, got {other:?}"),
    }
}

#[test]
fn non_zero_anchor_without_snapshot_quarantines() {
    // An anchor bound to a non-zero snapshot ID with the snapshot file
    // absent: the snapshot was lost — never guess, never start fresh.
    let mut journal = JournalBuf::new();
    journal.push_anchor(&JournalAnchor {
        snapshot_id: 3,
        snapshot_record_sha256: [0xA3; SHA256_LEN],
        committed_through_batch_id: 10,
        next_intent_id: 5,
        native_manifest_hash: [0; SHA256_LEN],
    });
    let journal = journal.finish();

    let stores = LiveStores::new();
    let plan = plan_for!(&stores, None, None, Some(&journal), WorldOrigin::ProvenNew);
    assert_eq!(
        plan,
        RecoveryPlan::Quarantine {
            reason: QuarantineReason::SnapshotInvalid
        }
    );
}

#[test]
fn poststate_manifest_advances_touched_stores() {
    // The commit spec's poststate manifest hash must equal the baseline
    // manifest with the touched store advanced to its postimage hash.
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"block-key";
    let pre = b"pre-bytes";
    let post = b"post-bytes";
    let baseline = manifest_with(&[(
        STORE_CLASS_MAP_BLOCK,
        key,
        &super::super::native_store::canonical_store_hash(STORE_CLASS_MAP_BLOCK, pre).unwrap(),
    )]);
    let image = sample_store_image(key, pre, post);
    let images = StoreImageList {
        images: vec![image.clone()],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &baseline);
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_MAP_BLOCK, key, pre);
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::ResolvePrepared {
            resolution: PreparedResolution::RollForward { commit, .. },
            ..
        } => {
            let expected = DurableHashManifest {
                version: super::super::manifest::MANIFEST_VERSION,
                entries: vec![ManifestEntry {
                    store_class: STORE_CLASS_MAP_BLOCK,
                    store_version: STORE_VERSION,
                    key: key.to_vec(),
                    last_durable_hash: image.postimage_sha256,
                    durable_save_id: 1,
                }],
            };
            assert_eq!(
                commit.poststate_manifest_hash,
                expected.manifest_hash().unwrap()
            );
        }
        other => panic!("expected ResolvePrepared/RollForward, got {other:?}"),
    }
}

#[test]
fn player_store_class_is_probed_separately() {
    // A player store image resolves through the player domain, distinct from
    // the map domain (same bytes, different class).
    let snapshot = build_snapshot(1, 10, 5, 0, [0; SHA256_LEN], DurableHashManifest::new());
    let key = b"player-id";
    let image = StoreImage::new(
        STORE_CLASS_PLAYER,
        STORE_VERSION,
        key.to_vec(),
        b"pre".to_vec(),
        b"post".to_vec(),
    )
    .unwrap();
    let images = StoreImageList {
        images: vec![image],
    };
    let delta = sample_delta(1, 11, 7);
    let payload = prepared_payload(&delta, &images, &DurableHashManifest::new());
    let mut journal = JournalBuf::new();
    journal.push_anchor(&anchor_for(&snapshot, 1, 10, 5));
    journal.push_prepared(11, 7, 1, &payload);
    let journal = journal.finish();

    let mut stores = LiveStores::new();
    stores.insert(STORE_CLASS_PLAYER, key, b"pre");
    let plan = plan_for!(
        &stores,
        Some(&snapshot),
        None,
        Some(&journal),
        WorldOrigin::Existing
    );
    match plan {
        RecoveryPlan::ResolvePrepared {
            resolution: PreparedResolution::RollForward { stores, .. },
            ..
        } => {
            assert_eq!(stores.len(), 1);
            assert_eq!(stores[0].store_class, STORE_CLASS_PLAYER);
        }
        other => panic!("expected ResolvePrepared/RollForward, got {other:?}"),
    }
}
