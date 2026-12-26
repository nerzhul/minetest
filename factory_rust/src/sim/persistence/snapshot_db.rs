// Snapshot SQLite storage (persistence-convergence plan 12): the `<world>/
// factuanti.db` database that replaces the `factuanti_sim.dat` + `.bak` file
// pair as the home of the Rust-owned snapshot. The record bytes are stored
// EXACTLY as the §4.2-framed `encode_record` output (byte-identical BLOBs),
// so `parse_snapshot_record`, the §6.1 validation ladder and the anchor
// binding are unchanged — only the durable container moved from two files to
// one transactional database.
//
// Durability model (plan §3.3): `synchronous=FULL` + `journal_mode=DELETE`
// (a single Factuanti file in the world directory, no `-wal`/`-shm`).
// Snapshot replacement is ONE transaction: validate the current record →
// demote it to the single backup slot (only when valid) → insert the new
// record → mirror the durable high-waters into `meta`. This replaces the old
// temp → fsync → `.bak` rotation → rename → dir-fsync machinery while
// preserving both of its guards:
// - a corrupt current is never demoted over a valid backup;
// - the 32 MiB cap is enforced before any write.
//
// The journal (`factuanti_journal.log`) is NOT part of this module: it stays
// the append-only Rust WAL (`journal_file.rs`).

use super::snapshot_payload::SnapshotPayload;
use super::{decode_record, PersistenceError, MAGIC_SNAPSHOT, SHA256_LEN};
use rusqlite::{params, Connection, TransactionBehavior};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

/// Hard cap for one snapshot record (§4.1): 32 MiB. Moved from the deleted
/// `snapshot.rs` file-swap machinery; the cap is enforced before any write.
pub const SNAPSHOT_CAP: usize = 32 * 1024 * 1024;

/// The physical database file name inside the world directory.
pub const DB_FILE: &str = "factuanti.db";

/// The retirement suffix for the migrated legacy files (plan D3: rename +
/// keep for manual cleanup; deletion is never automatic).
pub const RETIRED_SUFFIX: &str = ".retired";

/// The storage scheme marker in `meta`: the legacy file pair is version 1
/// (represented by the ABSENCE of the database); any database written by
/// this module is version 2.
pub const STORAGE_VERSION_SQLITE: u64 = 2;

/// The snapshot slots: 0 = current, 1 = the single backup (§4.1 "at most one
/// validated backup").
pub const SLOT_CURRENT: i64 = 0;
pub const SLOT_BACKUP: i64 = 1;

const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS meta (
    key   TEXT PRIMARY KEY,
    value BLOB NOT NULL
);
CREATE TABLE IF NOT EXISTS snapshot (
    slot                    INTEGER PRIMARY KEY CHECK (slot IN (0, 1)),
    snapshot_id             INTEGER NOT NULL,
    record                  BLOB NOT NULL,
    record_sha256           BLOB NOT NULL,
    committed_through_batch INTEGER NOT NULL,
    next_intent_id          INTEGER NOT NULL,
    base_snapshot_id        INTEGER NOT NULL,
    written_at              INTEGER NOT NULL
);";

fn rus_error(error: rusqlite::Error) -> PersistenceError {
    PersistenceError::Io(error.to_string())
}

fn io_error(error: std::io::Error) -> PersistenceError {
    PersistenceError::Io(error.to_string())
}

/// The database path inside a world directory.
pub fn db_path(world_dir: &Path) -> PathBuf {
    world_dir.join(DB_FILE)
}

/// The retirement name of a migrated legacy file.
pub fn retired_path(path: &Path) -> PathBuf {
    let mut name = path.as_os_str().to_os_string();
    name.push(RETIRED_SUFFIX);
    PathBuf::from(name)
}

/// Open (creating if needed) the snapshot database and apply the durability
/// pragmas + schema. Callers gate on file existence when the database must
/// NOT be created (recovery reads, fresh/quarantined worlds).
pub fn open(path: &Path) -> Result<Connection, PersistenceError> {
    let conn = Connection::open(path).map_err(rus_error)?;
    conn.pragma_update(None, "journal_mode", "DELETE")
        .map_err(rus_error)?;
    conn.pragma_update(None, "synchronous", "FULL")
        .map_err(rus_error)?;
    conn.execute_batch(SCHEMA).map_err(rus_error)?;
    Ok(conn)
}

/// One snapshot row's §4.2 header mirror. The BLOB record remains the
/// authority; the columns keep the database self-describing for inspection.
pub struct SnapshotMeta {
    pub snapshot_id: u64,
    pub record_sha256: [u8; SHA256_LEN],
    pub committed_through_batch: u64,
    pub next_intent_id: u64,
    pub base_snapshot_id: u64,
}

/// Read one snapshot slot's record bytes (None = absent).
fn query_slot(conn: &Connection, slot: i64) -> Result<Option<Vec<u8>>, PersistenceError> {
    match conn.query_row(
        "SELECT record FROM snapshot WHERE slot = ?1",
        params![slot],
        |row| row.get::<_, Vec<u8>>(0),
    ) {
        Ok(record) => Ok(Some(record)),
        Err(rusqlite::Error::QueryReturnedNoRows) => Ok(None),
        Err(e) => Err(rus_error(e)),
    }
}

/// Read the current snapshot slot's record bytes (recovery primary).
pub fn load_current(conn: &Connection) -> Result<Option<Vec<u8>>, PersistenceError> {
    query_slot(conn, SLOT_CURRENT)
}

/// Read the backup snapshot slot's record bytes (recovery backup).
pub fn load_backup(conn: &Connection) -> Result<Option<Vec<u8>>, PersistenceError> {
    query_slot(conn, SLOT_BACKUP)
}

/// Whether a record image is a structurally valid §4.2 snapshot record
/// (framing + magic) — the same guard the old file-swap machinery applied
/// before rotating a primary to the backup.
fn is_valid_record(bytes: &[u8]) -> bool {
    matches!(
        decode_record(bytes),
        Ok((header, _)) if header.magic == MAGIC_SNAPSHOT
    )
}

fn upsert_meta(conn: &Connection, key: &str, value: &[u8]) -> Result<(), PersistenceError> {
    conn.execute(
        "INSERT INTO meta (key, value) VALUES (?1, ?2)
         ON CONFLICT(key) DO UPDATE SET value = excluded.value",
        params![key, value],
    )
    .map_err(rus_error)?;
    Ok(())
}

/// The storage scheme marker (None = no marker yet).
pub fn storage_version(conn: &Connection) -> Result<Option<u64>, PersistenceError> {
    let value: Option<Vec<u8>> = match conn.query_row(
        "SELECT value FROM meta WHERE key = 'storage_version'",
        [],
        |row| row.get::<_, Vec<u8>>(0),
    ) {
        Ok(v) => Some(v),
        Err(rusqlite::Error::QueryReturnedNoRows) => None,
        Err(e) => return Err(rus_error(e)),
    };
    match value {
        None => Ok(None),
        Some(v) if v.len() == 8 => Ok(Some(u64::from_le_bytes(v[..8].try_into().unwrap()))),
        Some(_) => Err(PersistenceError::BadHeader),
    }
}

/// Whether the database exists and carries the SQLite storage marker (the
/// migration completed). A schema-only database (a crash between `open` and
/// the migration commit) reports false and migrates again — the migration is
/// idempotent (INSERT OR REPLACE over the same bytes).
pub fn is_migrated(path: &Path) -> Result<bool, PersistenceError> {
    if !path.exists() {
        return Ok(false);
    }
    let conn = open(path)?;
    Ok(storage_version(&conn)? == Some(STORAGE_VERSION_SQLITE))
}

fn insert_slot(
    conn: &Connection,
    slot: i64,
    record: &[u8],
    meta: &SnapshotMeta,
) -> Result<(), PersistenceError> {
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    conn.execute(
        "INSERT OR REPLACE INTO snapshot
            (slot, snapshot_id, record, record_sha256, committed_through_batch,
             next_intent_id, base_snapshot_id, written_at)
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
        params![
            slot,
            meta.snapshot_id as i64,
            record,
            meta.record_sha256.as_slice(),
            meta.committed_through_batch as i64,
            meta.next_intent_id as i64,
            meta.base_snapshot_id as i64,
            now,
        ],
    )
    .map_err(rus_error)?;
    Ok(())
}

/// Transactionally replace the current snapshot (slot 0), demoting a VALID
/// current record to the single backup slot (slot 1). One transaction: a
/// crash rolls the whole replacement back, leaving the previous
/// current/backup intact (the guarantee the file-swap machinery provided).
pub fn write_snapshot(
    conn: &mut Connection,
    record: &[u8],
    meta: &SnapshotMeta,
) -> Result<(), PersistenceError> {
    write_snapshot_capped(conn, record, meta, SNAPSHOT_CAP)
}

/// The cap-parameterized core, so the §4.1 cap logic is testable without
/// allocating a 32 MiB record.
fn write_snapshot_capped(
    conn: &mut Connection,
    record: &[u8],
    meta: &SnapshotMeta,
    cap: usize,
) -> Result<(), PersistenceError> {
    // The cap is enforced BEFORE any write (§4.1): a cap excess never
    // replaces the previous good state.
    if record.len() > cap {
        return Err(PersistenceError::CapExceeded);
    }
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(rus_error)?;
    // A corrupt current is NEVER demoted over a valid backup (the old file
    // guard, preserved): only a structurally valid record rotates to slot 1.
    if query_slot(&tx, SLOT_CURRENT)?
        .as_deref()
        .is_some_and(is_valid_record)
    {
        // The old backup is discarded: at most one backup survives (§4.1).
        tx.execute("DELETE FROM snapshot WHERE slot = ?1", params![SLOT_BACKUP])
            .map_err(rus_error)?;
        tx.execute(
            "UPDATE snapshot SET slot = ?1 WHERE slot = ?2",
            params![SLOT_BACKUP, SLOT_CURRENT],
        )
        .map_err(rus_error)?;
    }
    insert_slot(&tx, SLOT_CURRENT, record, meta)?;
    // Mirror the durable high-waters (the decision engine owns recovery;
    // these columns keep the database self-describing for inspection).
    upsert_meta(
        &tx,
        "storage_version",
        &STORAGE_VERSION_SQLITE.to_le_bytes(),
    )?;
    upsert_meta(&tx, "next_snapshot_id", &meta.snapshot_id.to_le_bytes())?;
    upsert_meta(
        &tx,
        "committed_through_batch",
        &meta.committed_through_batch.to_le_bytes(),
    )?;
    upsert_meta(&tx, "next_intent_id", &meta.next_intent_id.to_le_bytes())?;
    tx.commit().map_err(rus_error)?;
    Ok(())
}

/// The outcome of the one-time file → database migration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MigrationOutcome {
    /// No snapshot files existed: nothing to migrate.
    NoFiles,
    /// The files were migrated and retired by rename. The flags report
    /// which files were present.
    Migrated { primary: bool, backup: bool },
}

/// Migrate the legacy `factuanti_sim.dat`/`.bak` pair into the database:
/// ONE atomic transaction (plan §4), then retire the files by rename (D3).
///
/// The record bytes are inserted AS-IS — validation is deliberately NOT a
/// migration gate: the §6.1 decision engine owns every validity outcome
/// (the primary/backup ladder, zero-bound chains, quarantine). Gating on
/// validity here could change the engine's inputs (e.g. a proven-new world
/// with only a corrupt file would flip from quarantine to a fresh start),
/// which the migration must never do. A corrupt record migrates exactly as
/// the corrupt file would have been presented to the engine.
pub fn migrate_from_files(
    db_path: &Path,
    snapshot_path: &Path,
    backup_path: &Path,
) -> Result<MigrationOutcome, PersistenceError> {
    let primary_exists = snapshot_path.exists();
    let backup_exists = backup_path.exists();
    if !primary_exists && !backup_exists {
        return Ok(MigrationOutcome::NoFiles);
    }
    // Open creates the database when absent; a crash left an existing
    // (schema-only) database is migrated into as well (idempotent).
    let mut conn = open(db_path)?;
    let tx = conn
        .transaction_with_behavior(TransactionBehavior::Immediate)
        .map_err(rus_error)?;
    if primary_exists {
        let bytes = fs::read(snapshot_path).map_err(io_error)?;
        insert_slot_as_is(&tx, SLOT_CURRENT, &bytes)?;
    }
    if backup_exists {
        let bytes = fs::read(backup_path).map_err(io_error)?;
        insert_slot_as_is(&tx, SLOT_BACKUP, &bytes)?;
    }
    upsert_meta(
        &tx,
        "storage_version",
        &STORAGE_VERSION_SQLITE.to_le_bytes(),
    )?;
    tx.commit().map_err(rus_error)?;
    // Retire only AFTER the durable commit: a crash in between leaves the
    // database authoritative and the files ignored (plan §4 crash safety).
    if primary_exists {
        fs::rename(snapshot_path, retired_path(snapshot_path)).map_err(io_error)?;
    }
    if backup_exists {
        fs::rename(backup_path, retired_path(backup_path)).map_err(io_error)?;
    }
    Ok(MigrationOutcome::Migrated {
        primary: primary_exists,
        backup: backup_exists,
    })
}

/// Insert a migrated record as-is: the row columns are best-effort mirrors
/// of the §4.2 header (a corrupt record still migrates; the decision engine
/// rejects it exactly as it would the corrupt file).
fn insert_slot_as_is(conn: &Connection, slot: i64, record: &[u8]) -> Result<(), PersistenceError> {
    let mut meta = SnapshotMeta {
        snapshot_id: 0,
        record_sha256: [0; SHA256_LEN],
        committed_through_batch: 0,
        next_intent_id: 0,
        base_snapshot_id: 0,
    };
    if let Ok((header, body)) = decode_record(record) {
        meta.committed_through_batch = header.batch_id;
        meta.next_intent_id = header.next_intent_id;
        meta.base_snapshot_id = header.base_snapshot_id;
        if let Ok(payload) = SnapshotPayload::from_canonical_bytes(&body) {
            meta.snapshot_id = payload.snapshot_id;
        }
    }
    if record.len() >= SHA256_LEN {
        meta.record_sha256 = record[record.len() - SHA256_LEN..]
            .try_into()
            .unwrap_or(meta.record_sha256);
    }
    insert_slot(conn, slot, record, &meta)
}

/// The database file size for retention accounting (0 when absent).
pub fn db_size(path: &Path) -> u64 {
    fs::metadata(path).map(|m| m.len()).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::super::encode_record;
    use super::super::{RecordHeader, FORMAT_VERSION, RECORD_HEADER_LEN, RECORD_TYPE_SNAPSHOT};
    use super::*;

    /// A unique temporary directory per test, removed on drop.
    struct TempDir(PathBuf);

    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut path = std::env::temp_dir();
            path.push(format!(
                "factuanti_f08_snapshot_db_{tag}_{}",
                std::process::id()
            ));
            let _ = fs::remove_dir_all(&path);
            fs::create_dir_all(&path).expect("create temp dir");
            Self(path)
        }

        fn db(&self) -> PathBuf {
            db_path(&self.0)
        }

        fn snapshot_file(&self) -> PathBuf {
            self.0.join("factuanti_sim.dat")
        }

        fn backup_file(&self) -> PathBuf {
            self.0.join("factuanti_sim.dat.bak")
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
            previous_record_sha256: [0; SHA256_LEN],
            payload_sha256: [0; SHA256_LEN],
        };
        encode_record(&header, payload).expect("encode snapshot record")
    }

    fn meta_for(snapshot_id: u64, record: &[u8]) -> SnapshotMeta {
        SnapshotMeta {
            snapshot_id,
            record_sha256: record[record.len() - SHA256_LEN..].try_into().unwrap(),
            committed_through_batch: 0,
            next_intent_id: 0,
            base_snapshot_id: snapshot_id.saturating_sub(1),
        }
    }

    #[test]
    fn first_write_has_no_backup() {
        let dir = TempDir::new("first");
        let mut conn = open(&dir.db()).unwrap();
        let v1 = snapshot_record(b"snapshot v1");
        write_snapshot(&mut conn, &v1, &meta_for(1, &v1)).unwrap();

        assert_eq!(load_current(&conn).unwrap().unwrap(), v1);
        assert!(
            load_backup(&conn).unwrap().is_none(),
            "first write has no backup"
        );
        assert_eq!(
            storage_version(&conn).unwrap(),
            Some(STORAGE_VERSION_SQLITE)
        );
    }

    #[test]
    fn second_write_rotates_current_to_backup() {
        let dir = TempDir::new("rotate");
        let mut conn = open(&dir.db()).unwrap();
        let v1 = snapshot_record(b"snapshot v1");
        let v2 = snapshot_record(b"snapshot v2");
        write_snapshot(&mut conn, &v1, &meta_for(1, &v1)).unwrap();
        write_snapshot(&mut conn, &v2, &meta_for(2, &v2)).unwrap();

        assert_eq!(load_current(&conn).unwrap().unwrap(), v2, "current is new");
        assert_eq!(
            load_backup(&conn).unwrap().unwrap(),
            v1,
            "backup is the previous valid current"
        );
    }

    #[test]
    fn cap_rejects_oversized_snapshot_before_writing() {
        let dir = TempDir::new("cap");
        let mut conn = open(&dir.db()).unwrap();
        // A cap below the record must be rejected before any write.
        let bytes = vec![0u8; 64];
        let err = write_snapshot_capped(&mut conn, &bytes, &meta_for(1, &bytes), 32)
            .expect_err("oversized snapshot must be rejected");
        assert_eq!(err, PersistenceError::CapExceeded);
        assert!(
            load_current(&conn).unwrap().is_none(),
            "no current written on cap rejection"
        );
    }

    #[test]
    fn corrupt_current_is_never_demoted_over_a_valid_backup() {
        let dir = TempDir::new("corrupt");
        let mut conn = open(&dir.db()).unwrap();
        let v1 = snapshot_record(b"snapshot v1");
        let v2 = snapshot_record(b"snapshot v2");
        let v3 = snapshot_record(b"snapshot v3");
        write_snapshot(&mut conn, &v1, &meta_for(1, &v1)).unwrap();
        write_snapshot(&mut conn, &v2, &meta_for(2, &v2)).unwrap();
        assert_eq!(load_backup(&conn).unwrap().unwrap(), v1);

        // Corrupt the current in place (simulating a partial/corrupt write).
        conn.execute(
            "UPDATE snapshot SET record = ?1 WHERE slot = 0",
            params![b"not a valid snapshot record".to_vec()],
        )
        .unwrap();

        // A new write must NOT rotate the corrupt current over the valid
        // backup; the backup survives and the current is replaced.
        write_snapshot(&mut conn, &v3, &meta_for(3, &v3)).unwrap();
        assert_eq!(load_current(&conn).unwrap().unwrap(), v3);
        assert_eq!(
            load_backup(&conn).unwrap().unwrap(),
            v1,
            "valid backup survives a corrupt current"
        );
    }

    #[test]
    fn round_trip_preserves_bytes() {
        let dir = TempDir::new("roundtrip");
        let mut conn = open(&dir.db()).unwrap();
        let record = snapshot_record(b"a representative snapshot payload");
        write_snapshot(&mut conn, &record, &meta_for(1, &record)).unwrap();

        let read_back = load_current(&conn).unwrap().unwrap();
        assert_eq!(read_back, record, "bytes survive the transaction exactly");
        // The written record is itself a decodable, valid snapshot record.
        let (header, _) = super::super::decode_record(&read_back).unwrap();
        assert_eq!(header.magic, MAGIC_SNAPSHOT);
    }

    #[test]
    fn migration_moves_the_file_pair() {
        let dir = TempDir::new("migrate");
        let v1 = snapshot_record(b"primary record");
        let v0 = snapshot_record(b"backup record");
        fs::write(dir.snapshot_file(), &v1).unwrap();
        fs::write(dir.backup_file(), &v0).unwrap();

        let outcome =
            migrate_from_files(&dir.db(), &dir.snapshot_file(), &dir.backup_file()).unwrap();
        assert_eq!(
            outcome,
            MigrationOutcome::Migrated {
                primary: true,
                backup: true
            }
        );

        let conn = open(&dir.db()).unwrap();
        assert_eq!(load_current(&conn).unwrap().unwrap(), v1, "byte-identical");
        assert_eq!(load_backup(&conn).unwrap().unwrap(), v0, "byte-identical");
        assert_eq!(
            storage_version(&conn).unwrap(),
            Some(STORAGE_VERSION_SQLITE)
        );
        // The files are retired by rename, never deleted (D3).
        assert!(!dir.snapshot_file().exists());
        assert!(!dir.backup_file().exists());
        assert!(retired_path(&dir.snapshot_file()).exists());
        assert!(retired_path(&dir.backup_file()).exists());
    }

    #[test]
    fn migration_without_files_is_a_noop() {
        let dir = TempDir::new("migrate-noop");
        let outcome =
            migrate_from_files(&dir.db(), &dir.snapshot_file(), &dir.backup_file()).unwrap();
        assert_eq!(outcome, MigrationOutcome::NoFiles);
        // A no-op migration creates no database.
        assert!(!dir.db().exists());
    }

    #[test]
    fn migration_into_a_crash_left_database_is_idempotent() {
        // Simulate the crash window: the database file exists (schema only,
        // no storage_version) while the legacy files are still present. The
        // migration runs into the existing database and completes.
        let dir = TempDir::new("migrate-crash");
        let v1 = snapshot_record(b"primary record");
        fs::write(dir.snapshot_file(), &v1).unwrap();
        let _leftover = open(&dir.db()).unwrap(); // schema only, no rows
        assert!(!is_migrated(&dir.db()).unwrap());

        let outcome =
            migrate_from_files(&dir.db(), &dir.snapshot_file(), &dir.backup_file()).unwrap();
        assert_eq!(
            outcome,
            MigrationOutcome::Migrated {
                primary: true,
                backup: false
            }
        );
        let conn = open(&dir.db()).unwrap();
        assert_eq!(load_current(&conn).unwrap().unwrap(), v1);
        assert!(is_migrated(&dir.db()).unwrap());
    }

    #[test]
    fn migration_inserts_corrupt_records_as_is() {
        // The §6.1 ladder owns validity: a corrupt record migrates as-is so
        // the engine sees exactly what the corrupt file would have given it
        // (never a silent fresh start or a changed ladder outcome).
        let dir = TempDir::new("migrate-corrupt");
        let corrupt = b"not a valid snapshot record".to_vec();
        fs::write(dir.snapshot_file(), &corrupt).unwrap();

        let outcome =
            migrate_from_files(&dir.db(), &dir.snapshot_file(), &dir.backup_file()).unwrap();
        assert_eq!(
            outcome,
            MigrationOutcome::Migrated {
                primary: true,
                backup: false
            }
        );
        let conn = open(&dir.db()).unwrap();
        assert_eq!(load_current(&conn).unwrap().unwrap(), corrupt);
        assert!(!is_valid_record(&corrupt));
    }

    #[test]
    fn is_migrated_tracks_the_marker() {
        let dir = TempDir::new("marker");
        assert!(
            !is_migrated(&dir.db()).unwrap(),
            "absent database is not migrated"
        );
        let mut conn = open(&dir.db()).unwrap();
        assert!(!storage_version(&conn).unwrap().is_some());
        let record = snapshot_record(b"x");
        write_snapshot(&mut conn, &record, &meta_for(1, &record)).unwrap();
        assert!(is_migrated(&dir.db()).unwrap());
    }
}
