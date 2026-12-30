// Snapshot payload (F08 §4.3): the versioned, section-directory layout of the
// Rust-owned simulation state inside a snapshot record. A snapshot record (§4.2
// framing) carries this payload; the payload embeds the §4.5 native baseline
// manifest plus a directory of section payloads.
//
// Layout (all little-endian):
//
//   snapshot_payload_version u32
//   section_count            u32
//   snapshot_id              u64
//   native_manifest_bytes    u64   // byte length of the manifest below
//   rust_state_bytes         u64   // directory + padding + section data
//   native_manifest          canonical DurableHashManifest bytes
//   section_directory        section_count x 24-byte entries
//   section_data             canonical section payloads, 8-byte aligned
//
// Each 24-byte directory entry is `section_id u32, section_version u32,
// offset u64, length u64`. Offsets are relative to the section-data start,
// 8-byte aligned, strictly ordered by section id, non-overlapping and
// bounds-checked. `rust_state_bytes` covers the directory plus the section-data
// span (including inter-section alignment padding). Sections are disjoint
// authorities; the unlock ceiling is derived (section 5), never duplicated.

use super::manifest::DurableHashManifest;
use super::{LeReader, LeWriter, PersistenceError};

/// Snapshot payload format version (§4.3).
pub const SNAPSHOT_PAYLOAD_VERSION: u32 = 1;

/// Fixed header length: version(4) + section_count(4) + snapshot_id(8) +
/// native_manifest_bytes(8) + rust_state_bytes(8).
const HEADER_LEN: usize = 4 + 4 + 8 + 8 + 8;

/// One section-directory entry (§4.3): 24 bytes.
const DIRECTORY_ENTRY_LEN: usize = 4 + 4 + 8 + 8;

/// Section-data alignment (§4.3): every section starts on an 8-byte boundary.
const SECTION_ALIGN: usize = 8;

// === Assigned section IDs (§4.3) ============================================
//
// Reference constants for the disjoint Rust-owned sections. The payload codec
// is generic over (id, version, bytes); these document the assignment so a
// section is never given a second authority. Reserved IDs emit no payload.

/// Machine progress/state.
pub const SECTION_MACHINE_PROGRESS: u32 = 1;
/// Belts + physical sorter/merger/splitter in-transit buffers.
pub const SECTION_BELTS_LOGISTICS: u32 = 2;
/// Power simulation.
pub const SECTION_POWER: u32 = 3;
/// Fluid simulation (types, volumes, port state).
pub const SECTION_FLUID: u32 = 4;
/// F10 progression: completed milestone IDs + production/discovery/built
/// counters. The unlock ceiling is derived, never stored as a second set.
pub const SECTION_PROGRESSION: u32 = 5;
/// F17 production statistics (the sole statistics home).
pub const SECTION_STATISTICS: u32 = 6;
/// Durable completed/replay high-water `next_intent_id`.
pub const SECTION_NEXT_INTENT_ID: u32 = 7;

/// Section 8: per-player quest/feat state (guidance plan §6-bis).
pub const SECTION_QUESTS: u32 = 8;

/// Section 9: machine ownership + access (guidance plan §6-ter).
pub const SECTION_MACHINE_OWNERS: u32 = 9;

/// Section 10: container content (inventory-rust-authority amendment A1) —
/// the Rust-authoritative lists/slots of the non-machine `has_inventory`
/// nodes. The native NodeMetadata inventories are transport mirrors rebuilt
/// from this section, never a second authority.
pub const SECTION_CONTAINERS: u32 = 10;

/// Section 11: player inventories (inventory-rust-authority Increment 2 /
/// roadmap amendment A2) — the Rust-authoritative lists/slots of the player
/// inventories in the `factuanti.db` simulation store. The engine's
/// `RemotePlayer::inventory` is the transport mirror; this section is what
/// survives the restart.
pub const SECTION_PLAYER_INVENTORIES: u32 = 11;

/// One section payload: an id, its version, and the canonical bytes (§4.3).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SectionData {
    pub section_id: u32,
    pub version: u32,
    pub bytes: Vec<u8>,
}

/// The snapshot payload (§4.3): the Rust-owned state plus the embedded native
/// baseline manifest, laid out as a section directory.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SnapshotPayload {
    pub snapshot_id: u64,
    pub manifest: DurableHashManifest,
    /// Section payloads; sorted by `section_id` on encode.
    pub sections: Vec<SectionData>,
}

/// Round `n` up to the next multiple of `align` (a power of two).
fn align_up(n: usize, align: usize) -> usize {
    n.div_ceil(align) * align
}

impl SnapshotPayload {
    /// Encode the snapshot payload (§4.3). Sections are sorted by id; each
    /// section's data starts on an 8-byte boundary with zero padding between.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut sections = self.sections.clone();
        sections.sort_by_key(|s| s.section_id);

        let manifest_bytes = self.manifest.canonical_bytes()?;
        let native_manifest_bytes =
            u64::try_from(manifest_bytes.len()).map_err(|_| PersistenceError::BadCount)?;
        let section_count =
            u32::try_from(sections.len()).map_err(|_| PersistenceError::BadCount)?;

        // Section-data offsets: each section starts on an 8-byte boundary.
        let mut offsets = Vec::with_capacity(sections.len());
        let mut cursor = 0usize;
        for section in &sections {
            offsets.push(cursor);
            cursor = align_up(
                cursor
                    .checked_add(section.bytes.len())
                    .ok_or(PersistenceError::Overflow)?,
                SECTION_ALIGN,
            );
        }
        // The section-data span ends at the last section's data (no trailing
        // pad); the alignment cursor above includes a trailing pad we discard.
        let section_data_len = if sections.is_empty() {
            0
        } else {
            let last = sections.len() - 1;
            offsets[last]
                .checked_add(sections[last].bytes.len())
                .ok_or(PersistenceError::Overflow)?
        };
        let directory_len = sections
            .len()
            .checked_mul(DIRECTORY_ENTRY_LEN)
            .ok_or(PersistenceError::Overflow)?;
        let rust_state_bytes = directory_len
            .checked_add(section_data_len)
            .ok_or(PersistenceError::Overflow)?;

        let total = HEADER_LEN
            .checked_add(manifest_bytes.len())
            .and_then(|n| n.checked_add(directory_len))
            .and_then(|n| n.checked_add(section_data_len))
            .ok_or(PersistenceError::Overflow)?;

        let mut w = LeWriter::new(total);
        w.write_u32(SNAPSHOT_PAYLOAD_VERSION)?;
        w.write_u32(section_count)?;
        w.write_u64(self.snapshot_id)?;
        w.write_u64(native_manifest_bytes)?;
        w.write_u64(rust_state_bytes as u64)?;
        w.write_bytes(&manifest_bytes)?;
        // Section directory.
        for (section, &offset) in sections.iter().zip(offsets.iter()) {
            w.write_u32(section.section_id)?;
            w.write_u32(section.version)?;
            w.write_u64(offset as u64)?;
            let len = u64::try_from(section.bytes.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u64(len)?;
        }
        // Section data with 8-byte alignment padding between sections.
        let mut data_cursor = 0usize;
        for (section, &offset) in sections.iter().zip(offsets.iter()) {
            for _ in data_cursor..offset {
                w.write_u8(0)?;
            }
            w.write_bytes(&section.bytes)?;
            data_cursor = offset + section.bytes.len();
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the snapshot payload (§4.3): header version, manifest,
    /// directory ordering/alignment, and section-data bounds.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != SNAPSHOT_PAYLOAD_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let section_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        let snapshot_id = r.read_u64()?;
        let native_manifest_bytes = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
        // rust_state_bytes is read for completeness; the section-data bounds
        // check below is the safety-critical validation.
        let _rust_state_bytes = r.read_u64()?;

        // Embedded native baseline manifest (§4.5).
        let manifest_bytes = r.read_vec(native_manifest_bytes)?;
        let manifest = DurableHashManifest::from_canonical_bytes(&manifest_bytes)?;

        // Section directory; the section data follows it.
        let directory_len = section_count
            .checked_mul(DIRECTORY_ENTRY_LEN)
            .ok_or(PersistenceError::Overflow)?;
        if r.remaining() < directory_len {
            return Err(PersistenceError::Truncated);
        }
        let section_data_start = r.position() + directory_len;

        let mut entries = Vec::with_capacity(section_count);
        for _ in 0..section_count {
            let section_id = r.read_u32()?;
            let section_version = r.read_u32()?;
            let offset = r.read_u64()?;
            let length = r.read_u64()?;
            entries.push((section_id, section_version, offset, length));
        }

        // Validate strict id ordering, non-overlap, 8-byte alignment and
        // bounds, then extract each section's bytes.
        let mut sections = Vec::with_capacity(section_count);
        let mut previous: Option<(u32, u64)> = None;
        for &(section_id, section_version, offset, length) in &entries {
            if let Some((prev_id, prev_end)) = previous {
                if section_id <= prev_id {
                    return Err(PersistenceError::BadHeader);
                }
                if offset < prev_end {
                    // Overlaps the previous section's data.
                    return Err(PersistenceError::BadHeader);
                }
            }
            if offset % SECTION_ALIGN as u64 != 0 {
                return Err(PersistenceError::BadHeader);
            }
            let absolute = section_data_start
                .checked_add(offset as usize)
                .ok_or(PersistenceError::Overflow)?;
            let end = absolute
                .checked_add(length as usize)
                .ok_or(PersistenceError::Overflow)?;
            if end > bytes.len() {
                return Err(PersistenceError::Truncated);
            }
            sections.push(SectionData {
                section_id,
                version: section_version,
                bytes: bytes[absolute..end].to_vec(),
            });
            previous = Some((section_id, offset + length));
        }

        Ok(Self {
            snapshot_id,
            manifest,
            sections,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::super::manifest::{DurableHashManifest, ManifestEntry, STORE_CLASS_MAP_BLOCK};
    use super::*;

    fn section(id: u32, bytes: &[u8]) -> SectionData {
        SectionData {
            section_id: id,
            version: 1,
            bytes: bytes.to_vec(),
        }
    }

    #[test]
    fn empty_payload_round_trips() {
        let payload = SnapshotPayload {
            snapshot_id: 0,
            manifest: DurableHashManifest::new(),
            sections: vec![],
        };
        let bytes = payload.canonical_bytes().unwrap();
        let decoded = SnapshotPayload::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.snapshot_id, 0);
        assert!(decoded.sections.is_empty());
        assert_eq!(decoded.manifest, DurableHashManifest::new());
    }

    #[test]
    fn payload_round_trip_with_sections_and_manifest() {
        let mut manifest = DurableHashManifest::new();
        manifest.entries.push(ManifestEntry {
            store_class: STORE_CLASS_MAP_BLOCK,
            store_version: 1,
            key: vec![1, 2, 3],
            last_durable_hash: [0xAA; 32],
            durable_save_id: 9,
        });
        let payload = SnapshotPayload {
            snapshot_id: 77,
            manifest,
            sections: vec![
                section(SECTION_PROGRESSION, b"prog-data"),
                section(SECTION_MACHINE_PROGRESS, b"machine-data-longer"),
                section(SECTION_NEXT_INTENT_ID, &0u64.to_le_bytes()),
            ],
        };
        let bytes = payload.canonical_bytes().unwrap();
        let decoded = SnapshotPayload::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.snapshot_id, 77);
        assert_eq!(decoded.manifest.entries.len(), 1);
        // Sections come back sorted by id.
        assert_eq!(decoded.sections.len(), 3);
        assert_eq!(decoded.sections[0].section_id, SECTION_MACHINE_PROGRESS);
        assert_eq!(decoded.sections[1].section_id, SECTION_PROGRESSION);
        assert_eq!(decoded.sections[2].section_id, SECTION_NEXT_INTENT_ID);
        assert_eq!(decoded.sections[0].bytes, b"machine-data-longer");
        assert_eq!(decoded.sections[1].bytes, b"prog-data");
    }

    #[test]
    fn section_offsets_are_aligned_and_canonical() {
        let payload = SnapshotPayload {
            snapshot_id: 1,
            manifest: DurableHashManifest::new(),
            sections: vec![
                // Odd-length first section forces padding before the next.
                section(SECTION_MACHINE_PROGRESS, b"abc"),
                section(SECTION_PROGRESSION, b"de"),
            ],
        };
        let bytes = payload.canonical_bytes().unwrap();
        let decoded = SnapshotPayload::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded.sections[0].bytes, b"abc");
        assert_eq!(decoded.sections[1].bytes, b"de");
        // Re-encoding the decoded payload yields identical bytes (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn rejects_bad_version() {
        let payload = SnapshotPayload {
            snapshot_id: 1,
            manifest: DurableHashManifest::new(),
            sections: vec![],
        };
        let mut bytes = payload.canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            SnapshotPayload::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn rejects_truncated_section_data() {
        let payload = SnapshotPayload {
            snapshot_id: 1,
            manifest: DurableHashManifest::new(),
            sections: vec![section(SECTION_PROGRESSION, b"data-here")],
        };
        let bytes = payload.canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 3];
        assert!(SnapshotPayload::from_canonical_bytes(truncated).is_err());
    }

    #[test]
    fn rejects_unaligned_section_offset() {
        // An empty manifest canonicalizes to exactly 8 bytes (version + count),
        // so with one 4-byte section the layout offsets are known and a single
        // directory field can be corrupted surgically.
        let payload = SnapshotPayload {
            snapshot_id: 1,
            manifest: DurableHashManifest::new(),
            sections: vec![section(SECTION_PROGRESSION, b"abcd")],
        };
        let mut bytes = payload.canonical_bytes().unwrap();
        // header(32) + empty manifest(8) + directory(24) + section data(4).
        assert_eq!(bytes.len(), 32 + 8 + 24 + 4);
        // The single directory entry: id(40..44) version(44..48) offset(48..56)
        // length(56..64). Corrupt the offset to an unaligned value.
        bytes[48..56].copy_from_slice(&3u64.to_le_bytes());
        assert_eq!(
            SnapshotPayload::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadHeader)
        );
    }
}
