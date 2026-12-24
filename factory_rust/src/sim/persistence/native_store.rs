// Native store canonicalization (F08 §4.4): the versioned, field-scoped
// canonical encoding of the engine-owned stores a batch touches — map blocks
// and player inventories — plus their domain-separated hashes.
//
// A native store is the smallest independently saveable/reloadable engine unit.
// Canonical forms hash LOGICAL FIELDS, never compressed file bytes, so hashes
// are stable and scoped. The C++ `NativePersistenceAdapter` supplies the live
// engine data; this module owns the canonical codec + hashing. No pointers,
// platform endianness, compression or timestamp fields enter a hash.
//
// Bounded LE codecs + typed errors throughout; counts are prevalidated against
// the remaining buffer before any allocation.

use super::{sha256_domain, LeReader, LeWriter, PersistenceError, SHA256_LEN};

/// Domain separators (§4.4): the same bytes hash differently per store class.
const MAP_DOMAIN: &[u8] = b"factuanti.native.map.v1\0";
const PLAYER_DOMAIN: &[u8] = b"factuanti.native.player.v1\0";

/// Canonical version for both native store classes (§4.4).
pub const STORE_VERSION: u32 = 1;

/// Generous writer cap for a single canonical store. Stores live inside a
/// snapshot (≤32 MiB, §4.1), so this is a safety net; the *reader* enforces the
/// tight per-entry bounds that matter when parsing untrusted bytes.
const STORE_CANONICAL_CAP: usize = 8 * 1024 * 1024;

/// Reject a count that cannot fit in the remaining buffer given a minimum
/// per-entry size, before allocating (checked, so an absurd count is `BadCount`).
fn prevalidate_count(
    count: usize,
    min_entry_bytes: usize,
    remaining: usize,
) -> Result<(), PersistenceError> {
    if min_entry_bytes == 0 {
        return Ok(());
    }
    let max_possible = remaining / min_entry_bytes;
    if count > max_possible {
        return Err(PersistenceError::BadCount);
    }
    Ok(())
}

// === Item metadata (§4.4) ===================================================
//
// A versioned sequence of key/value fields sorted by key, with explicit
// lengths. Values are opaque canonical bytes (no pointers/endianness/timestamps).

/// Canonical item metadata: a version + key-sorted fields (§4.4).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct ItemMetadata {
    pub version: u32,
    /// `(key, value)` pairs, sorted by key on encode.
    pub fields: Vec<(Vec<u8>, Vec<u8>)>,
}

impl ItemMetadata {
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut sorted = self.fields.clone();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        let mut w = LeWriter::new(STORE_CANONICAL_CAP);
        w.write_u32(self.version)?;
        let count = u32::try_from(sorted.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(count)?;
        for (key, value) in &sorted {
            let kl = u32::try_from(key.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(kl)?;
            w.write_bytes(key)?;
            let vl = u32::try_from(value.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(vl)?;
            w.write_bytes(value)?;
        }
        Ok(w.into_inner())
    }

    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        let count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        // Each field needs at least two u32 lengths (8 bytes).
        prevalidate_count(count, 8, r.remaining())?;
        let mut fields = Vec::with_capacity(count);
        for _ in 0..count {
            let kl = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let key = r.read_vec(kl)?;
            let vl = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let value = r.read_vec(vl)?;
            fields.push((key, value));
        }
        Ok(Self { version, fields })
    }
}

// === Map block store (§4.4) =================================================

/// A node in a map block: content id + param1/param2 (the reserved byte is
/// always zero and is not stored) (§4.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct MapNode {
    pub content_id: u32,
    pub param1: u8,
    pub param2: u8,
}

/// One inventory slot: index, item id, count, and canonical item metadata
/// (§4.4). Item ids/counts are `u32` on the wire.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySlot {
    pub slot_index: u32,
    pub item_id: u32,
    pub count: u32,
    pub item_metadata: ItemMetadata,
}

/// A named inventory list with its slots (§4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryList {
    pub name: Vec<u8>,
    pub slots: Vec<InventorySlot>,
}

/// A canonical map block store image (§4.4): nodes in deterministic engine
/// index order, metadata sorted by raw key, inventory lists sorted by name.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct MapBlockStore {
    pub version: u32,
    pub nodes: Vec<MapNode>,
    pub metadata: Vec<(Vec<u8>, Vec<u8>)>,
    pub inventory_lists: Vec<InventoryList>,
}

/// Minimum bytes a map node occupies: content_id(4) + param1(1) + param2(1) +
/// reserved(1).
const MAP_NODE_BYTES: usize = 7;
/// Minimum bytes an inventory slot occupies excluding item metadata:
/// slot_index(4) + item_id(4) + count(4).
const SLOT_FIXED_BYTES: usize = 12;
/// Minimum bytes a metadata/list entry occupies excluding its variable bytes:
/// two u32 length prefixes.
const ENTRY_LEN_BYTES: usize = 8;

impl MapBlockStore {
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut metadata = self.metadata.clone();
        metadata.sort_by(|a, b| a.0.cmp(&b.0));
        let mut lists = self.inventory_lists.clone();
        lists.sort_by(|a, b| a.name.cmp(&b.name));

        let mut w = LeWriter::new(STORE_CANONICAL_CAP);
        w.write_u32(self.version)?;
        let node_count = u32::try_from(self.nodes.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(node_count)?;
        for node in &self.nodes {
            w.write_u32(node.content_id)?;
            w.write_u8(node.param1)?;
            w.write_u8(node.param2)?;
            w.write_u8(0)?; // reserved (§4.4)
        }
        let meta_count = u32::try_from(metadata.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(meta_count)?;
        for (key, value) in &metadata {
            let kl = u32::try_from(key.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(kl)?;
            w.write_bytes(key)?;
            let vl = u32::try_from(value.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(vl)?;
            w.write_bytes(value)?;
        }
        let list_count = u32::try_from(lists.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(list_count)?;
        for list in &lists {
            let nl = u32::try_from(list.name.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(nl)?;
            w.write_bytes(&list.name)?;
            let slot_count =
                u32::try_from(list.slots.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(slot_count)?;
            let mut slots = list.slots.clone();
            slots.sort_by_key(|s| s.slot_index);
            for slot in &slots {
                w.write_u32(slot.slot_index)?;
                w.write_u32(slot.item_id)?;
                w.write_u32(slot.count)?;
                let meta = slot.item_metadata.canonical_bytes()?;
                let ml = u32::try_from(meta.len()).map_err(|_| PersistenceError::BadCount)?;
                w.write_u32(ml)?;
                w.write_bytes(&meta)?;
            }
        }
        Ok(w.into_inner())
    }

    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        let node_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(node_count, MAP_NODE_BYTES, r.remaining())?;
        let mut nodes = Vec::with_capacity(node_count);
        for _ in 0..node_count {
            let content_id = r.read_u32()?;
            let param1 = r.read_u8()?;
            let param2 = r.read_u8()?;
            let _reserved = r.read_u8()?;
            nodes.push(MapNode {
                content_id,
                param1,
                param2,
            });
        }

        let meta_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(meta_count, ENTRY_LEN_BYTES, r.remaining())?;
        let mut metadata = Vec::with_capacity(meta_count);
        for _ in 0..meta_count {
            let kl = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let key = r.read_vec(kl)?;
            let vl = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let value = r.read_vec(vl)?;
            metadata.push((key, value));
        }

        let list_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(list_count, ENTRY_LEN_BYTES, r.remaining())?;
        let mut lists = Vec::with_capacity(list_count);
        for _ in 0..list_count {
            let nl = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let name = r.read_vec(nl)?;
            let slot_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            // Each slot needs SLOT_FIXED_BYTES plus at least an empty item
            // metadata payload (version u32 + count u32 = 8).
            prevalidate_count(slot_count, SLOT_FIXED_BYTES + 8, r.remaining())?;
            let mut slots = Vec::with_capacity(slot_count);
            for _ in 0..slot_count {
                let slot_index = r.read_u32()?;
                let item_id = r.read_u32()?;
                let count = r.read_u32()?;
                let ml = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
                let meta = r.read_vec(ml)?;
                let item_metadata = ItemMetadata::from_canonical_bytes(&meta)?;
                slots.push(InventorySlot {
                    slot_index,
                    item_id,
                    count,
                    item_metadata,
                });
            }
            slots.sort_by_key(|s| s.slot_index);
            lists.push(InventoryList { name, slots });
        }

        Ok(Self {
            version,
            nodes,
            metadata,
            inventory_lists: lists,
        })
    }

    /// The domain-separated map hash (§4.4).
    pub fn map_hash(&self) -> Result<[u8; SHA256_LEN], PersistenceError> {
        Ok(sha256_domain(MAP_DOMAIN, &self.canonical_bytes()?))
    }
}

// === Player store (§4.4) ====================================================

/// A touched player inventory list: name, the full list size (layout change
/// detection) and only the touched slots (§4.4).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlayerList {
    pub name: Vec<u8>,
    pub list_size: u32,
    pub touched_slots: Vec<InventorySlot>,
}

/// A canonical player store image (§4.4): touched lists sorted by name, touched
/// slots in ascending index. Untouched slot contents are never hashed/encoded.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct PlayerStore {
    pub version: u32,
    pub touched_lists: Vec<PlayerList>,
}

impl PlayerStore {
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut lists = self.touched_lists.clone();
        lists.sort_by(|a, b| a.name.cmp(&b.name));

        let mut w = LeWriter::new(STORE_CANONICAL_CAP);
        w.write_u32(self.version)?;
        let list_count = u32::try_from(lists.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(list_count)?;
        for list in &lists {
            let nl = u32::try_from(list.name.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(nl)?;
            w.write_bytes(&list.name)?;
            w.write_u32(list.list_size)?;
            let slot_count =
                u32::try_from(list.touched_slots.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(slot_count)?;
            let mut slots = list.touched_slots.clone();
            slots.sort_by_key(|s| s.slot_index);
            for slot in &slots {
                w.write_u32(slot.slot_index)?;
                w.write_u32(slot.item_id)?;
                w.write_u32(slot.count)?;
                let meta = slot.item_metadata.canonical_bytes()?;
                let ml = u32::try_from(meta.len()).map_err(|_| PersistenceError::BadCount)?;
                w.write_u32(ml)?;
                w.write_bytes(&meta)?;
            }
        }
        Ok(w.into_inner())
    }

    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        let list_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        // Each list needs name_len(4) + list_size(4) + slot_count(4) minimum.
        prevalidate_count(list_count, 12, r.remaining())?;
        let mut lists = Vec::with_capacity(list_count);
        for _ in 0..list_count {
            let nl = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let name = r.read_vec(nl)?;
            let list_size = r.read_u32()?;
            let slot_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            prevalidate_count(slot_count, SLOT_FIXED_BYTES + 8, r.remaining())?;
            let mut slots = Vec::with_capacity(slot_count);
            for _ in 0..slot_count {
                let slot_index = r.read_u32()?;
                let item_id = r.read_u32()?;
                let count = r.read_u32()?;
                let ml = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
                let meta = r.read_vec(ml)?;
                let item_metadata = ItemMetadata::from_canonical_bytes(&meta)?;
                slots.push(InventorySlot {
                    slot_index,
                    item_id,
                    count,
                    item_metadata,
                });
            }
            slots.sort_by_key(|s| s.slot_index);
            lists.push(PlayerList {
                name,
                list_size,
                touched_slots: slots,
            });
        }

        Ok(Self {
            version,
            touched_lists: lists,
        })
    }

    /// The domain-separated player hash (§4.4).
    pub fn player_hash(&self) -> Result<[u8; SHA256_LEN], PersistenceError> {
        Ok(sha256_domain(PLAYER_DOMAIN, &self.canonical_bytes()?))
    }
}

#[cfg(test)]
mod tests {
    use super::super::sha256;
    use super::*;

    fn meta(fields: &[(&[u8], &[u8])]) -> ItemMetadata {
        ItemMetadata {
            version: 1,
            fields: fields
                .iter()
                .map(|(k, v)| (k.to_vec(), v.to_vec()))
                .collect(),
        }
    }

    fn slot(index: u32, item_id: u32, count: u32) -> InventorySlot {
        InventorySlot {
            slot_index: index,
            item_id,
            count,
            item_metadata: ItemMetadata::default(),
        }
    }

    #[test]
    fn item_metadata_round_trip_and_sorts() {
        let m = meta(&[(b"b", b"2"), (b"a", b"1")]);
        let bytes = m.canonical_bytes().unwrap();
        let decoded = ItemMetadata::from_canonical_bytes(&bytes).unwrap();
        // Sorted by key on encode.
        assert_eq!(decoded.fields[0].0, b"a");
        assert_eq!(decoded.fields[1].0, b"b");
        assert_eq!(decoded.version, 1);
    }

    #[test]
    fn item_metadata_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&1u32.to_le_bytes()); // version
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes()); // absurd count
        assert_eq!(
            ItemMetadata::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn map_block_round_trip_and_sorting() {
        let store = MapBlockStore {
            version: STORE_VERSION,
            nodes: vec![
                MapNode {
                    content_id: 10,
                    param1: 1,
                    param2: 2,
                },
                MapNode {
                    content_id: 20,
                    param1: 0,
                    param2: 0,
                },
            ],
            metadata: vec![
                (b"z".to_vec(), b"1".to_vec()),
                (b"a".to_vec(), b"2".to_vec()),
            ],
            inventory_lists: vec![InventoryList {
                name: b"main".to_vec(),
                slots: vec![slot(1, 5, 3), slot(0, 7, 1)],
            }],
        };
        let bytes = store.canonical_bytes().unwrap();
        let decoded = MapBlockStore::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.nodes.len(), 2);
        // Metadata sorted by key.
        assert_eq!(decoded.metadata[0].0, b"a");
        assert_eq!(decoded.metadata[1].0, b"z");
        // Slots sorted by index.
        assert_eq!(decoded.inventory_lists[0].slots[0].slot_index, 0);
        assert_eq!(decoded.inventory_lists[0].slots[1].slot_index, 1);
    }

    #[test]
    fn map_hash_is_domain_separated() {
        let store = MapBlockStore {
            version: STORE_VERSION,
            nodes: vec![MapNode {
                content_id: 1,
                param1: 0,
                param2: 0,
            }],
            metadata: vec![],
            inventory_lists: vec![],
        };
        let hash = store.map_hash().unwrap();
        let plain = sha256(&store.canonical_bytes().unwrap());
        assert_ne!(hash, plain, "map hash must be domain-separated");
        // And equals SHA256("factuanti.native.map.v1\0" || canonical).
        let mut prefixed = MAP_DOMAIN.to_vec();
        prefixed.extend_from_slice(&store.canonical_bytes().unwrap());
        assert_eq!(hash, sha256(&prefixed));
    }

    #[test]
    fn player_round_trip_and_hash_separation() {
        let store = PlayerStore {
            version: STORE_VERSION,
            touched_lists: vec![PlayerList {
                name: b"main".to_vec(),
                list_size: 32,
                touched_slots: vec![slot(3, 9, 2), slot(0, 4, 1)],
            }],
        };
        let bytes = store.canonical_bytes().unwrap();
        let decoded = PlayerStore::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.touched_lists[0].list_size, 32);
        assert_eq!(decoded.touched_lists[0].touched_slots[0].slot_index, 0);

        let hash = store.player_hash().unwrap();
        let plain = sha256(&bytes);
        assert_ne!(hash, plain, "player hash must be domain-separated");
        // Map and player hashes of the same bytes differ (domain separation).
        assert_ne!(
            hash,
            sha256_domain(MAP_DOMAIN, &bytes),
            "map and player domains must differ"
        );
    }

    #[test]
    fn map_block_rejects_truncated_nodes() {
        let store = MapBlockStore {
            version: STORE_VERSION,
            nodes: vec![MapNode {
                content_id: 1,
                param1: 0,
                param2: 0,
            }],
            metadata: vec![],
            inventory_lists: vec![],
        };
        let bytes = store.canonical_bytes().unwrap();
        // Chop into the node list.
        let truncated = &bytes[..bytes.len() - 4];
        assert!(MapBlockStore::from_canonical_bytes(truncated).is_err());
    }
}
