// Durable-hash manifest (F08 §4.5): the recovery metadata mapping every native
// store a snapshot/batch references to its canonical version and last verified
// durable hash. The adapter maintains this as recovery metadata, never as a
// second native authority.
//
// Canonical entries are sorted by `(store_class, key)` and the manifest hash is
// domain-separated (§4.4) so it never collides with map/player store hashes.
// Bounded LE codecs + typed errors throughout; no panic, no serde.

use super::{sha256_domain, LeReader, LeWriter, PersistenceError, SHA256_LEN};

/// Manifest format version (§4.5).
pub const MANIFEST_VERSION: u32 = 1;

/// Domain separator for the manifest hash (§4.4).
const MANIFEST_HASH_DOMAIN: &[u8] = b"factuanti.manifest.v1\0";

/// Store classes (§4.5): a map block or a player store.
pub const STORE_CLASS_MAP_BLOCK: u32 = 0;
pub const STORE_CLASS_PLAYER: u32 = 1;

/// Fixed per-entry bytes excluding the key: class(4) + version(4) + key_len(4)
/// + reserved(4) + hash(32) + save_id(8).
const ENTRY_FIXED_BYTES: usize = 4 + 4 + 4 + 4 + SHA256_LEN + 8;

/// One durable-hash manifest entry (§4.5).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ManifestEntry {
    /// 0 = map block, 1 = player (§4.5).
    pub store_class: u32,
    /// The canonical version of this store class.
    pub store_version: u32,
    /// The store key (map block position bytes, or the canonical player id).
    pub key: Vec<u8>,
    /// The last verified durable hash of the canonical store contents.
    pub last_durable_hash: [u8; SHA256_LEN],
    /// The engine save acknowledgement/sequence that produced the hash.
    pub durable_save_id: u64,
}

/// The durable-hash manifest (§4.5). Entries are sorted canonically on encode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct DurableHashManifest {
    pub version: u32,
    pub entries: Vec<ManifestEntry>,
}

impl DurableHashManifest {
    /// A fresh v1 manifest.
    pub fn new() -> Self {
        Self {
            version: MANIFEST_VERSION,
            entries: Vec::new(),
        }
    }

    /// Canonical bytes (§4.5): a v1 header then the entries sorted by
    /// `(store_class, key)`. The writer is bounded by the exact output size, so
    /// an oversized key or entry count is rejected rather than over-allocated.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut sorted = self.entries.clone();
        sorted.sort_by(|a, b| {
            a.store_class
                .cmp(&b.store_class)
                .then_with(|| a.key.cmp(&b.key))
        });

        // Exact upper bound: 8-byte header + each entry's fixed fields + key.
        let mut bound = 8usize;
        for entry in &sorted {
            bound = bound
                .checked_add(ENTRY_FIXED_BYTES)
                .and_then(|b| b.checked_add(entry.key.len()))
                .ok_or(PersistenceError::Overflow)?;
        }

        let mut w = LeWriter::new(bound);
        w.write_u32(self.version)?;
        let count = u32::try_from(sorted.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(count)?;
        for entry in &sorted {
            w.write_u32(entry.store_class)?;
            w.write_u32(entry.store_version)?;
            let key_len = u32::try_from(entry.key.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(key_len)?;
            w.write_u32(0)?; // reserved (§4.5)
            w.write_bytes(&entry.key)?;
            w.write_bytes(&entry.last_durable_hash)?;
            w.write_u64(entry.durable_save_id)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate canonical manifest bytes (§4.5). The entry count is
    /// prevalidated against the remaining buffer (each entry needs at least
    /// `ENTRY_FIXED_BYTES`), so an absurd count is rejected before allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != MANIFEST_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let entry_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        // Each entry occupies at least ENTRY_FIXED_BYTES; reject a count that
        // cannot fit before allocating.
        let max_possible = r.remaining() / ENTRY_FIXED_BYTES;
        if entry_count > max_possible {
            return Err(PersistenceError::BadCount);
        }
        let mut entries = Vec::with_capacity(entry_count);
        for _ in 0..entry_count {
            let store_class = r.read_u32()?;
            let store_version = r.read_u32()?;
            let key_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let _reserved = r.read_u32()?;
            let key = r.read_vec(key_len)?;
            let last_durable_hash = r.read_array()?;
            let durable_save_id = r.read_u64()?;
            entries.push(ManifestEntry {
                store_class,
                store_version,
                key,
                last_durable_hash,
                durable_save_id,
            });
        }
        Ok(Self { version, entries })
    }

    /// The domain-separated manifest hash (§4.4):
    /// `SHA256("factuanti.manifest.v1\0" || canonical_bytes)`.
    pub fn manifest_hash(&self) -> Result<[u8; SHA256_LEN], PersistenceError> {
        Ok(sha256_domain(
            MANIFEST_HASH_DOMAIN,
            &self.canonical_bytes()?,
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::super::sha256;
    use super::*;

    fn entry(class: u32, key: &[u8], hash: u8, save_id: u64) -> ManifestEntry {
        ManifestEntry {
            store_class: class,
            store_version: 1,
            key: key.to_vec(),
            last_durable_hash: [hash; SHA256_LEN],
            durable_save_id: save_id,
        }
    }

    #[test]
    fn empty_manifest_round_trips() {
        let manifest = DurableHashManifest::new();
        let bytes = manifest.canonical_bytes().unwrap();
        let decoded = DurableHashManifest::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, manifest);
        assert_eq!(decoded.version, MANIFEST_VERSION);
        assert!(decoded.entries.is_empty());
    }

    #[test]
    fn round_trip_preserves_entries() {
        let manifest = DurableHashManifest {
            version: MANIFEST_VERSION,
            entries: vec![
                entry(STORE_CLASS_MAP_BLOCK, b"\x01\x02\x03", 0xAA, 10),
                entry(STORE_CLASS_PLAYER, b"player-id", 0xBB, 11),
            ],
        };
        let bytes = manifest.canonical_bytes().unwrap();
        let decoded = DurableHashManifest::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.entries.len(), 2);
        assert_eq!(decoded.entries[0].store_class, STORE_CLASS_MAP_BLOCK);
        assert_eq!(decoded.entries[1].key, b"player-id");
        assert_eq!(decoded.entries[1].durable_save_id, 11);
    }

    #[test]
    fn canonical_bytes_sorts_entries() {
        // Deliberately unsorted: a player entry before a map-block entry, and
        // two map blocks out of key order.
        let manifest = DurableHashManifest {
            version: MANIFEST_VERSION,
            entries: vec![
                entry(STORE_CLASS_PLAYER, b"z", 1, 1),
                entry(STORE_CLASS_MAP_BLOCK, b"\x09", 2, 2),
                entry(STORE_CLASS_MAP_BLOCK, b"\x02", 3, 3),
            ],
        };
        let bytes = manifest.canonical_bytes().unwrap();
        let decoded = DurableHashManifest::from_canonical_bytes(&bytes).unwrap();
        // Sorted by (store_class, key): map blocks first (key 0x02 < 0x09),
        // then the player.
        assert_eq!(decoded.entries[0].store_class, STORE_CLASS_MAP_BLOCK);
        assert_eq!(decoded.entries[0].key, vec![0x02]);
        assert_eq!(decoded.entries[1].key, vec![0x09]);
        assert_eq!(decoded.entries[2].store_class, STORE_CLASS_PLAYER);
    }

    #[test]
    fn manifest_hash_is_domain_separated_and_deterministic() {
        let manifest = DurableHashManifest {
            version: MANIFEST_VERSION,
            entries: vec![entry(STORE_CLASS_MAP_BLOCK, b"key", 0xCD, 5)],
        };
        let hash = manifest.manifest_hash().unwrap();
        let again = manifest.manifest_hash().unwrap();
        assert_eq!(hash, again, "hash is deterministic");
        // Domain separation: differs from a plain hash of the canonical bytes.
        let plain = sha256(&manifest.canonical_bytes().unwrap());
        assert_ne!(hash, plain, "manifest hash must be domain-separated");
        // And equals SHA256(domain || canonical_bytes) (§4.4).
        let mut concatenated = MANIFEST_HASH_DOMAIN.to_vec();
        concatenated.extend_from_slice(&manifest.canonical_bytes().unwrap());
        assert_eq!(hash, sha256(&concatenated));
    }

    #[test]
    fn decode_rejects_bad_version() {
        let mut bytes = DurableHashManifest::new().canonical_bytes().unwrap();
        // Overwrite the version field with an unsupported value.
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            DurableHashManifest::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn decode_rejects_absurd_entry_count() {
        // A header claiming far more entries than the buffer can hold.
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&MANIFEST_VERSION.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes()); // absurd count
        assert_eq!(
            DurableHashManifest::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn decode_rejects_truncated_entry() {
        let manifest = DurableHashManifest {
            version: MANIFEST_VERSION,
            entries: vec![entry(STORE_CLASS_MAP_BLOCK, b"key", 0x11, 1)],
        };
        let bytes = manifest.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 4];
        assert!(DurableHashManifest::from_canonical_bytes(truncated).is_err());
    }
}
