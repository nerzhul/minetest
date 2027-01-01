// Rust poststate delta codec (F08 §4.6): the complete touched Rust poststate
// carried by a prepared record and applied by the committed record.
//
// The delta contains `delta_version`, `base_snapshot_id`, `base_batch_id`,
// `next_intent_id`, the touched section count and a COMPLETE poststate for
// every touched Rust section. Complete poststates (rather than minimal
// diffs) make application idempotent: re-applying a delta overwrites the same
// section bytes, so recovery can never double-apply items or milestones.
//
// Layout (all little-endian):
//
//   delta_version      u32
//   base_snapshot_id   u64
//   base_batch_id      u64
//   next_intent_id     u64
//   section_count      u32
//   reserved           u32
//   entries: section_count × {
//       section_id        u32
//       section_version   u32
//       length            u32
//       reserved          u32
//       bytes             (length)
//   }
//
// Entries are sorted by section_id on encode. Bounded LE codecs + typed
// errors; counts are prevalidated before allocation.

use super::sections::{
    BELTS_LOGISTICS_SECTION_VERSION, CONTAINERS_SECTION_VERSION, FLUID_SECTION_VERSION,
    MACHINES_SECTION_VERSION, MACHINE_OWNERS_SECTION_VERSION, NEXT_INTENT_SECTION_VERSION,
    PLAYER_INVENTORIES_SECTION_VERSION, POWER_SECTION_VERSION, PROGRESSION_SECTION_VERSION,
    QUESTS_SECTION_VERSION, STATISTICS_SECTION_VERSION,
};
use super::{LeReader, LeWriter, PersistenceError};

/// Rust delta format version (§4.6).
pub const RUST_DELTA_VERSION: u32 = 1;

/// One touched section's complete poststate inside a delta.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DeltaSection {
    pub section_id: u32,
    pub version: u32,
    /// Canonical section bytes — the complete poststate of this section.
    pub bytes: Vec<u8>,
}

/// The complete touched Rust poststate delta (§4.6).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct RustDelta {
    pub base_snapshot_id: u64,
    pub base_batch_id: u64,
    /// The durable completed/replay high-water at commit (§6.4).
    pub next_intent_id: u64,
    /// Complete poststate for every touched section, sorted by section id.
    pub sections: Vec<DeltaSection>,
}

/// The canonical section version for a section id, or `None` for ids this
/// build does not emit. Used to validate decoded delta sections.
pub fn section_version_for(section_id: u32) -> Option<u32> {
    match section_id {
        super::snapshot_payload::SECTION_MACHINE_PROGRESS => Some(MACHINES_SECTION_VERSION),
        super::snapshot_payload::SECTION_BELTS_LOGISTICS => Some(BELTS_LOGISTICS_SECTION_VERSION),
        super::snapshot_payload::SECTION_POWER => Some(POWER_SECTION_VERSION),
        super::snapshot_payload::SECTION_FLUID => Some(FLUID_SECTION_VERSION),
        super::snapshot_payload::SECTION_PROGRESSION => Some(PROGRESSION_SECTION_VERSION),
        super::snapshot_payload::SECTION_STATISTICS => Some(STATISTICS_SECTION_VERSION),
        super::snapshot_payload::SECTION_NEXT_INTENT_ID => Some(NEXT_INTENT_SECTION_VERSION),
        super::snapshot_payload::SECTION_QUESTS => Some(QUESTS_SECTION_VERSION),
        super::snapshot_payload::SECTION_MACHINE_OWNERS => Some(MACHINE_OWNERS_SECTION_VERSION),
        super::snapshot_payload::SECTION_CONTAINERS => Some(CONTAINERS_SECTION_VERSION),
        super::snapshot_payload::SECTION_PLAYER_INVENTORIES => {
            Some(PLAYER_INVENTORIES_SECTION_VERSION)
        }
        _ => None,
    }
}

impl RustDelta {
    /// Encode the delta (§4.6): fixed header then the section entries sorted
    /// by id. The writer is bounded by the exact output size.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut sections = self.sections.clone();
        sections.sort_by_key(|s| s.section_id);

        let mut bound: usize = 4 + 8 + 8 + 8 + 4 + 4; // header
        for section in &sections {
            bound = bound
                .checked_add(16) // entry fixed fields
                .and_then(|n| n.checked_add(section.bytes.len()))
                .ok_or(PersistenceError::Overflow)?;
        }
        let mut w = LeWriter::new(bound);
        w.write_u32(RUST_DELTA_VERSION)?;
        w.write_u64(self.base_snapshot_id)?;
        w.write_u64(self.base_batch_id)?;
        w.write_u64(self.next_intent_id)?;
        let count = u32::try_from(sections.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(count)?;
        w.write_u32(0)?; // reserved (§4.6)
        for section in &sections {
            w.write_u32(section.section_id)?;
            w.write_u32(section.version)?;
            let len = u32::try_from(section.bytes.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u32(len)?;
            w.write_u32(0)?; // reserved
            w.write_bytes(&section.bytes)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the delta (§4.6). The section count is prevalidated
    /// against the remaining buffer (each entry needs 16 fixed bytes) before
    /// allocation. Unknown section versions are rejected (the migration chain
    /// in `migrate.rs` owns version transitions), never silently skipped.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != RUST_DELTA_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let base_snapshot_id = r.read_u64()?;
        let base_batch_id = r.read_u64()?;
        let next_intent_id = r.read_u64()?;
        let section_count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        let _reserved = r.read_u32()?;
        prevalidate_count(section_count, 16, r.remaining())?;
        let mut sections = Vec::with_capacity(section_count);
        for _ in 0..section_count {
            let section_id = r.read_u32()?;
            let section_version = r.read_u32()?;
            let len = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
            let _reserved = r.read_u32()?;
            let entry_bytes = r.read_vec(len)?;
            // The version must be one this build knows for the section id.
            match section_version_for(section_id) {
                Some(expected) if expected == section_version => {}
                Some(_) => return Err(PersistenceError::BadVersion),
                None => return Err(PersistenceError::BadHeader),
            }
            sections.push(DeltaSection {
                section_id,
                version: section_version,
                bytes: entry_bytes,
            });
        }
        Ok(Self {
            base_snapshot_id,
            base_batch_id,
            next_intent_id,
            sections,
        })
    }
}

/// Reject a count that cannot fit in the remaining buffer given a minimum
/// per-element size, before allocating.
fn prevalidate_count(
    count: usize,
    min_element_bytes: usize,
    remaining: usize,
) -> Result<(), PersistenceError> {
    if min_element_bytes == 0 {
        return Ok(());
    }
    if count > remaining / min_element_bytes {
        return Err(PersistenceError::BadCount);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::snapshot_payload::{
        SECTION_MACHINE_OWNERS, SECTION_MACHINE_PROGRESS, SECTION_NEXT_INTENT_ID,
        SECTION_PROGRESSION, SECTION_QUESTS,
    };
    use super::*;

    fn sample_delta() -> RustDelta {
        RustDelta {
            base_snapshot_id: 4,
            base_batch_id: 11,
            next_intent_id: 6,
            sections: vec![
                DeltaSection {
                    section_id: SECTION_PROGRESSION,
                    version: PROGRESSION_SECTION_VERSION,
                    bytes: vec![1, 2, 3],
                },
                DeltaSection {
                    section_id: SECTION_MACHINE_PROGRESS,
                    version: MACHINES_SECTION_VERSION,
                    bytes: vec![4, 5],
                },
                DeltaSection {
                    section_id: SECTION_NEXT_INTENT_ID,
                    version: NEXT_INTENT_SECTION_VERSION,
                    bytes: 6u64.to_le_bytes().to_vec(),
                },
            ],
        }
    }

    #[test]
    fn delta_round_trip_and_sorting() {
        let delta = sample_delta();
        let bytes = delta.canonical_bytes().unwrap();
        let decoded = RustDelta::from_canonical_bytes(&bytes).unwrap();
        // Sections come back sorted by id.
        assert_eq!(decoded.sections[0].section_id, SECTION_MACHINE_PROGRESS);
        assert_eq!(decoded.sections[1].section_id, SECTION_PROGRESSION);
        assert_eq!(decoded.sections[2].section_id, SECTION_NEXT_INTENT_ID);
        assert_eq!(decoded.base_snapshot_id, 4);
        assert_eq!(decoded.base_batch_id, 11);
        assert_eq!(decoded.next_intent_id, 6);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn empty_delta_round_trips() {
        let delta = RustDelta::default();
        let bytes = delta.canonical_bytes().unwrap();
        let decoded = RustDelta::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, delta);
        assert!(decoded.sections.is_empty());
    }

    #[test]
    fn delta_round_trip_covers_quests_and_machine_owners() {
        // Regression: SECTION_QUESTS (8) and SECTION_MACHINE_OWNERS (9) were
        // missing from section_version_for, so any delta carrying them was
        // rejected BadHeader at decode (and the commit path swallowed it).
        let delta = RustDelta {
            base_snapshot_id: 2,
            base_batch_id: 7,
            next_intent_id: 9,
            sections: vec![
                DeltaSection {
                    section_id: SECTION_QUESTS,
                    version: QUESTS_SECTION_VERSION,
                    bytes: vec![1, 2, 3],
                },
                DeltaSection {
                    section_id: SECTION_MACHINE_OWNERS,
                    version: MACHINE_OWNERS_SECTION_VERSION,
                    bytes: vec![4, 5],
                },
            ],
        };
        let bytes = delta.canonical_bytes().unwrap();
        let decoded = RustDelta::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, delta);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn delta_rejects_bad_version() {
        let mut bytes = sample_delta().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            RustDelta::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn delta_rejects_unknown_section_version() {
        let mut delta = sample_delta();
        delta.sections[0].version = 99; // wrong version for its section id
        let bytes = delta.canonical_bytes().unwrap();
        assert_eq!(
            RustDelta::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn delta_rejects_unknown_section_id() {
        let mut delta = sample_delta();
        delta.sections[0].section_id = 999; // reserved/unknown id
        delta.sections[0].version = 1;
        let bytes = delta.canonical_bytes().unwrap();
        assert_eq!(
            RustDelta::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn delta_rejects_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&RUST_DELTA_VERSION.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&0u64.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes()); // absurd count
        bytes.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            RustDelta::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }
}
