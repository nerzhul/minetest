// Journal record payloads (F08 §4.2/§4.6): the anchor (type 2), prepared
// (type 3) and committed (type 4) record payloads. Each is wrapped in the §4.2
// common record framing by the journal writer; this module owns the payload
// codecs. The anchor binds a journal chain to its exact snapshot; the prepared
// record carries the dry-run poststate (operation results, store images, Rust
// delta); the committed record is the sole commit/close marker.

use super::manifest::DurableHashManifest;
use super::{LeReader, LeWriter, PersistenceError, SHA256_LEN};

/// Journal anchor format version (§4.2).
pub const ANCHOR_VERSION: u32 = 1;

/// Fixed anchor payload length (§4.2): the sum of version (4), reserved (4),
/// snapshot_id (8), snapshot_record_sha256 (32), committed_through_batch_id
/// (8), next_intent_id (8) and native_manifest_hash (32).
pub const ANCHOR_PAYLOAD_LEN: usize = 4 + 4 + 8 + SHA256_LEN + 8 + 8 + SHA256_LEN;

/// The decoded journal anchor payload (§4.2).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct JournalAnchor {
    /// The snapshot ID this chain starts from.
    pub snapshot_id: u64,
    /// The exact snapshot record hash this anchor binds to.
    pub snapshot_record_sha256: [u8; SHA256_LEN],
    /// The snapshot's committed-through batch ID (repeated from its header).
    pub committed_through_batch_id: u64,
    /// The durable completed/replay high-water `next_intent_id` at the anchor.
    pub next_intent_id: u64,
    /// Hash of the snapshot's native baseline manifest (§4.5).
    pub native_manifest_hash: [u8; SHA256_LEN],
}

impl JournalAnchor {
    /// Encode the fixed anchor payload (§4.2), little-endian.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut w = LeWriter::new(ANCHOR_PAYLOAD_LEN);
        w.write_u32(ANCHOR_VERSION)?;
        w.write_u32(0)?; // reserved (§4.2)
        w.write_u64(self.snapshot_id)?;
        w.write_bytes(&self.snapshot_record_sha256)?;
        w.write_u64(self.committed_through_batch_id)?;
        w.write_u64(self.next_intent_id)?;
        w.write_bytes(&self.native_manifest_hash)?;
        Ok(w.into_inner())
    }

    /// Decode + validate the fixed anchor payload (§4.2).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        if bytes.len() != ANCHOR_PAYLOAD_LEN {
            return Err(PersistenceError::BadHeader);
        }
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != ANCHOR_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let _reserved = r.read_u32()?;
        let snapshot_id = r.read_u64()?;
        let snapshot_record_sha256 = r.read_array()?;
        let committed_through_batch_id = r.read_u64()?;
        let next_intent_id = r.read_u64()?;
        let native_manifest_hash = r.read_array()?;
        Ok(Self {
            snapshot_id,
            snapshot_record_sha256,
            committed_through_batch_id,
            next_intent_id,
            native_manifest_hash,
        })
    }
}

// === Committed record payload (§4.6) ========================================
//
// The committed record (type 4) is the sole commit/close marker: it references
// the exact prepared record and Rust delta by hash and repeats the batch id and
// `next_intent_id`. Its existence is valid only after every touched native
// postimage was durable and read back. `factory_batch_commit_locked` writes it
// before any in-memory close or stock-packet publication; no caller or recovery
// path appends a second record for that batch.

/// Committed record format version (§4.6).
pub const COMMIT_VERSION: u32 = 1;

/// Fixed committed payload length (§4.6): version (4), reserved (4), batch_id
/// (8), prepared_record_sha256 (32), rust_delta_sha256 (32), next_intent_id (8)
/// and poststate_manifest_hash (32).
pub const COMMIT_PAYLOAD_LEN: usize = 4 + 4 + 8 + SHA256_LEN + SHA256_LEN + 8 + SHA256_LEN;

/// The decoded committed record payload (§4.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommitPayload {
    /// The batch this commit closes.
    pub batch_id: u64,
    /// Hash of the exact prepared record this commit closes.
    pub prepared_record_sha256: [u8; SHA256_LEN],
    /// Hash of the Rust poststate delta that was prepared.
    pub rust_delta_sha256: [u8; SHA256_LEN],
    /// The durable completed/replay high-water `next_intent_id` at commit.
    pub next_intent_id: u64,
    /// Hash of the poststate native manifest after the batch applied.
    pub poststate_manifest_hash: [u8; SHA256_LEN],
}

impl CommitPayload {
    /// Encode the fixed committed payload (§4.6), little-endian.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut w = LeWriter::new(COMMIT_PAYLOAD_LEN);
        w.write_u32(COMMIT_VERSION)?;
        w.write_u32(0)?; // reserved (§4.6)
        w.write_u64(self.batch_id)?;
        w.write_bytes(&self.prepared_record_sha256)?;
        w.write_bytes(&self.rust_delta_sha256)?;
        w.write_u64(self.next_intent_id)?;
        w.write_bytes(&self.poststate_manifest_hash)?;
        Ok(w.into_inner())
    }

    /// Decode + validate the fixed committed payload (§4.6).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        if bytes.len() != COMMIT_PAYLOAD_LEN {
            return Err(PersistenceError::BadHeader);
        }
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != COMMIT_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let _reserved = r.read_u32()?;
        let batch_id = r.read_u64()?;
        let prepared_record_sha256 = r.read_array()?;
        let rust_delta_sha256 = r.read_array()?;
        let next_intent_id = r.read_u64()?;
        let poststate_manifest_hash = r.read_array()?;
        Ok(Self {
            batch_id,
            prepared_record_sha256,
            rust_delta_sha256,
            next_intent_id,
            poststate_manifest_hash,
        })
    }
}

// === Prepared record payload (§4.6) =========================================
//
// The prepared record (type 3) is atomically appended and fsynced BEFORE any
// native apply. It carries the dry-run poststate: the operation results, the
// verified native baseline manifest, each touched store's pre/postimage, and
// the complete touched Rust poststate delta. The rust_delta, operation_results
// and store_images sub-payloads are canonical bytes produced by the batch
// dry-run; this codec frames them with bounded lengths and decodes the manifest
// sub-payload as a §4.5 DurableHashManifest.

/// Prepared record format version (§4.6).
pub const PREPARED_VERSION: u32 = 1;

/// The prepared record payload (§4.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PreparedPayload {
    /// Number of operations in the batch.
    pub operation_count: u32,
    /// Number of touched native stores.
    pub store_count: u32,
    /// The verified native baseline manifest (§4.5).
    pub manifest: DurableHashManifest,
    /// Canonical complete touched Rust poststate delta (opaque canonical bytes).
    pub rust_delta: Vec<u8>,
    /// Canonical operation IDs/kinds/expected outcomes (opaque canonical bytes).
    pub operation_results: Vec<u8>,
    /// Canonical touched-store pre/postimages (opaque canonical bytes).
    pub store_images: Vec<u8>,
}

impl PreparedPayload {
    /// Encode the prepared payload (§4.6): a fixed header then the four
    /// length-prefixed canonical sub-payloads (rust delta, manifest, operation
    /// results, store images).
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let manifest_bytes = self.manifest.canonical_bytes()?;
        let rust_delta_bytes =
            u64::try_from(self.rust_delta.len()).map_err(|_| PersistenceError::BadCount)?;
        let manifest_len =
            u64::try_from(manifest_bytes.len()).map_err(|_| PersistenceError::BadCount)?;
        let operation_results_bytes =
            u64::try_from(self.operation_results.len()).map_err(|_| PersistenceError::BadCount)?;
        let store_images_bytes =
            u64::try_from(self.store_images.len()).map_err(|_| PersistenceError::BadCount)?;

        // version(4) + operation_count(4) + store_count(4) + reserved(4) +
        // four u64 lengths.
        let header_len: usize = 4 + 4 + 4 + 4 + 8 * 4;
        let total = header_len
            .checked_add(self.rust_delta.len())
            .and_then(|n| n.checked_add(manifest_bytes.len()))
            .and_then(|n| n.checked_add(self.operation_results.len()))
            .and_then(|n| n.checked_add(self.store_images.len()))
            .ok_or(PersistenceError::Overflow)?;

        let mut w = LeWriter::new(total);
        w.write_u32(PREPARED_VERSION)?;
        w.write_u32(self.operation_count)?;
        w.write_u32(self.store_count)?;
        w.write_u32(0)?; // reserved (§4.6)
        w.write_u64(rust_delta_bytes)?;
        w.write_u64(manifest_len)?;
        w.write_u64(operation_results_bytes)?;
        w.write_u64(store_images_bytes)?;
        w.write_bytes(&self.rust_delta)?;
        w.write_bytes(&manifest_bytes)?;
        w.write_bytes(&self.operation_results)?;
        w.write_bytes(&self.store_images)?;
        Ok(w.into_inner())
    }

    /// Decode + validate the prepared payload (§4.6): header version, then the
    /// four length-prefixed sub-payloads with bounds-checked lengths. The
    /// manifest sub-payload is decoded as a §4.5 manifest.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != PREPARED_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let operation_count = r.read_u32()?;
        let store_count = r.read_u32()?;
        let _reserved = r.read_u32()?;
        let rust_delta_bytes = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
        let manifest_bytes_len = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
        let operation_results_bytes = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
        let store_images_bytes = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);

        let rust_delta = r.read_vec(rust_delta_bytes)?;
        let manifest_slice = r.read_vec(manifest_bytes_len)?;
        let manifest = DurableHashManifest::from_canonical_bytes(&manifest_slice)?;
        let operation_results = r.read_vec(operation_results_bytes)?;
        let store_images = r.read_vec(store_images_bytes)?;

        Ok(Self {
            operation_count,
            store_count,
            manifest,
            rust_delta,
            operation_results,
            store_images,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> JournalAnchor {
        JournalAnchor {
            snapshot_id: 42,
            snapshot_record_sha256: [0xA1; SHA256_LEN],
            committed_through_batch_id: 7,
            next_intent_id: 11,
            native_manifest_hash: [0xB2; SHA256_LEN],
        }
    }

    #[test]
    fn anchor_round_trip() {
        let anchor = sample();
        let bytes = anchor.canonical_bytes().unwrap();
        assert_eq!(bytes.len(), ANCHOR_PAYLOAD_LEN);
        let decoded = JournalAnchor::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, anchor);
        assert_eq!(decoded.snapshot_id, 42);
        assert_eq!(decoded.next_intent_id, 11);
    }

    #[test]
    fn anchor_rejects_wrong_length() {
        let bytes = sample().canonical_bytes().unwrap();
        assert_eq!(
            JournalAnchor::from_canonical_bytes(&bytes[..bytes.len() - 1]),
            Err(PersistenceError::BadHeader)
        );
        assert_eq!(
            JournalAnchor::from_canonical_bytes(&[]),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn anchor_rejects_bad_version() {
        let mut bytes = sample().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            JournalAnchor::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    fn sample_commit() -> CommitPayload {
        CommitPayload {
            batch_id: 7,
            prepared_record_sha256: [0xC1; SHA256_LEN],
            rust_delta_sha256: [0xD2; SHA256_LEN],
            next_intent_id: 11,
            poststate_manifest_hash: [0xE3; SHA256_LEN],
        }
    }

    #[test]
    fn commit_round_trip() {
        let commit = sample_commit();
        let bytes = commit.canonical_bytes().unwrap();
        assert_eq!(bytes.len(), COMMIT_PAYLOAD_LEN);
        let decoded = CommitPayload::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, commit);
        assert_eq!(decoded.batch_id, 7);
        assert_eq!(decoded.next_intent_id, 11);
    }

    #[test]
    fn commit_rejects_wrong_length() {
        let bytes = sample_commit().canonical_bytes().unwrap();
        assert_eq!(
            CommitPayload::from_canonical_bytes(&bytes[..bytes.len() - 1]),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn commit_rejects_bad_version() {
        let mut bytes = sample_commit().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            CommitPayload::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    fn sample_prepared() -> PreparedPayload {
        PreparedPayload {
            operation_count: 3,
            store_count: 1,
            manifest: DurableHashManifest::new(),
            rust_delta: b"rust-delta-bytes".to_vec(),
            operation_results: b"op-results".to_vec(),
            store_images: b"store-images".to_vec(),
        }
    }

    #[test]
    fn prepared_round_trip() {
        let prepared = sample_prepared();
        let bytes = prepared.canonical_bytes().unwrap();
        let decoded = PreparedPayload::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.operation_count, 3);
        assert_eq!(decoded.store_count, 1);
        assert_eq!(decoded.rust_delta, b"rust-delta-bytes");
        assert_eq!(decoded.operation_results, b"op-results");
        assert_eq!(decoded.store_images, b"store-images");
        assert_eq!(decoded.manifest, DurableHashManifest::new());
    }

    #[test]
    fn prepared_rejects_bad_version() {
        let mut bytes = sample_prepared().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            PreparedPayload::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn prepared_rejects_truncated_subpayload() {
        let bytes = sample_prepared().canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 2];
        assert!(PreparedPayload::from_canonical_bytes(truncated).is_err());
    }
}
