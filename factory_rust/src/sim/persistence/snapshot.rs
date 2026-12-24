// Snapshot file lifecycle (F08 step 2): atomic replacement of the current
// snapshot with a single validated backup, under the §4.1 32 MiB cap.
//
// The replacement writes a temporary file in the same directory, fsyncs it,
// rotates a VALID current primary to the single `.bak` (never a corrupt one over
// a valid backup), renames the temp over the primary, then fsyncs the parent
// directory. A failure returns a typed error and leaves the previous good
// primary/backup intact. The snapshot payload itself (§4.3 sections) is produced
// by the snapshot reader/writer; this module owns the durable file swap.

use super::platform_fs;
use super::{decode_record, PersistenceError, MAGIC_SNAPSHOT};
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Hard cap for the current snapshot and its single backup (§4.1): 32 MiB.
pub const SNAPSHOT_CAP: usize = 32 * 1024 * 1024;

/// The temporary write target and the single backup suffixes (§4.1).
const TEMP_SUFFIX: &str = ".tmp";
const BACKUP_SUFFIX: &str = ".bak";

/// Atomically replace the snapshot at `path` with `bytes` (§F08 step 2),
/// enforcing the §4.1 32 MiB cap before any replacement.
pub fn write_snapshot_atomic(path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
    write_snapshot_atomic_capped(path, bytes, SNAPSHOT_CAP)
}

/// The cap-parameterized core, so the §4.1 cap logic is testable without
/// allocating a 32 MiB buffer.
fn write_snapshot_atomic_capped(
    path: &Path,
    bytes: &[u8],
    cap: usize,
) -> Result<(), PersistenceError> {
    // Measure against the cap BEFORE any replacement (§F08 step 2).
    if bytes.len() > cap {
        return Err(PersistenceError::CapExceeded);
    }

    let dir = parent_dir(path);
    let tmp = with_suffix(path, TEMP_SUFFIX);
    let bak = with_suffix(path, BACKUP_SUFFIX);

    // 1. Write the new snapshot to a temporary file and fsync it. Never write
    //    the target directly.
    write_fsynced(&tmp, bytes)?;

    // 2. Rotate a VALID current primary to the single `.bak`. A corrupt or
    //    unreadable primary is never rotated over a valid backup, so the `.bak`
    //    is left untouched in that case.
    if path.exists() && is_valid_snapshot(path) {
        platform_fs::atomic_rename(path, &bak).map_err(io_error)?;
    }

    // 3. Atomically rename the temporary file over the primary.
    platform_fs::atomic_rename(&tmp, path).map_err(io_error)?;

    // 4. fsync the parent directory so the rename is durable.
    platform_fs::fsync_dir(&dir).map_err(io_error)?;

    Ok(())
}

/// Append a suffix to a path's file name (`factuanti_sim.dat` -> `...dat.tmp`).
fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(suffix);
    PathBuf::from(name)
}

/// The directory containing `path`, or `.` for a bare relative name.
fn parent_dir(path: &Path) -> PathBuf {
    path.parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."))
        .to_path_buf()
}

/// Write `bytes` to `path` (create/truncate) and fsync the write handle so the
/// temporary file is durable before it is renamed over the primary.
fn write_fsynced(path: &Path, bytes: &[u8]) -> Result<(), PersistenceError> {
    let mut file = fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(true)
        .open(path)
        .map_err(io_error)?;
    file.write_all(bytes).map_err(io_error)?;
    file.sync_all().map_err(io_error)?;
    Ok(())
}

/// Whether `path` holds a structurally valid snapshot record (§4.2 framing +
/// the snapshot magic). Payload content is validated by the snapshot reader;
/// here only the record framing gates the backup rotation.
fn is_valid_snapshot(path: &Path) -> bool {
    let Ok(bytes) = fs::read(path) else {
        return false;
    };
    match decode_record(&bytes) {
        Ok((header, _)) => header.magic == MAGIC_SNAPSHOT,
        Err(_) => false,
    }
}

fn io_error(error: io::Error) -> PersistenceError {
    PersistenceError::Io(error.to_string())
}

#[cfg(test)]
mod tests {
    use super::super::{
        encode_record, RecordHeader, FORMAT_VERSION, RECORD_HEADER_LEN, RECORD_TYPE_SNAPSHOT,
    };
    use super::*;

    /// A unique temporary directory per test, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "factuanti_f08_snapshot_{tag}_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            TempDir(path)
        }

        fn snapshot_path(&self) -> PathBuf {
            self.0.join("factuanti_sim.dat")
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    /// A structurally valid snapshot record (FACTSIM magic) wrapping `payload`.
    fn snapshot_record(payload: &[u8]) -> Vec<u8> {
        let header = RecordHeader {
            magic: MAGIC_SNAPSHOT,
            format_version: FORMAT_VERSION,
            record_type: RECORD_TYPE_SNAPSHOT,
            header_bytes: RECORD_HEADER_LEN as u64,
            payload_bytes: payload.len() as u64,
            batch_id: 0,
            generation: 0,
            next_intent_id: 0,
            base_snapshot_id: 0,
            previous_record_sha256: [0; 32],
            payload_sha256: [0; 32],
        };
        encode_record(&header, payload).expect("encode snapshot record")
    }

    #[test]
    fn first_save_writes_primary_without_backup() {
        let dir = TempDir::new("first");
        let path = dir.snapshot_path();
        let v1 = snapshot_record(b"snapshot v1");
        write_snapshot_atomic(&path, &v1).expect("first save");

        assert_eq!(fs::read(&path).unwrap(), v1, "primary holds the new bytes");
        assert!(
            !with_suffix(&path, BACKUP_SUFFIX).exists(),
            "first save has no backup"
        );
        assert!(
            !with_suffix(&path, TEMP_SUFFIX).exists(),
            "temp file is renamed away"
        );
    }

    #[test]
    fn second_save_rotates_the_valid_primary_to_backup() {
        let dir = TempDir::new("rotate");
        let path = dir.snapshot_path();
        let v1 = snapshot_record(b"snapshot v1");
        let v2 = snapshot_record(b"snapshot v2");
        write_snapshot_atomic(&path, &v1).unwrap();
        write_snapshot_atomic(&path, &v2).expect("second save");

        assert_eq!(fs::read(&path).unwrap(), v2, "primary is the new snapshot");
        assert_eq!(
            fs::read(with_suffix(&path, BACKUP_SUFFIX)).unwrap(),
            v1,
            "backup is the previous valid primary"
        );
    }

    #[test]
    fn cap_rejects_oversized_snapshot_before_writing() {
        let dir = TempDir::new("cap");
        let path = dir.snapshot_path();
        let bytes = vec![0u8; 64];
        // A cap below the payload must be rejected before any file is written.
        let err = write_snapshot_atomic_capped(&path, &bytes, 32)
            .expect_err("oversized snapshot must be rejected");
        assert_eq!(err, PersistenceError::CapExceeded);
        assert!(!path.exists(), "no primary written on cap rejection");
    }

    #[test]
    fn corrupt_primary_is_never_rotated_over_a_valid_backup() {
        let dir = TempDir::new("corrupt");
        let path = dir.snapshot_path();
        let bak = with_suffix(&path, BACKUP_SUFFIX);
        let v1 = snapshot_record(b"snapshot v1");
        let v2 = snapshot_record(b"snapshot v2");
        let v3 = snapshot_record(b"snapshot v3");

        // Establish a valid primary (v1), then a valid backup (v1) via v2.
        write_snapshot_atomic(&path, &v1).unwrap();
        write_snapshot_atomic(&path, &v2).unwrap();
        assert_eq!(fs::read(&bak).unwrap(), v1);

        // Corrupt the primary in place (simulating a partial/corrupt write).
        fs::write(&path, b"not a valid snapshot record").unwrap();

        // A new save must NOT rotate the corrupt primary over the valid backup.
        write_snapshot_atomic(&path, &v3).expect("save over corrupt primary");
        assert_eq!(fs::read(&path).unwrap(), v3, "primary is the new snapshot");
        assert_eq!(
            fs::read(&bak).unwrap(),
            v1,
            "valid backup survives a corrupt primary"
        );
    }

    #[test]
    fn round_trip_preserves_bytes_and_validity() {
        let dir = TempDir::new("roundtrip");
        let path = dir.snapshot_path();
        let payload = b"a representative snapshot payload".to_vec();
        let record = snapshot_record(&payload);
        write_snapshot_atomic(&path, &record).unwrap();

        let read_back = fs::read(&path).unwrap();
        assert_eq!(read_back, record, "bytes survive the atomic swap exactly");
        // The written file is itself a decodable, valid snapshot record.
        let (header, decoded) = decode_record(&read_back).unwrap();
        assert_eq!(header.magic, MAGIC_SNAPSHOT);
        assert_eq!(decoded, payload);
    }
}
