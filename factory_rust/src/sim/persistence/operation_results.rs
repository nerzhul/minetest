// Operation results codec (F08 §4.6): the canonical operation
// IDs/kinds/expected outcomes carried by a prepared record.
//
// Each entry is `{ operation_id u64, kind u32, status u32, reserved u32,
// payload_len u64, payload bytes }`, sorted by `operation_id`. Statuses
// include the expected refusal/held outcomes (NoInput, OutputFull, NoFluid) —
// they are part of the computed poststate, not native success claims. For an
// intent batch, entries carry the exact issued IDs and expected refusals;
// never-issued IDs are not retired (roadmap §6.4).
//
// Layout (all little-endian):
//
//   operation_result_version u32
//   reserved                 u32
//   result_count             u32
//   reserved                 u32
//   entries: result_count × {
//       operation_id  u64
//       kind          u32
//       status        u32
//       reserved      u32
//       payload_len   u64
//       payload       (payload_len)
//   }

use super::{LeReader, LeWriter, PersistenceError};

/// Operation results format version (§4.6).
pub const OPERATION_RESULTS_VERSION: u32 = 1;

/// Operation kinds (batch operations a prepared record can carry). The values
/// are the internal ABI assignments; consumers match on them, they are not
/// external compatibility requirements (roadmap §6.7).
pub const OP_KIND_CYCLE_COMPLETE: u32 = 1;
pub const OP_KIND_MANUAL_DIG: u32 = 2;
/// F07: a drill extraction from the native deposit counter. The prepared
/// record carries the drill's output poststate plus the deposit `ore_remaining`
/// metadata write (and the deposit block preimage hash for CAS).
pub const OP_KIND_MINER_EXTRACT: u32 = 3;
/// F04 step 11 (roadmap §6.4): a typed transfer intent. The prepared record
/// carries the ACTUAL per-intent outcome (status + moved) — the native
/// source/destination lists are validated against their preimages and the
/// approved move is applied field-scoped inside the batch.
pub const OP_KIND_TRANSFER: u32 = 4;
/// F02 step 6 (guide 11a F02 §5): an accepted formspec/config submit. The
/// op carries the serialized fields (`fields`/`fields_len` on the op POD) and
/// the node position; Rust strictly parses the KNOWN fields (recipe
/// `CHG:`/`DCL:`, logistics sorter/splitter config) and returns either the
/// complete poststate (the machine recipe / logistics config record) or a
/// refusal. A refused submit produces NO journal record and NO generation
/// bump (the batch refuses — native state, Rust state and generation stay
/// equal).
pub const OP_KIND_FORMSPEC_SUBMIT: u32 = 5;
/// F05/B1: a coal-generator energy burn. The op carries the generator position
/// (`x/y/z`), the burned stack (`item_id`/`count`) and the native "input"
/// source slot (`from_slot`). The prepared record carries the ACTUAL per-op
/// outcome (status + burned): the native source slot is validated against
/// its preimage (native-wins) and the approved decrement is applied
/// field-scoped inside the batch, journaled once. The mirror projection the
/// worker made is reconciled from the native poststate at commit.
pub const OP_KIND_ENERGY_BURN: u32 = 6;

/// Result statuses (§4.6/§6.1): the applied outcome or an expected
/// refusal/held outcome. These are computed poststate results, never native
/// success claims.
pub const OP_STATUS_APPLIED: u32 = 0;
pub const OP_STATUS_REFUSED_NO_INPUT: u32 = 1;
pub const OP_STATUS_REFUSED_OUTPUT_FULL: u32 = 2;
pub const OP_STATUS_REFUSED_NO_FLUID: u32 = 3;
pub const OP_STATUS_INVALID: u32 = 4;
pub const OP_STATUS_STALE_GENERATION: u32 = 5;
// F11: the machine lost power between the hint and the commit — the cycle
// holds its progress (nothing consumed, nothing produced).
pub const OP_STATUS_REFUSED_NO_POWER: u32 = 6;

/// F04 step 11 transfer result statuses (roadmap §6.4) — interpreted for
/// `OP_KIND_TRANSFER` records/results; the numeric space overlaps the
/// `OP_STATUS_*` discriminants above but the meaning is kind-specific:
/// every issued intent repeats its `intent_id` and carries a status plus the
/// ACTUAL `moved` count (the remainder stays at the source).
pub const TRANSFER_STATUS_APPLIED: u32 = 0;
/// The native source no longer holds the hinted stack (native wins; the
/// entire remainder stays at source, nothing moves).
pub const TRANSFER_STATUS_SOURCE_CHANGED: u32 = 1;
/// The destination absorbed part or none of the stack (limited/full): the
/// ACTUAL `moved` is reported and the remainder stays at source — full
/// backpressure, never truncation, never a silent return.
pub const TRANSFER_STATUS_DEST_LIMITED: u32 = 2;
/// The destination metadata/list is missing (skip, explicit — never a
/// silent drop).
pub const TRANSFER_STATUS_METADATA_SKIP: u32 = 3;
/// Invalid intent: unknown item, bad/out-of-range slot, zero count, or an
/// explicit id at/above the session allocation high-water.
pub const TRANSFER_STATUS_INVALID: u32 = 4;
/// Stale generation: the hint predates a native mutation generation bump
/// (defensive — the upstream delta purge makes this unreachable for
/// worker-collected hints).
pub const TRANSFER_STATUS_STALE_GENERATION: u32 = 5;
/// Duplicate/replay: an explicit id below the completed high-water or
/// repeated within the batch.
pub const TRANSFER_STATUS_DUPLICATE: u32 = 6;

/// F05/B1 energy-burn result statuses — interpreted for `OP_KIND_ENERGY_BURN`
/// records/results. The numeric space deliberately parallels the transfer
/// outcomes (the burn is a source-only move): every issued op repeats its
/// position and carries a status plus the ACTUAL `burned` count (the
/// remainder stays at the source).
/// The full requested stack burned (status carries no remainder).
pub const ENERGY_BURN_STATUS_APPLIED: u32 = 0;
/// The native source slot no longer holds the hinted stack (native wins;
/// nothing burns — the generator re-projects next tick against the synced
/// native count).
pub const ENERGY_BURN_STATUS_SOURCE_CHANGED: u32 = 1;
/// The generator metadata/input list is missing (skip, explicit — never a
/// silent drop).
pub const ENERGY_BURN_STATUS_METADATA_SKIP: u32 = 3;
/// Invalid op: zero item/count, an out-of-range slot, or a non-fuel item.
pub const ENERGY_BURN_STATUS_INVALID: u32 = 4;

/// One operation's expected result inside a prepared record (§4.6).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OperationResult {
    /// Monotonic operation id allocated by the batch preparer.
    pub operation_id: u64,
    /// An `OP_KIND_*` discriminant.
    pub kind: u32,
    /// An `OP_STATUS_*` discriminant.
    pub status: u32,
    /// Operation-specific canonical bytes (e.g. position + recipe for a
    /// cycle-complete operation). Opaque to this codec.
    pub payload: Vec<u8>,
}

/// The canonical operation results of a prepared payload (§4.6). Entries are
/// sorted by `operation_id` on encode.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct OperationResults {
    pub results: Vec<OperationResult>,
}

impl OperationResults {
    /// Encode the results (§4.6): fixed header then the id-sorted entries.
    pub fn canonical_bytes(&self) -> Result<Vec<u8>, PersistenceError> {
        let mut sorted = self.results.clone();
        sorted.sort_by_key(|r| r.operation_id);

        let mut bound = 16usize; // header
        for result in &sorted {
            bound = bound
                .checked_add(8 + 4 + 4 + 4 + 8) // fixed fields
                .and_then(|n| n.checked_add(result.payload.len()))
                .ok_or(PersistenceError::Overflow)?;
        }
        let mut w = LeWriter::new(bound);
        w.write_u32(OPERATION_RESULTS_VERSION)?;
        w.write_u32(0)?; // reserved
        let count = u32::try_from(sorted.len()).map_err(|_| PersistenceError::BadCount)?;
        w.write_u32(count)?;
        w.write_u32(0)?; // reserved
        for result in &sorted {
            w.write_u64(result.operation_id)?;
            w.write_u32(result.kind)?;
            w.write_u32(result.status)?;
            w.write_u32(0)?; // reserved
            let payload_len =
                u64::try_from(result.payload.len()).map_err(|_| PersistenceError::BadCount)?;
            w.write_u64(payload_len)?;
            w.write_bytes(&result.payload)?;
        }
        Ok(w.into_inner())
    }

    /// Decode + validate the results (§4.6). The result count is prevalidated
    /// against the remaining buffer (each entry needs 28 fixed bytes) before
    /// allocation.
    pub fn from_canonical_bytes(bytes: &[u8]) -> Result<Self, PersistenceError> {
        let mut r = LeReader::new(bytes);
        let version = r.read_u32()?;
        if version != OPERATION_RESULTS_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        let _reserved = r.read_u32()?;
        let count = usize::try_from(r.read_u32()?).unwrap_or(usize::MAX);
        let _reserved = r.read_u32()?;
        // Each entry needs operation_id(8) + kind(4) + status(4) + reserved(4)
        // + payload_len(8) = 28 bytes.
        if count > r.remaining() / 28 {
            return Err(PersistenceError::BadCount);
        }
        let mut results = Vec::with_capacity(count);
        for _ in 0..count {
            let operation_id = r.read_u64()?;
            let kind = r.read_u32()?;
            let status = r.read_u32()?;
            let _reserved = r.read_u32()?;
            let payload_len = usize::try_from(r.read_u64()?).unwrap_or(usize::MAX);
            let payload = r.read_vec(payload_len)?;
            results.push(OperationResult {
                operation_id,
                kind,
                status,
                payload,
            });
        }
        Ok(Self { results })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> OperationResults {
        OperationResults {
            results: vec![
                OperationResult {
                    operation_id: 2,
                    kind: OP_KIND_CYCLE_COMPLETE,
                    status: OP_STATUS_APPLIED,
                    payload: vec![0xAA; 8],
                },
                OperationResult {
                    operation_id: 1,
                    kind: OP_KIND_CYCLE_COMPLETE,
                    status: OP_STATUS_REFUSED_OUTPUT_FULL,
                    payload: vec![0xBB; 8],
                },
                OperationResult {
                    operation_id: 3,
                    kind: OP_KIND_MANUAL_DIG,
                    status: OP_STATUS_REFUSED_NO_INPUT,
                    payload: vec![],
                },
            ],
        }
    }

    #[test]
    fn results_round_trip_and_sorting() {
        let results = sample();
        let bytes = results.canonical_bytes().unwrap();
        let decoded = OperationResults::from_canonical_bytes(&bytes).unwrap();
        // Sorted by operation_id on the wire.
        assert_eq!(decoded.results[0].operation_id, 1);
        assert_eq!(decoded.results[1].operation_id, 2);
        assert_eq!(decoded.results[2].operation_id, 3);
        assert_eq!(decoded.results[0].status, OP_STATUS_REFUSED_OUTPUT_FULL);
        // Re-encoding is byte-identical (canonical).
        assert_eq!(decoded.canonical_bytes().unwrap(), bytes);
    }

    #[test]
    fn empty_results_round_trip() {
        let results = OperationResults::default();
        let bytes = results.canonical_bytes().unwrap();
        let decoded = OperationResults::from_canonical_bytes(&bytes).unwrap();
        assert_eq!(decoded, results);
    }

    #[test]
    fn results_reject_bad_version() {
        let mut bytes = sample().canonical_bytes().unwrap();
        bytes[0..4].copy_from_slice(&99u32.to_le_bytes());
        assert_eq!(
            OperationResults::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadVersion)
        );
    }

    #[test]
    fn results_reject_absurd_count() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&OPERATION_RESULTS_VERSION.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&1_000_000u32.to_le_bytes()); // absurd count
        bytes.extend_from_slice(&0u32.to_le_bytes());
        assert_eq!(
            OperationResults::from_canonical_bytes(&bytes),
            Err(PersistenceError::BadCount)
        );
    }

    #[test]
    fn results_reject_truncated_payload() {
        let bytes = sample().canonical_bytes().unwrap();
        let truncated = &bytes[..bytes.len() - 3];
        assert!(OperationResults::from_canonical_bytes(truncated).is_err());
    }
}
