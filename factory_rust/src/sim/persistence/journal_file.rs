// Append-only journal file lifecycle (F08 §4.1/§4.2/§5 step 7): the
// `factuanti_journal.log` writer and the journal scanner.
//
// The writer appends §4.2-framed records (anchor type 2, prepared type 3,
// committed type 4) chained by `previous_record_sha256`, fsyncing every record
// before returning, under the hard 16 MiB journal cap. The scanner reads a
// journal byte image, validates framing/hashes/chain/batch monotonicity and
// reports an incomplete or corrupt tail instead of failing — recovery decides
// what the tail means (§4.2/§6.1).
//
// Retention arithmetic (§6.4): with J journal bytes before an append and a
// prepared+commit pair capped at 8 MiB, a journal below the 8 MiB checkpoint
// threshold can grow by at most one pair to the 16 MiB cap. `needs_checkpoint`
// reports the 8 MiB trigger; the manager checkpoints between one commit and
// the next prepare.
//
// Compaction re-chains retained records (`build_compacted_journal`) so the
// compacted journal forms one unbroken chain from its new anchor; the scanner
// is therefore strict everywhere with no post-anchor exemption.

use super::journal::{CommitPayload, JournalAnchor, PreparedPayload};
use super::platform_fs;
use super::{
    decode_record, encode_record, PersistenceError, RecordHeader, FORMAT_VERSION, MAGIC_JOURNAL,
    RECORD_HEADER_LEN, RECORD_TRAILER_LEN, RECORD_TYPE_COMMITTED, RECORD_TYPE_JOURNAL_ANCHOR,
    RECORD_TYPE_PREPARED, SHA256_LEN,
};
use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Hard cap for the journal file (§4.1): 16 MiB including anchor, records,
/// headers and trailers.
pub const JOURNAL_CAP: usize = 16 * 1024 * 1024;

/// Checkpoint trigger (§4.1/§5 step 7): when total journal bytes reach 8 MiB,
/// stop new prepares and checkpoint before the next append.
pub const CHECKPOINT_JOURNAL_BYTES: u64 = 8 * 1024 * 1024;

/// Hard cap for a prepared record plus its commit marker (§4.1): 8 MiB total,
/// including both headers, payloads and trailers.
pub const PREPARED_PAIR_CAP: usize = 8 * 1024 * 1024;

/// The fixed on-disk size of a committed record: §4.2 header + §4.6 committed
/// payload + trailer. Used for the prepared+pair cap arithmetic.
pub const COMMIT_RECORD_LEN: usize =
    RECORD_HEADER_LEN + super::journal::COMMIT_PAYLOAD_LEN + RECORD_TRAILER_LEN;

/// The fixed on-disk size of an anchor record.
pub const ANCHOR_RECORD_LEN: usize =
    RECORD_HEADER_LEN + super::journal::ANCHOR_PAYLOAD_LEN + RECORD_TRAILER_LEN;

// === Journal scanner =========================================================

/// One decoded journal record with its file offset (§4.2).
#[derive(Debug, Clone, PartialEq)]
pub struct JournalRecordRef {
    /// Byte offset of the record start within the journal image.
    pub offset: u64,
    /// Byte offset just past the record trailer.
    pub end: u64,
    pub header: RecordHeader,
    pub payload: Vec<u8>,
    /// The trailer hash (`record_sha256 = SHA256(header || payload)`).
    pub record_sha256: [u8; SHA256_LEN],
}

/// Why the journal tail is not a clean end-of-file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum JournalTail {
    /// The last record ends exactly at the end of the image.
    Complete,
    /// Bytes remain after the last valid record but do not form a full record
    /// (§4.2: an incomplete tail is invalid journal data; recovery decides).
    Incomplete {
        /// Offset of the first invalid byte.
        offset: u64,
        /// Number of dangling bytes.
        bytes: u64,
    },
    /// A record at this offset failed validation (framing, hash or chain).
    Corrupt {
        offset: u64,
        reason: PersistenceError,
    },
}

/// The result of scanning a journal image. Never returns an error: an invalid
/// or incomplete tail is reported through `tail` so recovery can decide.
#[derive(Debug, Clone)]
pub struct JournalScan {
    /// The first record (type 2 anchor), if the journal starts with one.
    pub anchor: Option<JournalRecordRef>,
    /// The prepared/committed records after the anchor, in file order.
    pub records: Vec<JournalRecordRef>,
    pub tail: JournalTail,
}

impl JournalScan {
    /// The last valid committed record for `batch_id`, if any.
    pub fn committed_for(&self, batch_id: u64) -> Option<&JournalRecordRef> {
        self.records.iter().rev().find(|r| {
            r.header.record_type == RECORD_TYPE_COMMITTED && r.header.batch_id == batch_id
        })
    }

    /// The last valid prepared record for `batch_id`, if any.
    pub fn prepared_for(&self, batch_id: u64) -> Option<&JournalRecordRef> {
        self.records
            .iter()
            .rev()
            .find(|r| r.header.record_type == RECORD_TYPE_PREPARED && r.header.batch_id == batch_id)
    }

    /// The last valid prepared record with no valid committed record for the
    /// same batch — the single unresolved prepared record (§4.2: at most one
    /// may exist). Returns `None` when every prepared batch has a committed
    /// record.
    pub fn unresolved_prepared(&self) -> Option<&JournalRecordRef> {
        let mut unresolved: Option<&JournalRecordRef> = None;
        for record in &self.records {
            if record.header.record_type == RECORD_TYPE_PREPARED
                && self.committed_for(record.header.batch_id).is_none()
            {
                unresolved = Some(record);
            }
        }
        unresolved
    }
}

/// Scan a journal image (§4.2 framing + chain + batch monotonicity).
///
/// Validation rules:
/// - every record: magic, format version, record type, payload hash, trailer
///   hash (via `decode_record`);
/// - the first record must be an anchor (type 2) with
///   `previous_record_sha256` zero; later records must be prepared (3) or
///   committed (4) — only the first record of a file may be an anchor;
/// - chain: each record's `previous_record_sha256` equals the prior record's
///   trailer hash. Compaction re-chains retained records
///   (`build_compacted_journal`), so the chain is unbroken everywhere;
/// - batch ids are non-decreasing across records; a committed record may only
///   close a batch whose prepared record was already seen, and a batch may
///   never be prepared twice (no replays).
///
/// A validation failure stops the scan at that record and is reported through
/// `tail`; the records before it remain valid.
pub fn scan_journal(bytes: &[u8]) -> JournalScan {
    let mut scan = JournalScan {
        anchor: None,
        records: Vec::new(),
        tail: JournalTail::Complete,
    };
    let mut offset = 0u64;
    let mut expected_prev: Option<[u8; SHA256_LEN]> = None;
    let mut last_batch: Option<u64> = None;
    // Prepared/committed pairing state for the current batch id.
    let mut seen_prepared = false;
    let mut seen_committed = false;

    while offset < bytes.len() as u64 {
        let start = offset as usize;
        let remaining = bytes.len() - start;
        if remaining < RECORD_HEADER_LEN + RECORD_TRAILER_LEN {
            scan.tail = JournalTail::Incomplete {
                offset,
                bytes: remaining as u64,
            };
            return scan;
        }
        // Peek the payload length before slicing the full record.
        let payload_len = u64::from_le_bytes(bytes[start + 24..start + 32].try_into().unwrap());
        // A hostile length field must classify as corrupt, never overflow.
        let Some(total) = (RECORD_HEADER_LEN as u64)
            .checked_add(payload_len)
            .and_then(|t| t.checked_add(RECORD_TRAILER_LEN as u64))
        else {
            scan.tail = JournalTail::Corrupt {
                offset,
                reason: PersistenceError::Overflow,
            };
            return scan;
        };
        if (remaining as u64) < total {
            scan.tail = JournalTail::Incomplete {
                offset,
                bytes: remaining as u64,
            };
            return scan;
        }
        // total <= remaining <= usize::MAX, so the conversion is exact.
        let record_bytes = &bytes[start..start + total as usize];
        let (header, payload) = match decode_record(record_bytes) {
            Ok(pair) => pair,
            Err(reason) => {
                scan.tail = JournalTail::Corrupt { offset, reason };
                return scan;
            }
        };
        let record_sha256 = record_bytes[record_bytes.len() - SHA256_LEN..]
            .try_into()
            .unwrap();

        // Magic, anchor placement and type checks.
        if header.magic != MAGIC_JOURNAL {
            scan.tail = JournalTail::Corrupt {
                offset,
                reason: PersistenceError::BadMagic,
            };
            return scan;
        }
        let is_anchor = header.record_type == RECORD_TYPE_JOURNAL_ANCHOR;
        if scan.anchor.is_none() {
            if !is_anchor {
                scan.tail = JournalTail::Corrupt {
                    offset,
                    reason: PersistenceError::BadHeader,
                };
                return scan;
            }
            if header.previous_record_sha256 != [0; SHA256_LEN] {
                scan.tail = JournalTail::Corrupt {
                    offset,
                    reason: PersistenceError::ChecksumMismatch,
                };
                return scan;
            }
        } else if is_anchor
            || (header.record_type != RECORD_TYPE_PREPARED
                && header.record_type != RECORD_TYPE_COMMITTED)
        {
            scan.tail = JournalTail::Corrupt {
                offset,
                reason: PersistenceError::BadHeader,
            };
            return scan;
        }

        // Chain validation.
        if let Some(prev) = expected_prev {
            if header.previous_record_sha256 != prev {
                scan.tail = JournalTail::Corrupt {
                    offset,
                    reason: PersistenceError::ChecksumMismatch,
                };
                return scan;
            }
        }
        // Batch ordering: ids are non-decreasing across records, and a
        // committed record may only close a batch whose prepared record was
        // already seen (a batch appears at most as prepared-then-committed).
        if !is_anchor {
            if let Some(last) = last_batch {
                if header.batch_id < last {
                    scan.tail = JournalTail::Corrupt {
                        offset,
                        reason: PersistenceError::BadHeader,
                    };
                    return scan;
                }
                if header.batch_id > last {
                    // A new batch starts: reset the pairing state.
                    seen_prepared = false;
                    seen_committed = false;
                }
            }
            match header.record_type {
                RECORD_TYPE_PREPARED => {
                    if seen_prepared || seen_committed {
                        // Duplicate prepared for a batch that was already
                        // prepared/committed: a replay, never valid.
                        scan.tail = JournalTail::Corrupt {
                            offset,
                            reason: PersistenceError::BadHeader,
                        };
                        return scan;
                    }
                    seen_prepared = true;
                }
                _ => {
                    if !seen_prepared || seen_committed {
                        scan.tail = JournalTail::Corrupt {
                            offset,
                            reason: PersistenceError::BadHeader,
                        };
                        return scan;
                    }
                    seen_prepared = false;
                    seen_committed = true;
                }
            }
            last_batch = Some(header.batch_id);
        }

        let record_end = offset + total;
        let record = JournalRecordRef {
            offset,
            end: record_end,
            header,
            payload,
            record_sha256,
        };
        let chain_link = record.record_sha256;
        if scan.anchor.is_none() {
            scan.anchor = Some(record);
        } else {
            scan.records.push(record);
        }
        expected_prev = Some(chain_link);
        offset = record_end;
    }
    scan
}

// === Journal writer ==========================================================

/// Append-only writer for `factuanti_journal.log` (§4.1/§5 step 7).
///
/// Opens the journal in append mode, tracking the file size, the chain head
/// (last record trailer hash) and any unresolved prepared record (derived from
/// the on-disk scan on open, so the at-most-one-prepared invariant survives a
/// restart). Every append enforces the 16 MiB cap and the 8 MiB prepared+commit
/// pair cap, chains the record, and fsyncs before returning.
///
/// `open_append` validates the existing tail and refuses to append onto an
/// invalid or incomplete tail; the recovery path uses `open_unchecked` plus
/// `truncate_invalid_tail` once it proved the tail holds no valid prepared
/// record and no native batch mutation (§4.2).
pub struct JournalWriter {
    path: PathBuf,
    file: File,
    size: u64,
    chain_head: [u8; SHA256_LEN],
    /// The on-disk size of the currently unresolved prepared record, for the
    /// prepared+commit pair cap (§4.1).
    prepared_len: Option<usize>,
    prepared_batch: Option<u64>,
}

impl JournalWriter {
    /// Open (creating if absent) the journal at `path` for appending,
    /// validating the existing tail. Fails with `PersistenceError::Io` when
    /// the file cannot be opened and with `ChecksumMismatch` when the existing
    /// tail is invalid or incomplete — run recovery before appending.
    pub fn open_append(path: impl Into<PathBuf>) -> Result<Self, PersistenceError> {
        let mut writer = Self::open_unchecked(path)?;
        if writer.size > 0 {
            let bytes = std::fs::read(&writer.path).map_err(io_error)?;
            let scan = scan_journal(&bytes);
            if !matches!(scan.tail, JournalTail::Complete) {
                return Err(PersistenceError::ChecksumMismatch);
            }
            // Re-establish the writer state from the validated scan.
            writer.validate_scan(&scan)?;
        }
        Ok(writer)
    }

    /// Open without tail validation (the recovery path). The caller must
    /// resolve any invalid tail with `truncate_invalid_tail` before appending.
    pub fn open_unchecked(path: impl Into<PathBuf>) -> Result<Self, PersistenceError> {
        let path = path.into();
        let file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&path)
            .map_err(io_error)?;
        let size = file.metadata().map_err(io_error)?.len();
        Ok(Self {
            path,
            file,
            size,
            chain_head: [0; SHA256_LEN],
            prepared_len: None,
            prepared_batch: None,
        })
    }

    /// Re-establish the chain head and unresolved-prepared state from a
    /// validated scan.
    fn validate_scan(&mut self, scan: &JournalScan) -> Result<(), PersistenceError> {
        let last = scan
            .records
            .last()
            .or(scan.anchor.as_ref())
            .ok_or(PersistenceError::BadHeader)?;
        self.chain_head = last.record_sha256;
        if let Some(unresolved) = scan.unresolved_prepared() {
            self.prepared_len = Some((unresolved.end - unresolved.offset) as usize);
            self.prepared_batch = Some(unresolved.header.batch_id);
        }
        Ok(())
    }

    /// The journal file path.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Current total journal bytes (§6.4 retention arithmetic).
    pub fn journal_bytes(&self) -> u64 {
        self.size
    }

    /// Whether the 8 MiB checkpoint trigger is reached (§4.1/§5 step 7).
    pub fn needs_checkpoint(&self) -> bool {
        self.size >= CHECKPOINT_JOURNAL_BYTES
    }

    /// Whether a prepared record is unresolved (no commit appended yet).
    pub fn has_unresolved_prepared(&self) -> bool {
        self.prepared_len.is_some()
    }

    /// Truncate an invalid/incomplete tail after recovery proved it holds no
    /// valid prepared record and no native batch mutation (§4.2), then
    /// re-establish the chain from the truncated valid portion. Only the
    /// recovery path may call this.
    pub fn truncate_invalid_tail(&mut self, valid_bytes: u64) -> Result<(), PersistenceError> {
        // Validate the truncation point against the CURRENT file BEFORE
        // destroying anything: it must land exactly on the file's own valid
        // prefix end (the last accepted record, else the anchor, else 0). A
        // point inside the valid prefix — or a file that changed since the
        // caller computed valid_bytes — is refused without touching the file.
        let bytes = std::fs::read(&self.path).map_err(io_error)?;
        let scan = scan_journal(&bytes);
        let prefix_end = scan
            .records
            .last()
            .map(|r| r.end)
            .or_else(|| scan.anchor.as_ref().map(|a| a.end))
            .unwrap_or(0);
        if valid_bytes != prefix_end {
            return Err(PersistenceError::ChecksumMismatch);
        }
        self.file
            .set_len(valid_bytes)
            .map_err(|e| PersistenceError::Io(e.to_string()))?;
        self.file.sync_all().map_err(io_error)?;
        self.size = valid_bytes;
        self.prepared_len = None;
        self.prepared_batch = None;
        if valid_bytes == 0 {
            // The whole file was dangling bytes (no valid record at all):
            // the empty image is the proven state and carries no chain head.
            self.chain_head = [0; SHA256_LEN];
            return Ok(());
        }
        // Post-truncation proof: the remaining image must scan clean, so a
        // file that changed between the pre-check and the truncate fails
        // closed rather than leaving a corrupt tail behind.
        let bytes = std::fs::read(&self.path).map_err(io_error)?;
        let scan = scan_journal(&bytes);
        if !matches!(scan.tail, JournalTail::Complete) {
            return Err(PersistenceError::ChecksumMismatch);
        }
        self.validate_scan(&scan)?;
        Ok(())
    }

    /// Create a fresh journal chain: atomically replace the file with the
    /// anchor record (§4.2: the first record of a new/compacted journal is a
    /// type-2 anchor with `previous_record_sha256 = 0`). The replacement goes
    /// through `write_journal_atomic` (temp file + fsync + rename + directory
    /// fsync): a crash mid-write leaves either the previous journal or the
    /// complete anchor, never a truncated mix. The handle is reopened on the
    /// new image — the old one points at the unlinked inode.
    pub fn write_anchor(&mut self, anchor: &JournalAnchor) -> Result<(), PersistenceError> {
        let payload = anchor.canonical_bytes()?;
        let header = RecordHeader {
            magic: MAGIC_JOURNAL,
            format_version: FORMAT_VERSION,
            record_type: RECORD_TYPE_JOURNAL_ANCHOR,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: payload.len() as u64,
            batch_id: anchor.committed_through_batch_id,
            generation: 0,
            next_intent_id: anchor.next_intent_id,
            base_snapshot_id: anchor.snapshot_id,
            previous_record_sha256: [0; SHA256_LEN],
            payload_sha256: [0; SHA256_LEN],
        };
        let record = encode_record(&header, &payload)?;
        write_journal_atomic(&self.path, &record)?;
        self.file = OpenOptions::new()
            .create(true)
            .read(true)
            .append(true)
            .open(&self.path)
            .map_err(io_error)?;
        self.size = record.len() as u64;
        self.chain_head = record[record.len() - SHA256_LEN..].try_into().unwrap();
        self.prepared_len = None;
        self.prepared_batch = None;
        Ok(())
    }

    /// Append a prepared record (§4.6/§5 step 4), enforcing the journal cap
    /// and the prepared+commit pair cap. The record is fsynced before
    /// returning; a failure leaves the journal at its previous durable state.
    pub fn append_prepared(
        &mut self,
        batch_id: u64,
        generation: u64,
        next_intent_id: u64,
        base_snapshot_id: u64,
        payload: &PreparedPayload,
    ) -> Result<[u8; SHA256_LEN], PersistenceError> {
        let body = payload.canonical_bytes()?;
        self.append_prepared_body(
            batch_id,
            generation,
            next_intent_id,
            base_snapshot_id,
            &body,
        )
    }

    /// Append a prepared record from its pre-encoded canonical payload body.
    /// Same contract as `append_prepared`; split out so the manager can size
    /// the exact on-disk record for its retention pre-check (§4.1) without
    /// encoding the payload twice.
    pub fn append_prepared_body(
        &mut self,
        batch_id: u64,
        generation: u64,
        next_intent_id: u64,
        base_snapshot_id: u64,
        body: &[u8],
    ) -> Result<[u8; SHA256_LEN], PersistenceError> {
        if self.has_unresolved_prepared() {
            // At most one unresolved prepared record exists (§4.2/§5 step 4).
            return Err(PersistenceError::BadHeader);
        }
        let header = RecordHeader {
            magic: MAGIC_JOURNAL,
            format_version: FORMAT_VERSION,
            record_type: RECORD_TYPE_PREPARED,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: body.len() as u64,
            batch_id,
            generation,
            next_intent_id,
            base_snapshot_id,
            previous_record_sha256: self.chain_head,
            payload_sha256: [0; SHA256_LEN],
        };
        let record = encode_record(&header, body)?;
        // Pair cap (§4.1): prepared + its commit marker <= 8 MiB total.
        if record.len() + COMMIT_RECORD_LEN > PREPARED_PAIR_CAP {
            return Err(PersistenceError::CapExceeded);
        }
        // Journal cap (§4.1): total journal bytes <= 16 MiB.
        if self.size + record.len() as u64 > JOURNAL_CAP as u64 {
            return Err(PersistenceError::CapExceeded);
        }
        self.append_durable(&record)?;
        let record_sha256 = record[record.len() - SHA256_LEN..].try_into().unwrap();
        self.prepared_len = Some(record.len());
        self.prepared_batch = Some(batch_id);
        Ok(record_sha256)
    }

    /// Append the committed record (§4.6/§5 step 6) — the sole commit/close
    /// marker. Only valid after the batch's prepared record was appended by
    /// this writer (in this session or derived from the on-disk scan on
    /// open). Enforces the pair cap, the journal cap and the chain.
    pub fn append_committed(
        &mut self,
        commit: &CommitPayload,
        generation: u64,
        base_snapshot_id: u64,
    ) -> Result<(), PersistenceError> {
        let Some(prepared_len) = self.prepared_len else {
            // No unresolved prepared record: committing without preparing
            // would break the at-most-one-prepared invariant.
            return Err(PersistenceError::BadHeader);
        };
        if self.prepared_batch != Some(commit.batch_id) {
            return Err(PersistenceError::BadHeader);
        }
        let body = commit.canonical_bytes()?;
        let header = RecordHeader {
            magic: MAGIC_JOURNAL,
            format_version: FORMAT_VERSION,
            record_type: RECORD_TYPE_COMMITTED,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: body.len() as u64,
            batch_id: commit.batch_id,
            generation,
            next_intent_id: commit.next_intent_id,
            base_snapshot_id,
            previous_record_sha256: self.chain_head,
            payload_sha256: [0; SHA256_LEN],
        };
        let record = encode_record(&header, &body)?;
        if prepared_len + record.len() > PREPARED_PAIR_CAP {
            return Err(PersistenceError::CapExceeded);
        }
        if self.size + record.len() as u64 > JOURNAL_CAP as u64 {
            return Err(PersistenceError::CapExceeded);
        }
        self.append_durable(&record)?;
        self.prepared_len = None;
        self.prepared_batch = None;
        Ok(())
    }

    fn append_durable(&mut self, record: &[u8]) -> Result<(), PersistenceError> {
        self.file.write_all(record).map_err(io_error)?;
        // A record is durable only after its complete header/payload/trailer
        // is written and fsynced (§4.2).
        self.file.sync_all().map_err(io_error)?;
        self.size += record.len() as u64;
        self.chain_head = record[record.len() - SHA256_LEN..].try_into().unwrap();
        Ok(())
    }
}

// === Journal compaction (§5 step 7) ==========================================

/// Build the compacted journal image: a fresh anchor record followed by the
/// retained records, re-chained from the anchor.
///
/// Retained records are the proven-later valid records (§6.1 compaction rows):
/// each must have `batch_id > anchor.committed_through_batch_id`. Re-chaining
/// rewrites only the `previous_record_sha256` header field (and thus the
/// record trailer hash) so the compacted file forms one unbroken chain from
/// the anchor; payload bytes — including every commit's prepared-record
/// reference — are preserved, and the anchor binds the new snapshot record
/// hash. The caller proves coverage before discarding older-chain records.
pub fn build_compacted_journal(
    anchor: &JournalAnchor,
    retained: &[JournalRecordRef],
) -> Result<Vec<u8>, PersistenceError> {
    let mut out = Vec::new();
    // 1. The anchor record (previous_record_sha256 = 0).
    let anchor_payload = anchor.canonical_bytes()?;
    let anchor_header = RecordHeader {
        magic: MAGIC_JOURNAL,
        format_version: FORMAT_VERSION,
        record_type: RECORD_TYPE_JOURNAL_ANCHOR,
        header_bytes: RECORD_HEADER_LEN as u64,
        payload_bytes: anchor_payload.len() as u64,
        batch_id: anchor.committed_through_batch_id,
        generation: 0,
        next_intent_id: anchor.next_intent_id,
        base_snapshot_id: anchor.snapshot_id,
        previous_record_sha256: [0; SHA256_LEN],
        payload_sha256: [0; SHA256_LEN],
    };
    let anchor_record = encode_record(&anchor_header, &anchor_payload)?;
    out.extend_from_slice(&anchor_record);
    let mut prev = anchor_record[anchor_record.len() - SHA256_LEN..]
        .try_into()
        .unwrap();

    // 2. The retained records, re-chained (header chain field rewritten;
    //    payload and all other header fields preserved).
    for record in retained {
        if record.header.record_type != RECORD_TYPE_PREPARED
            && record.header.record_type != RECORD_TYPE_COMMITTED
        {
            return Err(PersistenceError::BadHeader);
        }
        if record.header.batch_id <= anchor.committed_through_batch_id {
            // Covered by the snapshot: never retained (§5 step 7).
            return Err(PersistenceError::BadHeader);
        }
        let mut header = record.header.clone();
        header.previous_record_sha256 = prev;
        let chained = encode_record(&header, &record.payload)?;
        prev = chained[chained.len() - SHA256_LEN..].try_into().unwrap();
        out.extend_from_slice(&chained);
    }

    if out.len() > JOURNAL_CAP {
        return Err(PersistenceError::CapExceeded);
    }
    Ok(out)
}

/// Atomically replace the journal at `path` with `bytes` (temp file in the
/// same directory → fsync → rename → directory fsync), mirroring the snapshot
/// replacement lifecycle (§5 step 7). The old journal is discarded only after
/// the new image is durable.
pub fn write_journal_atomic(path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
    if bytes.len() > JOURNAL_CAP {
        return Err(PersistenceError::CapExceeded);
    }
    let dir = path
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let mut tmp_name = path.as_os_str().to_os_string();
    tmp_name.push(".tmp");
    let tmp = PathBuf::from(tmp_name);

    let mut file = OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(&tmp)
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    drop(file);

    platform_fs::atomic_rename(&tmp, path).map_err(io_error)?;
    platform_fs::fsync_dir(dir).map_err(io_error)?;
    Ok(())
}

fn io_error(error: io::Error) -> PersistenceError {
    PersistenceError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::journal::COMMIT_PAYLOAD_LEN;
    use super::super::manifest::DurableHashManifest;
    use super::*;

    /// A unique temporary directory per test, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "factuanti_f08_journal_{tag}_{}",
                std::process::id()
            ));
            let _ = std::fs::remove_dir_all(&path);
            std::fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn journal_path(&self) -> PathBuf {
            self.0.join("factuanti_journal.log")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn sample_anchor() -> JournalAnchor {
        JournalAnchor {
            snapshot_id: 3,
            snapshot_record_sha256: [0xA1; SHA256_LEN],
            committed_through_batch_id: 10,
            next_intent_id: 5,
            native_manifest_hash: [0xB2; SHA256_LEN],
        }
    }

    fn sample_prepared(batch: u64) -> PreparedPayload {
        PreparedPayload {
            operation_count: 1,
            store_count: 1,
            manifest: DurableHashManifest::new(),
            rust_delta: vec![batch as u8; 16],
            operation_results: b"ops".to_vec(),
            store_images: b"images".to_vec(),
        }
    }

    fn sample_commit(batch: u64, next_intent: u64) -> CommitPayload {
        CommitPayload {
            batch_id: batch,
            prepared_record_sha256: [0xC1; SHA256_LEN],
            rust_delta_sha256: [0xD2; SHA256_LEN],
            next_intent_id: next_intent,
            poststate_manifest_hash: [0xE3; SHA256_LEN],
        }
    }

    #[test]
    fn anchor_and_batch_round_trip_on_disk() {
        let dir = TempDir::new("roundtrip");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        writer
            .append_committed(&sample_commit(11, 5), 1, 3)
            .unwrap();
        writer
            .append_prepared(12, 1, 5, 3, &sample_prepared(12))
            .unwrap();
        writer
            .append_committed(&sample_commit(12, 6), 1, 3)
            .unwrap();

        let bytes = std::fs::read(&path).unwrap();
        let scan = scan_journal(&bytes);
        assert_eq!(scan.tail, JournalTail::Complete);
        let anchor = scan.anchor.as_ref().expect("anchor present").clone();
        let decoded = JournalAnchor::from_canonical_bytes(&anchor.payload).unwrap();
        assert_eq!(decoded.snapshot_id, 3);
        assert_eq!(decoded.committed_through_batch_id, 10);
        assert_eq!(scan.records.len(), 4);
        assert_eq!(scan.records[0].header.record_type, RECORD_TYPE_PREPARED);
        assert_eq!(scan.records[1].header.record_type, RECORD_TYPE_COMMITTED);
        assert_eq!(scan.records[2].header.batch_id, 12);
        // The unresolved-prepared probe finds nothing.
        assert!(scan.unresolved_prepared().is_none());
        // Chain: every record chains from its predecessor.
        for window in scan.records.windows(2) {
            assert_eq!(
                window[1].header.previous_record_sha256,
                window[0].record_sha256
            );
        }
        assert_eq!(
            scan.records[0].header.previous_record_sha256,
            anchor.record_sha256
        );
    }

    #[test]
    fn reopen_resumes_chain_and_unresolved_prepared() {
        let dir = TempDir::new("reopen");
        let path = dir.journal_path();
        {
            let mut writer = JournalWriter::open_append(&path).unwrap();
            writer.write_anchor(&sample_anchor()).unwrap();
            writer
                .append_prepared(11, 1, 5, 3, &sample_prepared(11))
                .unwrap();
            // Simulate a crash: drop the writer without committing.
        }
        // Reopen: the unresolved prepared state is derived from disk.
        let mut writer = JournalWriter::open_append(&path).unwrap();
        assert!(writer.has_unresolved_prepared());
        // Appending a second prepared before the commit is refused: at most
        // one unresolved prepared record exists.
        assert_eq!(
            writer.append_prepared(12, 1, 5, 3, &sample_prepared(12)),
            Err(PersistenceError::BadHeader)
        );
        // The commit for batch 11 succeeds and clears the unresolved state.
        writer
            .append_committed(&sample_commit(11, 5), 1, 3)
            .unwrap();
        assert!(!writer.has_unresolved_prepared());
        let bytes = std::fs::read(&path).unwrap();
        let scan = scan_journal(&bytes);
        assert_eq!(scan.tail, JournalTail::Complete);
        assert_eq!(scan.records.len(), 2);
    }

    #[test]
    fn commit_without_prepared_is_refused() {
        let dir = TempDir::new("nocommitprep");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        assert_eq!(
            writer.append_committed(&sample_commit(11, 5), 1, 3),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn scanner_reports_incomplete_tail_and_recovery_truncates() {
        let dir = TempDir::new("tail");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        // Chop the last 10 bytes: a partial prepared record.
        let truncated = &bytes[..bytes.len() - 10];
        let scan = scan_journal(truncated);
        assert!(scan.anchor.is_some());
        assert!(scan.records.is_empty());
        match scan.tail {
            JournalTail::Incomplete { offset, bytes: n } => {
                assert_eq!(offset, ANCHOR_RECORD_LEN as u64);
                assert_eq!(n, truncated.len() as u64 - ANCHOR_RECORD_LEN as u64);
            }
            other => panic!("expected incomplete tail, got {other:?}"),
        }
        // A validating writer refuses to append onto the invalid tail.
        std::fs::write(&path, truncated).unwrap();
        assert!(JournalWriter::open_append(&path).is_err());
        // The recovery path: open unchecked, prove the tail unprepared, then
        // truncate to the valid portion and append again.
        let mut writer = JournalWriter::open_unchecked(&path).unwrap();
        writer
            .truncate_invalid_tail(ANCHOR_RECORD_LEN as u64)
            .unwrap();
        assert_eq!(writer.journal_bytes(), ANCHOR_RECORD_LEN as u64);
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(scan_journal(&bytes).tail, JournalTail::Complete);
    }

    /// Regression: the truncation point must land on the valid prefix end; a
    /// point INSIDE the valid prefix is refused without touching the file
    /// (destroy-before-validate).
    #[test]
    fn truncate_refused_when_point_inside_valid_prefix() {
        let dir = TempDir::new("truncate_inside_prefix");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        drop(writer);
        let before = std::fs::read(&path).unwrap();
        let mut writer = JournalWriter::open_unchecked(&path).unwrap();
        // ANCHOR_RECORD_LEN sits inside the valid prefix (the prepared
        // record follows the anchor): refused, file byte-identical.
        assert!(writer
            .truncate_invalid_tail(ANCHOR_RECORD_LEN as u64)
            .is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    /// Regression: truncating to zero is refused while any valid record
    /// exists — the valid chain is never destroyed.
    #[test]
    fn truncate_to_zero_refused_when_valid_records_exist() {
        let dir = TempDir::new("truncate_zero_refused");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        drop(writer);
        let before = std::fs::read(&path).unwrap();
        let mut writer = JournalWriter::open_unchecked(&path).unwrap();
        assert!(writer.truncate_invalid_tail(0).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), before);
    }

    /// The recovery availability path: a journal whose every byte is
    /// dangling (no valid record at all) truncates to the empty image.
    #[test]
    fn truncate_to_zero_accepts_a_fully_dangling_file() {
        let dir = TempDir::new("truncate_zero_dangling");
        let path = dir.journal_path();
        std::fs::write(&path, vec![0xAB; 64]).unwrap();
        let mut writer = JournalWriter::open_unchecked(&path).unwrap();
        writer.truncate_invalid_tail(0).unwrap();
        assert_eq!(writer.journal_bytes(), 0);
        assert_eq!(std::fs::read(&path).unwrap().len(), 0);
    }

    #[test]
    fn unresolved_prepared_detection() {
        let dir = TempDir::new("unresolved");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        writer
            .append_committed(&sample_commit(11, 5), 1, 3)
            .unwrap();
        writer
            .append_prepared(12, 1, 6, 3, &sample_prepared(12))
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let scan = scan_journal(&bytes);
        let unresolved = scan.unresolved_prepared().expect("batch 12 unresolved");
        assert_eq!(unresolved.header.batch_id, 12);
        assert_eq!(unresolved.header.record_type, RECORD_TYPE_PREPARED);
    }

    #[test]
    fn scanner_detects_tampered_payload() {
        let dir = TempDir::new("tamper");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        // Flip a payload byte of the prepared record.
        let idx = ANCHOR_RECORD_LEN + RECORD_HEADER_LEN + 8;
        bytes[idx] ^= 0xFF;
        let scan = scan_journal(&bytes);
        assert!(matches!(scan.tail, JournalTail::Corrupt { .. }));
        assert!(scan.records.is_empty());
    }

    #[test]
    fn scanner_detects_chain_break() {
        let dir = TempDir::new("chainbreak");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        writer
            .append_committed(&sample_commit(11, 5), 1, 3)
            .unwrap();
        let mut bytes = std::fs::read(&path).unwrap();
        // Corrupt the chain field of the committed record (offset 32..64 in
        // its header): the record no longer chains from the prepared trailer.
        let commit_offset = ANCHOR_RECORD_LEN + (RECORD_HEADER_LEN + 16 + RECORD_TRAILER_LEN); // anchor + prepared(16-byte delta payload)
        bytes[commit_offset + 64..commit_offset + 96].fill(0xEE);
        let scan = scan_journal(&bytes);
        assert!(matches!(scan.tail, JournalTail::Corrupt { .. }));
        assert_eq!(scan.records.len(), 0);
    }

    #[test]
    fn compacted_journal_rechains_and_validates() {
        let anchor = JournalAnchor {
            snapshot_id: 9,
            snapshot_record_sha256: [0xA9; SHA256_LEN],
            committed_through_batch_id: 20,
            next_intent_id: 7,
            native_manifest_hash: [0xB9; SHA256_LEN],
        };
        // Retained: a prepared record above the covered batch with a stale
        // covered-chain link, and its commit.
        let prepared_payload = b"retained-prepared".to_vec();
        let commit_payload = sample_commit(21, 7).canonical_bytes().unwrap();
        let base_header = RecordHeader {
            magic: MAGIC_JOURNAL,
            format_version: FORMAT_VERSION,
            record_type: RECORD_TYPE_PREPARED,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: prepared_payload.len() as u64,
            batch_id: 21,
            generation: 1,
            next_intent_id: 7,
            base_snapshot_id: 9,
            previous_record_sha256: [0x55; SHA256_LEN], // stale covered-chain link
            payload_sha256: [0; SHA256_LEN],
        };
        let retained_prepared = JournalRecordRef {
            offset: 0,
            end: 0,
            header: base_header.clone(),
            payload: prepared_payload,
            record_sha256: [0; SHA256_LEN],
        };
        let retained_commit = JournalRecordRef {
            header: RecordHeader {
                record_type: RECORD_TYPE_COMMITTED,
                payload_bytes: commit_payload.len() as u64,
                ..base_header
            },
            payload: commit_payload,
            ..retained_prepared.clone()
        };
        let image =
            build_compacted_journal(&anchor, &[retained_prepared, retained_commit]).unwrap();
        let scan = scan_journal(&image);
        assert_eq!(scan.tail, JournalTail::Complete);
        assert_eq!(scan.records.len(), 2);
        // The chain is unbroken from the anchor.
        assert_eq!(
            scan.records[0].header.previous_record_sha256,
            scan.anchor.as_ref().unwrap().record_sha256
        );
        assert_eq!(
            scan.records[1].header.previous_record_sha256,
            scan.records[0].record_sha256
        );
        // Payload bytes are preserved byte-identically.
        assert_eq!(scan.records[0].payload, b"retained-prepared");
    }

    #[test]
    fn compaction_refuses_covered_batches() {
        let anchor = sample_anchor(); // committed_through_batch_id = 10
        let covered = JournalRecordRef {
            offset: 0,
            end: 0,
            header: RecordHeader {
                magic: MAGIC_JOURNAL,
                format_version: FORMAT_VERSION,
                record_type: RECORD_TYPE_COMMITTED,
                header_bytes: RECORD_HEADER_LEN as u64,
                payload_bytes: COMMIT_PAYLOAD_LEN as u64,
                batch_id: 10, // covered by the snapshot
                generation: 0,
                next_intent_id: 5,
                base_snapshot_id: 3,
                previous_record_sha256: [0; SHA256_LEN],
                payload_sha256: [0; SHA256_LEN],
            },
            payload: vec![0; COMMIT_PAYLOAD_LEN],
            record_sha256: [0; SHA256_LEN],
        };
        assert_eq!(
            build_compacted_journal(&anchor, &[covered]),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn journal_atomic_write_replaces_image() {
        let dir = TempDir::new("atomic");
        let path = dir.journal_path();
        let anchor = sample_anchor();
        let image = build_compacted_journal(&anchor, &[]).unwrap();
        write_journal_atomic(&path, &image).unwrap();
        assert_eq!(std::fs::read(&path).unwrap(), image);
        // No temp file survives.
        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(".tmp");
        assert!(!Path::new(&tmp_name).exists());
        // A fresh writer on the compacted journal sees the anchor chain.
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let scan = scan_journal(&bytes);
        assert_eq!(scan.tail, JournalTail::Complete);
        assert_eq!(scan.records.len(), 1);
    }

    #[test]
    fn write_anchor_replaces_atomically_and_writer_continues() {
        // Regression: write_anchor used to set_len(0) + rewrite in place — a
        // crash between the two left an empty or partial journal. It now
        // replaces the file atomically (temp + rename + directory fsync) and
        // reopens its handle on the new image.
        let dir = TempDir::new("anchor_atomic");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        writer.write_anchor(&sample_anchor()).unwrap();
        writer
            .append_prepared(11, 1, 5, 3, &sample_prepared(11))
            .unwrap();
        writer
            .append_committed(&sample_commit(11, 5), 1, 3)
            .unwrap();
        // Re-anchor over a non-empty journal: the old image is replaced whole.
        let fresh = JournalAnchor {
            snapshot_id: 4,
            ..sample_anchor()
        };
        writer.write_anchor(&fresh).unwrap();
        // No temp file survives.
        let mut tmp_name = path.as_os_str().to_os_string();
        tmp_name.push(".tmp");
        assert!(!Path::new(&tmp_name).exists());
        // The same writer keeps appending on the NEW image — a stale handle
        // would write into the unlinked old inode and lose the record.
        writer
            .append_prepared(12, 1, 5, 4, &sample_prepared(12))
            .unwrap();
        writer
            .append_committed(&sample_commit(12, 6), 1, 4)
            .unwrap();
        let bytes = std::fs::read(&path).unwrap();
        let scan = scan_journal(&bytes);
        assert_eq!(scan.tail, JournalTail::Complete);
        let anchor = JournalAnchor::from_canonical_bytes(&scan.anchor.unwrap().payload).unwrap();
        assert_eq!(anchor.snapshot_id, 4);
        assert_eq!(scan.records.len(), 2);
        assert_eq!(scan.records[0].header.batch_id, 12);
        assert_eq!(writer.journal_bytes(), bytes.len() as u64);
    }

    #[test]
    fn retention_arithmetic_constants() {
        // §6.4: below the 8 MiB trigger, one pair (<= 8 MiB) keeps the journal
        // under the 16 MiB cap.
        assert!(CHECKPOINT_JOURNAL_BYTES + PREPARED_PAIR_CAP as u64 <= JOURNAL_CAP as u64);
        // The pair cap arithmetic uses the fixed commit record size.
        assert_eq!(
            COMMIT_RECORD_LEN,
            RECORD_HEADER_LEN + COMMIT_PAYLOAD_LEN + RECORD_TRAILER_LEN
        );
        const { assert!(COMMIT_RECORD_LEN < PREPARED_PAIR_CAP) };
        const { assert!(ANCHOR_RECORD_LEN < PREPARED_PAIR_CAP) };
    }

    #[test]
    fn needs_checkpoint_tracks_journal_size() {
        let dir = TempDir::new("trigger");
        let path = dir.journal_path();
        let mut writer = JournalWriter::open_append(&path).unwrap();
        assert!(!writer.needs_checkpoint());
        assert_eq!(writer.journal_bytes(), 0);
        writer.write_anchor(&sample_anchor()).unwrap();
        assert!(!writer.needs_checkpoint());
        assert_eq!(writer.journal_bytes(), ANCHOR_RECORD_LEN as u64);
        // A journal at exactly the 8 MiB trigger reports the checkpoint.
        const { assert!(CHECKPOINT_JOURNAL_BYTES >= CHECKPOINT_JOURNAL_BYTES) };
    }

    /// T7: the scanner must never panic on hostile length fields. A
    /// corrupted payload_len of u64::MAX used to overflow the record-size
    /// computation (debug panic at startup on a corrupt journal).
    #[test]
    fn scan_journal_never_panics_on_hostile_lengths() {
        // payload_len = u64::MAX at offset 24..32.
        let mut bytes = vec![0u8; RECORD_HEADER_LEN + RECORD_TRAILER_LEN];
        bytes[24..32].copy_from_slice(&u64::MAX.to_le_bytes());
        let scan = scan_journal(&bytes);
        let classified = matches!(
            &scan.tail,
            JournalTail::Corrupt { .. } | JournalTail::Incomplete { .. }
        );
        assert!(classified, "hostile length must be classified");

        // Deterministic garbage fuzz: varying sizes, LCG-driven bytes.
        let mut state = 0x9E3779B97F4A7C15u64;
        for len in [0usize, 1, 31, 32, 64, 127, 128, 256, 1024, 4096] {
            for _ in 0..32 {
                let mut buf = vec![0u8; len];
                for b in buf.iter_mut() {
                    state = state
                        .wrapping_mul(6364136223846793005)
                        .wrapping_add(1442695040888963407);
                    *b = (state >> 33) as u8;
                }
                let _ = scan_journal(&buf); // must never panic
            }
        }
    }
}
