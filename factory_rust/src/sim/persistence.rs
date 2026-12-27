// F08 persistence foundation (step 1): bounded little-endian codecs, SHA-256
// hashing and the common record header/trailer framing (guide 11b §F08 §4.2).
//
// This is the serialization substrate every later F08 piece builds on: the
// snapshot payload, journal anchor, prepared/committed records, native store
// images and the durable-hash manifest all reuse these bounded codecs, the
// domain-separated hashes and the §4.2 record framing. It is STAGED ahead of
// those codecs (which are its consumers); until they land it is exercised only
// by its own tests, hence the module-level dead-code allow — removed once a
// snapshot/journal codec consumes it.
//
// No serde/bincode and no panic on malformed input: every reader returns a
// typed `PersistenceError` and prevalidates counts/lengths against the buffer
// before any allocation. All integers are little-endian (§4).

#![allow(dead_code)] // F08 step 1: staged for the snapshot/journal codecs.

use sha2::{Digest, Sha256};
use std::fmt;

/// A live native-store probe (§6.1): the canonical bytes of the store's
/// current durable contents for (store_class, key), or `None` when the store
/// is unreadable or absent. The adapter supplies it at recovery/verification.
pub type StoreProbe<'a> =
    &'a dyn Fn(u32 /*store_class*/, &[u8] /*key*/) -> Option<Vec<u8>>;

// F08 step 2+: the snapshot/journal lifecycle, the recovery decision engine
// and the delta/result/store-image codecs build on the framing below.
pub mod journal;
pub mod journal_file;
pub mod manager;
pub mod manifest;
pub mod migrate;
pub mod native_store;
pub mod operation_results;
mod platform_fs;
pub mod recovery;
pub mod rust_delta;
pub mod sections;
pub mod snapshot_db;
pub mod snapshot_file;
pub mod snapshot_payload;

/// SHA-256 digest length in bytes (§4.2).
pub const SHA256_LEN: usize = 32;

/// Typed persistence errors. Readers return these for every malformed input;
/// nothing panics or clamps across the persistence boundary.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PersistenceError {
    /// The buffer is too short for the requested read.
    Truncated,
    /// A count/length overflows the remaining buffer or a usize conversion.
    Overflow,
    /// A count exceeds the format allocation cap (absurd value).
    BadCount,
    /// A size cap (snapshot/record/journal) would be exceeded.
    CapExceeded,
    /// Wrong file/record magic.
    BadMagic,
    /// Unsupported format or section version.
    BadVersion,
    /// A stored string field was not valid UTF-8.
    BadString,
    /// Malformed header (bad length field, misaligned offset, ...).
    BadHeader,
    /// A payload/record/chain hash did not match.
    ChecksumMismatch,
    /// The world is in read-only recovery mode (quarantine or cap exceeded):
    /// every mutator refuses explicitly, and ticks produce no mutations.
    ReadOnly,
    /// An underlying filesystem I/O failure (carries the engine message). A
    /// failed save returns this and leaves the previous good state intact.
    Io(String),
}

impl fmt::Display for PersistenceError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated => f.write_str("buffer truncated"),
            Self::Overflow => f.write_str("length/count overflows the buffer"),
            Self::BadCount => f.write_str("absurd count"),
            Self::CapExceeded => f.write_str("size cap exceeded"),
            Self::BadMagic => f.write_str("bad magic"),
            Self::BadVersion => f.write_str("unsupported version"),
            Self::BadString => f.write_str("invalid UTF-8 string field"),
            Self::BadHeader => f.write_str("malformed header"),
            Self::ChecksumMismatch => f.write_str("checksum mismatch"),
            Self::ReadOnly => f.write_str("world is in read-only recovery mode"),
            Self::Io(message) => write!(f, "I/O error: {message}"),
        }
    }
}

impl std::error::Error for PersistenceError {}

/// A bounded little-endian writer. Every push checks the remaining capacity, so
/// a malformed payload can never grow the buffer past its cap.
#[derive(Debug, Clone)]
pub struct LeWriter {
    buf: Vec<u8>,
    cap: usize,
}

impl LeWriter {
    /// A writer capped at `cap` bytes (the format's record/snapshot cap).
    pub fn new(cap: usize) -> Self {
        Self {
            buf: Vec::new(),
            cap,
        }
    }

    pub fn len(&self) -> usize {
        self.buf.len()
    }

    pub fn is_empty(&self) -> bool {
        self.buf.is_empty()
    }

    fn reserve(&mut self, n: usize) -> Result<(), PersistenceError> {
        // checked_add rejects a huge `n` before the capacity comparison.
        let needed = self
            .buf
            .len()
            .checked_add(n)
            .ok_or(PersistenceError::Overflow)?;
        if needed > self.cap {
            return Err(PersistenceError::CapExceeded);
        }
        Ok(())
    }

    pub fn write_u8(&mut self, v: u8) -> Result<(), PersistenceError> {
        self.reserve(1)?;
        self.buf.push(v);
        Ok(())
    }

    pub fn write_u16(&mut self, v: u16) -> Result<(), PersistenceError> {
        self.reserve(2)?;
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn write_u32(&mut self, v: u32) -> Result<(), PersistenceError> {
        self.reserve(4)?;
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn write_u64(&mut self, v: u64) -> Result<(), PersistenceError> {
        self.reserve(8)?;
        self.buf.extend_from_slice(&v.to_le_bytes());
        Ok(())
    }

    pub fn write_i32(&mut self, v: i32) -> Result<(), PersistenceError> {
        self.write_u32(v as u32)
    }

    pub fn write_i16(&mut self, v: i16) -> Result<(), PersistenceError> {
        self.write_u16(v as u16)
    }

    pub fn write_bytes(&mut self, v: &[u8]) -> Result<(), PersistenceError> {
        self.reserve(v.len())?;
        self.buf.extend_from_slice(v);
        Ok(())
    }

    /// Consume the writer, returning the bounded buffer.
    pub fn into_inner(self) -> Vec<u8> {
        self.buf
    }
}

/// A bounded little-endian reader over a fixed buffer. Every read checks the
/// remaining bytes first; a length is validated against the remainder before any
/// copy, so an absurd count is rejected rather than over-allocating.
#[derive(Debug)]
pub struct LeReader<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> LeReader<'a> {
    pub fn new(buf: &'a [u8]) -> Self {
        Self { buf, pos: 0 }
    }

    pub fn remaining(&self) -> usize {
        self.buf.len() - self.pos
    }

    pub fn position(&self) -> usize {
        self.pos
    }

    fn take(&mut self, n: usize) -> Result<&'a [u8], PersistenceError> {
        let end = self.pos.checked_add(n).ok_or(PersistenceError::Overflow)?;
        if end > self.buf.len() {
            return Err(PersistenceError::Truncated);
        }
        let slice = &self.buf[self.pos..end];
        self.pos = end;
        Ok(slice)
    }

    /// Read exactly `N` bytes into a fixed array (infallible once `take`
    /// succeeds, since the slice length is exactly `N`).
    pub fn read_array<const N: usize>(&mut self) -> Result<[u8; N], PersistenceError> {
        let mut arr = [0u8; N];
        arr.copy_from_slice(self.take(N)?);
        Ok(arr)
    }

    pub fn read_u8(&mut self) -> Result<u8, PersistenceError> {
        Ok(self.take(1)?[0])
    }

    pub fn read_u16(&mut self) -> Result<u16, PersistenceError> {
        let mut a = [0u8; 2];
        a.copy_from_slice(self.take(2)?);
        Ok(u16::from_le_bytes(a))
    }

    pub fn read_u32(&mut self) -> Result<u32, PersistenceError> {
        let mut a = [0u8; 4];
        a.copy_from_slice(self.take(4)?);
        Ok(u32::from_le_bytes(a))
    }

    pub fn read_u64(&mut self) -> Result<u64, PersistenceError> {
        let mut a = [0u8; 8];
        a.copy_from_slice(self.take(8)?);
        Ok(u64::from_le_bytes(a))
    }

    pub fn read_i32(&mut self) -> Result<i32, PersistenceError> {
        Ok(self.read_u32()? as i32)
    }

    pub fn read_i16(&mut self) -> Result<i16, PersistenceError> {
        Ok(self.read_u16()? as i16)
    }

    pub fn read_bytes(&mut self, n: usize) -> Result<&'a [u8], PersistenceError> {
        self.take(n)
    }

    /// Read `n` bytes as an owned vector. `n` is bounded by the buffer (checked
    /// in `take`), so this never over-allocates from an absurd count.
    pub fn read_vec(&mut self, n: usize) -> Result<Vec<u8>, PersistenceError> {
        Ok(self.take(n)?.to_vec())
    }
}

/// SHA-256 of `data` (§4.2/§4.4).
pub fn sha256(data: &[u8]) -> [u8; SHA256_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hasher.finalize().into()
}

/// Domain-separated SHA-256 (§4.4): hash `domain || data` so identical bytes
/// under different domains (map / player / manifest) never collide.
pub fn sha256_domain(domain: &[u8], data: &[u8]) -> [u8; SHA256_LEN] {
    let mut hasher = Sha256::new();
    hasher.update(domain);
    hasher.update(data);
    hasher.finalize().into()
}

// === Common record framing (§4.2) ===========================================
//
// Every snapshot/journal record is a 128-byte header, the payload, then a
// 32-byte trailer. `previous_record_sha256` chains records within a file; the
// trailer `record_sha256 = SHA256(header || payload)` seals the record. Magic,
// record type, chain linkage and batch monotonicity are validated by the
// snapshot/journal readers (contextual); this framing validates the structural
// invariants and the payload/record hashes.

/// Fixed header length (§4.2).
pub const RECORD_HEADER_LEN: usize = 128;
/// Trailer length: one SHA-256 (§4.2).
pub const RECORD_TRAILER_LEN: usize = SHA256_LEN;
/// Snapshot file magic (§4.2).
pub const MAGIC_SNAPSHOT: [u8; 8] = *b"FACTSIM\0";
/// Journal file magic (§4.2).
pub const MAGIC_JOURNAL: [u8; 8] = *b"FACTJNL\0";
/// Initial format version (§4.2).
pub const FORMAT_VERSION: u32 = 1;

/// The `record_type` field values (§4.2).
pub const RECORD_TYPE_SNAPSHOT: u32 = 1;
pub const RECORD_TYPE_JOURNAL_ANCHOR: u32 = 2;
pub const RECORD_TYPE_PREPARED: u32 = 3;
pub const RECORD_TYPE_COMMITTED: u32 = 4;

/// The decoded common record header (§4.2 field layout, little-endian).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecordHeader {
    pub magic: [u8; 8],
    pub format_version: u32,
    pub record_type: u32,
    pub header_bytes: u64,
    pub payload_bytes: u64,
    pub batch_id: u64,
    pub generation: u64,
    pub next_intent_id: u64,
    pub base_snapshot_id: u64,
    pub previous_record_sha256: [u8; SHA256_LEN],
    pub payload_sha256: [u8; SHA256_LEN],
}

impl RecordHeader {
    /// Encode the 128-byte header into `w` at the exact §4.2 offsets.
    fn encode(&self, w: &mut LeWriter) -> Result<(), PersistenceError> {
        w.write_bytes(&self.magic)?;
        w.write_u32(self.format_version)?;
        w.write_u32(self.record_type)?;
        w.write_u64(self.header_bytes)?;
        w.write_u64(self.payload_bytes)?;
        w.write_u64(self.batch_id)?;
        w.write_u64(self.generation)?;
        w.write_u64(self.next_intent_id)?;
        w.write_u64(self.base_snapshot_id)?;
        w.write_bytes(&self.previous_record_sha256)?;
        w.write_bytes(&self.payload_sha256)?;
        Ok(())
    }

    /// Decode + validate a 128-byte header from `r` (structural invariants).
    fn decode(r: &mut LeReader) -> Result<Self, PersistenceError> {
        let magic = r.read_array()?;
        let format_version = r.read_u32()?;
        let record_type = r.read_u32()?;
        let header_bytes = r.read_u64()?;
        let payload_bytes = r.read_u64()?;
        let batch_id = r.read_u64()?;
        let generation = r.read_u64()?;
        let next_intent_id = r.read_u64()?;
        let base_snapshot_id = r.read_u64()?;
        let previous_record_sha256 = r.read_array()?;
        let payload_sha256 = r.read_array()?;
        if header_bytes != RECORD_HEADER_LEN as u64 {
            return Err(PersistenceError::BadHeader);
        }
        if format_version != FORMAT_VERSION {
            return Err(PersistenceError::BadVersion);
        }
        Ok(Self {
            magic,
            format_version,
            record_type,
            header_bytes,
            payload_bytes,
            batch_id,
            generation,
            next_intent_id,
            base_snapshot_id,
            previous_record_sha256,
            payload_sha256,
        })
    }
}

/// Encode a complete record: 128-byte header + payload + 32-byte trailer.
///
/// `payload_sha256` is computed from `payload` (the header field is overwritten)
/// and the trailer `record_sha256 = SHA256(header || payload)`. The caller
/// supplies the logical header fields (including `previous_record_sha256` for
/// the chain) and a `payload_bytes` that matches `payload`.
pub fn encode_record(header: &RecordHeader, payload: &[u8]) -> Result<Vec<u8>, PersistenceError> {
    if header.header_bytes != RECORD_HEADER_LEN as u64 {
        return Err(PersistenceError::BadHeader);
    }
    if header.payload_bytes != payload.len() as u64 {
        return Err(PersistenceError::BadHeader);
    }
    let mut full = header.clone();
    full.payload_sha256 = sha256(payload);

    let mut hw = LeWriter::new(RECORD_HEADER_LEN);
    full.encode(&mut hw)?;
    let header_bytes = hw.into_inner();
    debug_assert_eq!(header_bytes.len(), RECORD_HEADER_LEN);

    let mut sealed = Vec::with_capacity(header_bytes.len() + payload.len());
    sealed.extend_from_slice(&header_bytes);
    sealed.extend_from_slice(payload);
    let record_sha256 = sha256(&sealed);

    let mut out = Vec::with_capacity(sealed.len() + RECORD_TRAILER_LEN);
    out.extend_from_slice(&sealed);
    out.extend_from_slice(&record_sha256);
    Ok(out)
}

/// Decode + fully validate a complete record (§4.2): structural header
/// invariants, total length, the payload hash and the trailer record hash.
/// Returns the header and an owned copy of the payload.
pub fn decode_record(buf: &[u8]) -> Result<(RecordHeader, Vec<u8>), PersistenceError> {
    if buf.len() < RECORD_HEADER_LEN + RECORD_TRAILER_LEN {
        return Err(PersistenceError::Truncated);
    }
    let mut r = LeReader::new(buf);
    let header = RecordHeader::decode(&mut r)?;

    // Validate the payload length against the remaining buffer before copying.
    let payload_len = header.payload_bytes;
    let needed = payload_len
        .checked_add(RECORD_TRAILER_LEN as u64)
        .ok_or(PersistenceError::Overflow)?;
    if (r.remaining() as u64) < needed {
        return Err(PersistenceError::Truncated);
    }
    let payload = r.read_vec(payload_len as usize)?;

    if sha256(&payload) != header.payload_sha256 {
        return Err(PersistenceError::ChecksumMismatch);
    }

    let trailer = r.read_array()?;
    let mut sealed = Vec::with_capacity(RECORD_HEADER_LEN + payload.len());
    sealed.extend_from_slice(&buf[..RECORD_HEADER_LEN]);
    sealed.extend_from_slice(&payload);
    if trailer != sha256(&sealed) {
        return Err(PersistenceError::ChecksumMismatch);
    }
    Ok((header, payload))
}

#[cfg(test)]
mod tests {
    use super::*;

    // === SHA-256 known-answer vectors (§4.4) ================================

    fn hex(b: &[u8; 32]) -> String {
        b.iter().map(|x| format!("{:02x}", x)).collect()
    }

    #[test]
    fn sha256_known_answer_vectors() {
        // NIST vectors for the empty input and "abc".
        assert_eq!(
            hex(&sha256(b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&sha256(b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn sha256_domain_separates() {
        let data = b"same bytes";
        let plain = sha256(data);
        let map = sha256_domain(b"factuanti.native.map.v1\0", data);
        let player = sha256_domain(b"factuanti.native.player.v1\0", data);
        assert_ne!(plain, map, "domain must change the digest");
        assert_ne!(map, player, "different domains must differ");
        // domain || data equals a plain hash of the concatenation.
        assert_eq!(map, sha256(b"factuanti.native.map.v1\0same bytes"));
    }

    // === Bounded LE codec ===================================================

    #[test]
    fn le_codec_round_trip() {
        let mut w = LeWriter::new(1024);
        w.write_u8(0xAB).unwrap();
        w.write_u16(0xCDEF).unwrap();
        w.write_u32(0x1234_5678).unwrap();
        w.write_u64(0xdead_beef_cafe_1234).unwrap();
        w.write_i32(-42).unwrap();
        w.write_bytes(b"hi").unwrap();
        let bytes = w.into_inner();

        let mut r = LeReader::new(&bytes);
        assert_eq!(r.read_u8().unwrap(), 0xAB);
        assert_eq!(r.read_u16().unwrap(), 0xCDEF);
        assert_eq!(r.read_u32().unwrap(), 0x1234_5678);
        assert_eq!(r.read_u64().unwrap(), 0xdead_beef_cafe_1234);
        assert_eq!(r.read_i32().unwrap(), -42);
        assert_eq!(r.read_bytes(2).unwrap(), b"hi");
        assert_eq!(r.remaining(), 0);
        // Little-endian byte order on the wire.
        assert_eq!(&bytes[1..3], &[0xEF, 0xCD]);
    }

    #[test]
    fn le_reader_rejects_truncation() {
        let bytes = [0x01, 0x02, 0x03];
        let mut r = LeReader::new(&bytes);
        assert_eq!(r.read_u8().unwrap(), 1);
        assert_eq!(r.read_u16().unwrap(), 0x0302);
        // Nothing left: every read is Truncated, never a panic.
        assert_eq!(r.read_u8(), Err(PersistenceError::Truncated));
        assert_eq!(r.read_u32(), Err(PersistenceError::Truncated));
    }

    #[test]
    fn le_writer_enforces_cap() {
        let mut w = LeWriter::new(4);
        w.write_u32(1).unwrap(); // exactly fills the cap
        assert_eq!(w.write_u8(2), Err(PersistenceError::CapExceeded));
        assert_eq!(w.len(), 4);
    }

    #[test]
    fn le_reader_rejects_overlong_length() {
        // A 3-byte buffer cannot yield a 64-byte read (no over-allocation).
        let bytes = [0u8; 3];
        let mut r = LeReader::new(&bytes);
        assert_eq!(r.read_vec(64), Err(PersistenceError::Truncated));
    }

    // === Common record framing (§4.2) =======================================

    fn sample_header(payload_len: usize, record_type: u32) -> RecordHeader {
        RecordHeader {
            magic: MAGIC_JOURNAL,
            format_version: FORMAT_VERSION,
            record_type,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: payload_len as u64,
            batch_id: 7,
            generation: 3,
            next_intent_id: 11,
            base_snapshot_id: 2,
            previous_record_sha256: [0xA5; SHA256_LEN],
            payload_sha256: [0; SHA256_LEN], // recomputed by encode_record
        }
    }

    #[test]
    fn record_round_trip() {
        let payload = b"a committed prepared payload".to_vec();
        let header = sample_header(payload.len(), RECORD_TYPE_PREPARED);
        let encoded = encode_record(&header, &payload).unwrap();
        assert_eq!(
            encoded.len(),
            RECORD_HEADER_LEN + payload.len() + RECORD_TRAILER_LEN
        );

        let (decoded_header, decoded_payload) = decode_record(&encoded).unwrap();
        assert_eq!(decoded_payload, payload);
        assert_eq!(decoded_header.record_type, RECORD_TYPE_PREPARED);
        assert_eq!(decoded_header.batch_id, 7);
        assert_eq!(decoded_header.next_intent_id, 11);
        assert_eq!(decoded_header.magic, MAGIC_JOURNAL);
        assert_eq!(decoded_header.payload_sha256, sha256(&payload));
    }

    #[test]
    fn record_detects_payload_tamper() {
        let payload = b"payload bytes".to_vec();
        let header = sample_header(payload.len(), RECORD_TYPE_SNAPSHOT);
        let mut encoded = encode_record(&header, &payload).unwrap();
        // Flip a payload byte (just past the header).
        let idx = RECORD_HEADER_LEN;
        encoded[idx] ^= 0xFF;
        assert_eq!(
            decode_record(&encoded),
            Err(PersistenceError::ChecksumMismatch)
        );
    }

    #[test]
    fn record_detects_trailer_tamper() {
        let payload = b"payload bytes".to_vec();
        let header = sample_header(payload.len(), RECORD_TYPE_COMMITTED);
        let mut encoded = encode_record(&header, &payload).unwrap();
        // Flip the last trailer byte (the record hash).
        let last = encoded.len() - 1;
        encoded[last] ^= 0x01;
        assert_eq!(
            decode_record(&encoded),
            Err(PersistenceError::ChecksumMismatch)
        );
    }

    #[test]
    fn record_rejects_bad_version_and_header() {
        let payload = b"x".to_vec();
        let mut header = sample_header(payload.len(), RECORD_TYPE_PREPARED);
        header.format_version = FORMAT_VERSION + 1;
        let encoded = encode_record(&header, &payload).unwrap();
        assert_eq!(decode_record(&encoded), Err(PersistenceError::BadVersion));

        // A header_bytes field other than 128 is malformed.
        let mut header = sample_header(payload.len(), RECORD_TYPE_PREPARED);
        header.header_bytes = 64;
        // encode_record refuses to build it (structural invariant).
        assert_eq!(
            encode_record(&header, &payload),
            Err(PersistenceError::BadHeader)
        );
    }

    #[test]
    fn record_rejects_truncated_buffer() {
        let payload = b"payload".to_vec();
        let header = sample_header(payload.len(), RECORD_TYPE_PREPARED);
        let encoded = encode_record(&header, &payload).unwrap();
        // Chop the trailer off.
        let truncated = &encoded[..encoded.len() - 1];
        assert_eq!(decode_record(truncated), Err(PersistenceError::Truncated));
        // Too short for header + trailer at all.
        assert_eq!(decode_record(&[0u8; 10]), Err(PersistenceError::Truncated));
    }

    #[test]
    fn record_rejects_payload_length_mismatch() {
        let payload = b"abc".to_vec();
        let mut header = sample_header(999, RECORD_TYPE_PREPARED); // lies about length
        header.payload_bytes = 999;
        assert_eq!(
            encode_record(&header, &payload),
            Err(PersistenceError::BadHeader)
        );
    }
}
