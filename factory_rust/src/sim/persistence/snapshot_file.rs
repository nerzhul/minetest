// Snapshot file record lifecycle (F08 §4.2/§4.3): build and parse the
// complete snapshot record — the §4.2 common framing (FACTSIM magic, type 1)
// wrapping the §4.3 snapshot payload.
//
// The snapshot header's `batch_id` is its committed-through batch ID, its
// `base_snapshot_id` is the previous snapshot ID (zero for the first), and the
// payload repeats its own `snapshot_id` (§4.3). The file holds one record;
// the atomic replacement lifecycle (temp → fsync → validated `.bak` rotation →
// rename → dir fsync, 32 MiB cap) lives in `snapshot.rs`.

use super::snapshot_payload::SnapshotPayload;
use super::{
    decode_record, encode_record, PersistenceError, RecordHeader, FORMAT_VERSION, MAGIC_SNAPSHOT,
    RECORD_HEADER_LEN, RECORD_TYPE_SNAPSHOT, SHA256_LEN,
};

/// The logical header fields of a snapshot record (§4.2/§4.3).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SnapshotContext {
    /// The committed-through batch ID (the snapshot's header `batch_id`).
    pub committed_through_batch: u64,
    /// The durable `next_intent_id` high-water at snapshot time.
    pub next_intent_id: u64,
    /// The previous snapshot ID; zero for the first snapshot.
    pub base_snapshot_id: u64,
    /// The prior record's trailer hash; zero for the first record in a file.
    pub previous_record_sha256: [u8; SHA256_LEN],
}

/// Build the complete snapshot record: §4.2 framing + §4.3 payload (§4.3).
///
/// The payload's `snapshot_id` must be strictly greater than the context's
/// `base_snapshot_id` (snapshot IDs are monotonically increasing, allocated by
/// Rust; the first snapshot is ID 1 with base 0).
pub fn build_snapshot_record(
    payload: &SnapshotPayload,
    ctx: &SnapshotContext,
) -> Result<Vec<u8>, PersistenceError> {
    if payload.snapshot_id == 0 || payload.snapshot_id <= ctx.base_snapshot_id {
        // Monotonic snapshot IDs (§4.3): zero is the "no snapshot" sentinel.
        return Err(PersistenceError::BadHeader);
    }
    let body = payload.canonical_bytes()?;
    let header = RecordHeader {
        magic: MAGIC_SNAPSHOT,
        format_version: FORMAT_VERSION,
        record_type: RECORD_TYPE_SNAPSHOT,
        header_bytes: RECORD_HEADER_LEN as u64,
        payload_bytes: body.len() as u64,
        batch_id: ctx.committed_through_batch,
        generation: 0,
        next_intent_id: ctx.next_intent_id,
        base_snapshot_id: ctx.base_snapshot_id,
        previous_record_sha256: ctx.previous_record_sha256,
        payload_sha256: [0; SHA256_LEN],
    };
    encode_record(&header, &body)
}

/// Parse + validate a complete snapshot record (§4.2 framing + §4.3 payload).
/// Returns the header and the decoded payload.
pub fn parse_snapshot_record(
    bytes: &[u8],
) -> Result<(RecordHeader, SnapshotPayload), PersistenceError> {
    let (header, body) = decode_record(bytes)?;
    if header.magic != MAGIC_SNAPSHOT {
        return Err(PersistenceError::BadMagic);
    }
    if header.record_type != RECORD_TYPE_SNAPSHOT {
        return Err(PersistenceError::BadHeader);
    }
    let payload = SnapshotPayload::from_canonical_bytes(&body)?;
    // The payload repeats its own snapshot_id; it must agree with the
    // monotonicity rule against the header's base (§4.3).
    if payload.snapshot_id == 0 || payload.snapshot_id <= header.base_snapshot_id {
        return Err(PersistenceError::BadHeader);
    }
    Ok((header, payload))
}

#[cfg(test)]
mod tests {
    use super::super::manifest::DurableHashManifest;
    use super::super::snapshot_payload::SectionData;
    use super::*;

    fn sample_payload(snapshot_id: u64) -> SnapshotPayload {
        SnapshotPayload {
            snapshot_id,
            manifest: DurableHashManifest::new(),
            sections: vec![SectionData {
                section_id: 1,
                version: 1,
                bytes: vec![7; 16],
            }],
        }
    }

    #[test]
    fn snapshot_record_round_trip() {
        let payload = sample_payload(1);
        let ctx = SnapshotContext {
            committed_through_batch: 42,
            next_intent_id: 9,
            base_snapshot_id: 0,
            previous_record_sha256: [0; SHA256_LEN],
        };
        let record = build_snapshot_record(&payload, &ctx).unwrap();
        let (header, decoded) = parse_snapshot_record(&record).unwrap();
        assert_eq!(header.magic, MAGIC_SNAPSHOT);
        assert_eq!(header.record_type, RECORD_TYPE_SNAPSHOT);
        assert_eq!(header.batch_id, 42);
        assert_eq!(header.next_intent_id, 9);
        assert_eq!(header.base_snapshot_id, 0);
        assert_eq!(decoded.snapshot_id, 1);
        assert_eq!(decoded.sections.len(), 1);
        // Re-encoding the decoded payload is byte-identical (canonical).
        let rebuilt = build_snapshot_record(&decoded, &ctx).unwrap();
        assert_eq!(rebuilt, record);
    }

    #[test]
    fn chained_snapshots_carry_previous_record_hash() {
        let ctx1 = SnapshotContext {
            committed_through_batch: 1,
            next_intent_id: 0,
            base_snapshot_id: 0,
            previous_record_sha256: [0; SHA256_LEN],
        };
        let record1 = build_snapshot_record(&sample_payload(1), &ctx1).unwrap();
        let first_hash = record1[record1.len() - SHA256_LEN..].try_into().unwrap();
        let ctx2 = SnapshotContext {
            committed_through_batch: 5,
            next_intent_id: 2,
            base_snapshot_id: 1,
            previous_record_sha256: first_hash,
        };
        let record2 = build_snapshot_record(&sample_payload(2), &ctx2).unwrap();
        let (header, _) = parse_snapshot_record(&record2).unwrap();
        assert_eq!(header.previous_record_sha256, first_hash);
        assert_eq!(header.base_snapshot_id, 1);
    }

    #[test]
    fn rejects_non_monotonic_snapshot_id() {
        // A payload ID at or below the base is rejected (zero is the
        // "no snapshot" sentinel).
        let payload = sample_payload(0);
        let ctx = SnapshotContext {
            committed_through_batch: 0,
            next_intent_id: 0,
            base_snapshot_id: 0,
            previous_record_sha256: [0; SHA256_LEN],
        };
        assert_eq!(
            build_snapshot_record(&payload, &ctx),
            Err(PersistenceError::BadHeader)
        );

        let payload = sample_payload(2);
        let ctx = SnapshotContext {
            committed_through_batch: 0,
            next_intent_id: 0,
            base_snapshot_id: 2, // base not below the new ID
            previous_record_sha256: [0; SHA256_LEN],
        };
        assert_eq!(
            build_snapshot_record(&payload, &ctx),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn rejects_wrong_magic_and_type() {
        let payload = sample_payload(1);
        let ctx = SnapshotContext {
            committed_through_batch: 0,
            next_intent_id: 0,
            base_snapshot_id: 0,
            previous_record_sha256: [0; SHA256_LEN],
        };
        let record = build_snapshot_record(&payload, &ctx).unwrap();
        // Corrupt the magic.
        let mut bad_magic = record.clone();
        bad_magic[0] = b'X';
        assert_eq!(
            parse_snapshot_record(&bad_magic),
            Err(PersistenceError::ChecksumMismatch)
        ); // framing hash catches it first
           // Corrupt the record type while keeping hashes consistent: rebuild
           // with a journal type under the snapshot framing rules.
        let body = payload.canonical_bytes().unwrap();
        let header = RecordHeader {
            magic: MAGIC_SNAPSHOT,
            format_version: FORMAT_VERSION,
            record_type: 99,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: body.len() as u64,
            batch_id: 0,
            generation: 0,
            next_intent_id: 0,
            base_snapshot_id: 0,
            previous_record_sha256: [0; SHA256_LEN],
            payload_sha256: [0; SHA256_LEN],
        };
        let weird = encode_record(&header, &body).unwrap();
        assert_eq!(
            parse_snapshot_record(&weird),
            Err(PersistenceError::BadHeader)
        );
    }
}
