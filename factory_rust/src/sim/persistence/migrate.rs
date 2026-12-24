// Versioned format migration chain (F08 §5 step 11): `format_version` and
// each non-reserved `section_version` have typed `migrate_vN_to_vN+1` chains.
// The mechanism is proven with a synthetic v1→v2 test vector before any real
// section needs it; unknown newer versions follow the backup/quarantine ladder
// (the recovery engine reports `BadVersion`-class quarantine), never a silent
// skip or clamp.
//
// The chain is a registry of typed migrators keyed by (section_id,
// from_version). `migrate_section` applies successive steps until the bytes
// reach the section's current version; a version with no registered step and
// no matching current version is a typed error.

use super::{LeReader, LeWriter, PersistenceError};

/// One migration step: migrates a section's canonical bytes from
/// `from_version` to `to_version` (always `from_version + 1`).
#[derive(Clone, Copy)]
pub struct MigrationStep {
    pub section_id: u32,
    pub from_version: u32,
    pub to_version: u32,
    pub migrate: fn(from_bytes: &[u8]) -> Result<Vec<u8>, PersistenceError>,
}

/// The typed migration chain registry. Production starts empty (every section
/// is at its current v1); future version bumps register their steps here.
#[derive(Default)]
pub struct MigrationChain {
    steps: Vec<MigrationStep>,
}

impl MigrationChain {
    pub fn new() -> Self {
        Self::default()
    }

    /// Register a migration step. Steps must form a chain: `to_version` is
    /// the next section version the registry knows for that section.
    pub fn register(&mut self, step: MigrationStep) {
        if step.to_version != step.from_version + 1 {
            // A non-adjacent step would skip versions silently; refuse it.
            return;
        }
        self.steps.push(step);
    }

    /// The current (newest) version the registry knows for a section: the
    /// highest `to_version` among its steps, or `from_version` of a step with
    /// no successor. `None` when the section has no registered steps (the
    /// caller pairs this with `rust_delta::section_version_for`).
    pub fn current_version(&self, section_id: u32) -> Option<u32> {
        let mut current: Option<u32> = None;
        for step in &self.steps {
            if step.section_id != section_id {
                continue;
            }
            current = Some(match current {
                Some(prev) if prev >= step.to_version => prev,
                _ => step.to_version,
            });
        }
        current
    }

    /// Migrate a section's canonical bytes up to the registry's current
    /// version, applying successive typed steps. Returns the final version and
    /// bytes. A version older than the oldest registered step (no migrator)
    /// or newer than the current version is a typed error — the recovery
    /// engine's backup/quarantine ladder owns the decision, never a guess.
    pub fn migrate_section(
        &self,
        section_id: u32,
        from_version: u32,
        bytes: &[u8],
    ) -> Result<(u32 /*to_version*/, Vec<u8>), PersistenceError> {
        let target = match self.current_version(section_id) {
            Some(v) => v,
            // No registered steps: the only supported version is the one the
            // section codec itself knows (checked by the caller via
            // `section_version_for`); anything else is unsupported here.
            None => return Err(PersistenceError::BadVersion),
        };
        if from_version > target {
            // A newer unsupported version: never skipped, never clamped.
            return Err(PersistenceError::BadVersion);
        }
        let mut version = from_version;
        let mut current = bytes.to_vec();
        while version < target {
            let Some(step) = self
                .steps
                .iter()
                .find(|s| s.section_id == section_id && s.from_version == version)
            else {
                // A gap in the chain: the version cannot be migrated.
                return Err(PersistenceError::BadVersion);
            };
            current = (step.migrate)(&current)?;
            version = step.to_version;
        }
        Ok((version, current))
    }
}

// === Synthetic v1→v2 vector (§5 step 11) =====================================
//
// The mechanism proof required before any real section needs a migration: a
// synthetic section whose v1 payload is `{ a: u32 }` and whose v2 payload adds
// `{ b: u32 }`. The migrator decodes v1, re-encodes v2 with `b` derived
// deterministically, and the test proves the round trip through the chain.

/// Synthetic section id used only by the migration mechanism test.
pub const SYNTHETIC_SECTION_ID: u32 = 0xFFFF_0001;

/// Synthetic v1 canonical bytes: `a: u32`.
pub fn synthetic_v1_bytes(a: u32) -> Vec<u8> {
    let mut w = LeWriter::new(8);
    let _ = w.write_u32(a);
    w.into_inner()
}

/// Synthetic v2 canonical bytes: `a: u32`, `b: u32`.
pub fn synthetic_v2_bytes(a: u32, b: u32) -> Vec<u8> {
    let mut w = LeWriter::new(12);
    let _ = w.write_u32(a);
    let _ = w.write_u32(b);
    w.into_inner()
}

/// Decode the synthetic v1 payload.
pub fn synthetic_v1_decode(bytes: &[u8]) -> Result<u32, PersistenceError> {
    let mut r = LeReader::new(bytes);
    if bytes.len() != 4 {
        return Err(PersistenceError::BadHeader);
    }
    r.read_u32()
}

/// Decode the synthetic v2 payload.
pub fn synthetic_v2_decode(bytes: &[u8]) -> Result<(u32, u32), PersistenceError> {
    let mut r = LeReader::new(bytes);
    if bytes.len() != 8 {
        return Err(PersistenceError::BadHeader);
    }
    let a = r.read_u32()?;
    let b = r.read_u32()?;
    Ok((a, b))
}

/// The synthetic v1→v2 migrator: `b` derives from `a` (deterministic).
pub fn synthetic_migrate_v1_to_v2(from_bytes: &[u8]) -> Result<Vec<u8>, PersistenceError> {
    let a = synthetic_v1_decode(from_bytes)?;
    Ok(synthetic_v2_bytes(a, a.wrapping_mul(3).wrapping_add(1)))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_chain() -> MigrationChain {
        let mut chain = MigrationChain::new();
        chain.register(MigrationStep {
            section_id: SYNTHETIC_SECTION_ID,
            from_version: 1,
            to_version: 2,
            migrate: synthetic_migrate_v1_to_v2,
        });
        chain
    }

    #[test]
    fn synthetic_v1_migrates_to_v2() {
        let chain = synthetic_chain();
        let v1 = synthetic_v1_bytes(7);
        let (version, bytes) = chain
            .migrate_section(SYNTHETIC_SECTION_ID, 1, &v1)
            .expect("v1 migrates");
        assert_eq!(version, 2);
        let (a, b) = synthetic_v2_decode(&bytes).expect("v2 decodes");
        assert_eq!(a, 7);
        assert_eq!(b, 7u32.wrapping_mul(3).wrapping_add(1));
    }

    #[test]
    fn current_version_tracks_registered_steps() {
        let chain = synthetic_chain();
        assert_eq!(
            chain.current_version(SYNTHETIC_SECTION_ID),
            Some(2),
            "the registered step defines the current version"
        );
        assert_eq!(chain.current_version(12345), None);
    }

    #[test]
    fn newer_version_is_rejected_not_skipped() {
        let chain = synthetic_chain();
        // A v3 payload (newer than the chain knows) is a typed error: the
        // backup/quarantine ladder owns it, never a silent skip (§5 step 11).
        let v3 = synthetic_v2_bytes(1, 2);
        assert_eq!(
            chain.migrate_section(SYNTHETIC_SECTION_ID, 3, &v3),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn unknown_section_without_steps_is_rejected() {
        let chain = synthetic_chain();
        assert_eq!(
            chain.migrate_section(4242, 1, b"anything"),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn current_version_is_no_op_when_already_current() {
        let chain = synthetic_chain();
        let v2 = synthetic_v2_bytes(7, 22);
        let (version, bytes) = chain
            .migrate_section(SYNTHETIC_SECTION_ID, 2, &v2)
            .expect("v2 is current");
        assert_eq!(version, 2);
        assert_eq!(bytes, v2);
    }

    #[test]
    fn non_adjacent_step_is_refused() {
        let mut chain = MigrationChain::new();
        chain.register(MigrationStep {
            section_id: SYNTHETIC_SECTION_ID,
            from_version: 1,
            to_version: 3, // skips v2: refused, never a silent skip
            migrate: synthetic_migrate_v1_to_v2,
        });
        assert_eq!(chain.current_version(SYNTHETIC_SECTION_ID), None);
    }

    #[test]
    fn migrator_errors_propagate() {
        let chain = synthetic_chain();
        // Garbage v1 bytes (wrong length) fail the migrator with a typed error.
        assert!(chain
            .migrate_section(SYNTHETIC_SECTION_ID, 1, b"too-long-for-v1")
            .is_err());
    }
}
