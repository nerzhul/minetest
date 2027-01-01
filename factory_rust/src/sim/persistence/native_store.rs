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

/// Current canonical item-metadata layout version (§4.4). Version 0 remains
/// decodable: legacy producers still emit it (ItemMetadata::default()), and
/// rejecting it would make their store images unreadable. A future layout
/// bumps this constant and migrates the producers; anything newer than this
/// build knows is rejected (fail closed, never parsed as an older layout).
pub const ITEM_METADATA_VERSION: u32 = 1;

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
        if version > ITEM_METADATA_VERSION {
            return Err(PersistenceError::BadVersion);
        }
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
        if version != STORE_VERSION {
            // Fail closed: a newer layout must never parse as v1.
            return Err(PersistenceError::BadVersion);
        }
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
        if version != STORE_VERSION {
            // Fail closed: a newer layout must never parse as v1.
            return Err(PersistenceError::BadVersion);
        }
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

// === Journal store images (§4.6) =============================================
//
// A prepared record carries each touched store's canonical preimage/postimage
// bytes and their domain-separated hashes. These images are temporary recovery
// data, not a second authoritative inventory/deposit counter (§4.6).

/// The domain-separated hash of canonical store bytes for a store class
/// (§4.4): map blocks and player stores never collide. Unknown classes are a
/// typed error, never a fabricated hash.
pub fn canonical_store_hash(
    store_class: u32,
    canonical_bytes: &[u8],
) -> Result<[u8; SHA256_LEN], PersistenceError> {
    match store_class {
        super::manifest::STORE_CLASS_MAP_BLOCK => Ok(sha256_domain(MAP_DOMAIN, canonical_bytes)),
        super::manifest::STORE_CLASS_PLAYER => Ok(sha256_domain(PLAYER_DOMAIN, canonical_bytes)),
        _ => Err(PersistenceError::BadHeader),
    }
}

/// Fixed bytes per store-image entry header: class(4) + version(4) +
/// key_len(4) + reserved(4) + preimage_len(8) + postimage_len(8) +
/// preimage_sha256(32) + postimage_sha256(32).
const STORE_IMAGE_FIXED_BYTES: usize = 4 + 4 + 4 + 4 + 8 + 8 + SHA256_LEN + SHA256_LEN;

/// One touched store's canonical pre/postimage pair (§4.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoreImage {
    /// 0 = map block, 1 = player (§4.5).
    pub store_class: u32,
    /// The canonical version of this store class.
    pub store_version: u32,
    /// The store key (map block position bytes, or the canonical player id).
    pub key: Vec<u8>,
    /// Canonical preimage bytes (state before the batch).
    pub preimage: Vec<u8>,
    /// Canonical postimage bytes (state the batch produces).
    pub postimage: Vec<u8>,
    /// Domain-separated hash of the preimage.
    pub preimage_sha256: [u8; SHA256_LEN],
    /// Domain-separated hash of the postimage.
    pub postimage_sha256: [u8; SHA256_LEN],
}

impl StoreImage {
    /// Build an image entry from canonical bytes, computing the
    /// domain-separated hashes (§4.4).
    pub fn new(
        store_class: u32,
        store_version: u32,
        key: Vec<u8>,
        preimage: Vec<u8>,
        postimage: Vec<u8>,
    ) -> Result<Self, PersistenceError> {
        Ok(Self {
            store_class,
            store_version,
            key,
            preimage_sha256: canonical_store_hash(store_class, &preimage)?,
            postimage_sha256: canonical_store_hash(store_class, &postimage)?,
            preimage,
            postimage,
        })
    }
}

/// The canonical store-image list of a prepared payload (§4.6). Entries are
/// sorted by `(store_class, key)` on encode for deterministic bytes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct StoreImageList {
    pub images: Vec<StoreImage>,
}

impl StoreImageList {
    /// Encode the store-image list (§4.6): a count then the sorted entries.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut sorted = self.images.clone();
        sorted.sort_by(|a, b| {
            a.store_class
                .cmp(&b.store_class)
                .then_with(|| a.key.cmp(&b.key))
        });
        let mut bound = 4usize; // count
        for image in &sorted {
            bound = bound
                .checked_add(STORE_IMAGE_FIXED_BYTES)
                .and_then(|n| n.checked_add(image.key.len()))
                .and_then(|n| n.checked_add(image.preimage.len()))
                .and_then(|n| n.checked_add(image.postimage.len()))
                .ok_or(PersistenceError::Overflow)?;
        }
        let mut w = LeWriter::new(bound);
        let count = u32::try_from(sorted.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(count)?;
        for image in &sorted {
            w.write_u32(image.store_class)?;
            w.write_u32(image.store_version)?;
            let key_len = u32::try_from(image.key.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(key_len)?;
            w.write_u32(0)?; // reserved (§4.6)
            w.write_bytes(&image.key)?;
            let pre_len =
                u64::try_from(image.preimage.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u64(pre_len)?;
            let post_len =
                u64::try_from(image.postimage.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u64(post_len)?;
            w.write_bytes(&image.preimage_sha256)?;
            w.write_bytes(&image.postimage_sha256)?;
            w.write_bytes(&image.preimage)?;
            w.write_bytes(&image.postimage)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the store-image list (§4.6). The entry count is
    /// prevalidated against the remaining buffer before allocation; hashes are
    /// re-derived from the bytes and must match (tamper detection).
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        prevalidate_count(count, STORE_IMAGE_FIXED_BYTES, r.remaining())?;
        let mut images = Vec::with_capacity(count);
        for _ in 0..count {
            let store_class = r.read_u32()?;
            let store_version = r.read_u32()?;
            if store_version != STORE_VERSION {
                // Fail closed: a newer store layout must never parse as v1.
                return Err(PersistenceError::BadVersion);
            }
            let key_len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let _reserved = r.read_u32()?;
            let key = r.read_vec(key_len)?;
            let pre_len = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
            let post_len = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
            let preimage_sha256 = r.read_array()?;
            let postimage_sha256 = r.read_array()?;
            let preimage = r.read_vec(pre_len)?;
            let postimage = r.read_vec(post_len)?;
            // The recorded hashes must match the bytes they claim (§4.4).
            let expected_pre = canonical_store_hash(store_class, &preimage)?;
            let expected_post = canonical_store_hash(store_class, &postimage)?;
            if preimage_sha256 != expected_pre || postimage_sha256 != expected_post {
                return Err(PersistenceError::ChecksumMismatch);
            }
            images.push(StoreImage {
                store_class,
                store_version,
                key,
                preimage,
                postimage,
                preimage_sha256,
                postimage_sha256,
            });
        }
        Ok(Self { images })
    }
}

#[cfg(test)]
mod tests {
    use super::super::manifest::{STORE_CLASS_MAP_BLOCK, STORE_CLASS_PLAYER};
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

    #[test]
    fn store_image_list_round_trip_and_sorting() {
        let map_image = StoreImage::new(
            STORE_CLASS_MAP_BLOCK,
            STORE_VERSION,
            vec![1, 2, 3],
            b"pre".to_vec(),
            b"post".to_vec(),
        )
        .unwrap();
        let player_image = StoreImage::new(
            STORE_CLASS_PLAYER,
            STORE_VERSION,
            b"pid".to_vec(),
            b"pre2".to_vec(),
            b"post2".to_vec(),
        )
        .unwrap();
        // Deliberately unsorted: the player entry first.
        let list = StoreImageList {
            images: vec![player_image.clone(), map_image.clone()],
        };
        let bytes = list.canonical_bytes().unwrap();
        let decoded = StoreImageList::from_canonical_bytes(&bytes).unwrap();
        // Sorted by (store_class, key): map block (0) before player (1).
        assert_eq!(decoded.images[0].store_class, STORE_CLASS_MAP_BLOCK);
        assert_eq!(decoded.images[1].store_class, STORE_CLASS_PLAYER);
        assert_eq!(decoded.images[0].preimage, b"pre");
        assert_eq!(decoded.images[1].postimage, b"post2");
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn store_image_list_detects_hash_tamper() {
        let image = StoreImage::new(
            STORE_CLASS_MAP_BLOCK,
            STORE_VERSION,
            vec![9],
            b"pre".to_vec(),
            b"post".to_vec(),
        )
        .unwrap();
        let list = StoreImageList {
            images: vec![image],
        };
        let mut bytes = list.canonical_bytes().unwrap();
        // Tamper with a postimage byte (the last byte of the image): the
        // recorded postimage hash no longer matches.
        let last = bytes.len() - 1;
        bytes[last] ^= 0xFF;
        assert_eq!(
            StoreImageList::from_canonical_bytes(&bytes),
            Err(PersistenceError::ChecksumMismatch)
        );
    }

    #[test]
    fn canonical_store_hash_rejects_unknown_class() {
        assert_eq!(
            canonical_store_hash(77, b"bytes"),
            Err(PersistenceError::BadHeader)
        );
        // The same bytes hash differently per class (domain separation).
        let map_h = canonical_store_hash(STORE_CLASS_MAP_BLOCK, b"x").unwrap();
        let player_h = canonical_store_hash(STORE_CLASS_PLAYER, b"x").unwrap();
        assert_ne!(map_h, player_h);
    }

    #[test]
    fn item_metadata_rejects_future_version() {
        // Regression: the version field was read but never validated, so a
        // future layout would have parsed silently as the current one.
        let m = meta(&[(b"a", b"1")]);
        let mut bytes = m.canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&(ITEM_METADATA_VERSION + 1).to_le_bytes());
        assert_eq!(
            ItemMetadata::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
        // Version 0 stays decodable: legacy producers emit it via
        // ItemMetadata::default(), and rejecting it would make their store
        // images unreadable.
        let mut legacy = m.canonical_bytes().unwrap();
        legacy[0..4].copy_from_slice(&0u32.to_le_bytes());
        assert!(ItemMetadata::from_canonical_bytes(&legacy).is_ok());
    }

    #[test]
    fn map_block_rejects_unknown_version() {
        let store = MapBlockStore {
            version: STORE_VERSION,
            nodes: vec![],
            metadata: vec![],
            inventory_lists: vec![],
        };
        let mut bytes = store.canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&(STORE_VERSION + 1).to_le_bytes());
        assert_eq!(
            MapBlockStore::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn player_store_rejects_unknown_version() {
        let store = PlayerStore {
            version: STORE_VERSION,
            touched_lists: vec![],
        };
        let mut bytes = store.canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&(STORE_VERSION + 1).to_le_bytes());
        assert_eq!(
            PlayerStore::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn store_image_list_rejects_unknown_store_version() {
        let image = StoreImage::new(
            STORE_CLASS_MAP_BLOCK,
            STORE_VERSION,
            vec![1],
            b"pre".to_vec(),
            b"post".to_vec(),
        )
        .unwrap();
        let list = StoreImageList {
            images: vec![image],
        };
        let mut bytes = list.canonical_bytes().unwrap();
        // Entry layout: count(4) then class(4) + version(4) + ...
        bytes[8..12].copy_from_slice(&(STORE_VERSION + 1).to_le_bytes());
        assert_eq!(
            StoreImageList::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }
}
