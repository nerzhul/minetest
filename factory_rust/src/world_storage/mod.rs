// Engine world persistence on a single Rust SQLite database (plan 13).
//
// The four engine storages -- map blocks, players, auth, mod storage -- are
// unified into ONE sqlite database (`<world>/world.sqlite`) behind ONE
// connection. The FFI surface keeps a per-database API (map / players / auth /
// mod-storage) and masks this unification, so the C++ consumers are unchanged.
//
// Parity note: the retired C++ backends (`src/database/`, plan 14) used four
// separate files (map.sqlite, players.sqlite, auth.sqlite, mod_storage.sqlite)
// with engine-specific schemas. This engine reproduces their schemas/SQL
// semantics but stores everything in one database. No backward compatibility
// with legacy four-file worlds is provided: a world without `world.sqlite`
// starts fresh (the old files, if any, are simply ignored).
//
// The unified database always uses the NEW `blocks` format (x/y/z/data).
//
// NOTE: rusqlite is linked against the SYSTEM sqlite3 (`src/server/rollback.cpp`
// and the e2e driver still link it); the `bundled` switch only lands if/when
// rollback is ported off raw sqlite3.

pub mod auth;
pub mod ffi;
pub mod map;
pub mod modstorage;
pub mod players;

use rusqlite::Connection;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The unified database file name inside the world directory.
pub const DB_FILE: &str = "world.sqlite";

/// The sqlite3 synchronous pragma value the C++ backend reads from the
/// `sqlite_synchronous` setting (0=OFF, 1=NORMAL, 2=FULL, 3=EXTRA).
pub const DEFAULT_SYNCHRONOUS: u32 = 2;

/// The combined schema: every engine table in the one database. Table names
/// are distinct across the four storages, so they coexist without collision.
const SCHEMA: &str = "\
CREATE TABLE IF NOT EXISTS `blocks` (\
    `x` INTEGER, `y` INTEGER, `z` INTEGER, `data` BLOB NOT NULL,\
    PRIMARY KEY (`x`, `z`, `y`)\
);\
CREATE TABLE IF NOT EXISTS `player` (\
    `name` TEXT NOT NULL, `pitch` NUMERIC NOT NULL, `yaw` NUMERIC NOT NULL,\
    `posX` NUMERIC NOT NULL, `posY` NUMERIC NOT NULL, `posZ` NUMERIC NOT NULL,\
    `hp` INT NOT NULL, `breath` INT NOT NULL,\
    `creation_date` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,\
    `modification_date` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP,\
    PRIMARY KEY (`name`));\
CREATE TABLE IF NOT EXISTS `player_metadata` (\
    `player` TEXT NOT NULL, `metadata` TEXT NOT NULL, `value` TEXT NOT NULL,\
    PRIMARY KEY(`player`, `metadata`),\
    FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );\
CREATE TABLE IF NOT EXISTS `player_inventories` (\
    `player` TEXT NOT NULL, `inv_id` INT NOT NULL, `inv_width` INT NOT NULL,\
    `inv_name` TEXT NOT NULL DEFAULT '', `inv_size` INT NOT NULL,\
    PRIMARY KEY(player, inv_id),\
    FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );\
CREATE TABLE IF NOT EXISTS `player_inventory_items` (\
    `player` TEXT NOT NULL, `inv_id` INT NOT NULL, `slot_id` INT NOT NULL,\
    `item` TEXT NOT NULL DEFAULT '',\
    PRIMARY KEY(player, inv_id, slot_id),\
    FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );\
CREATE TABLE IF NOT EXISTS `auth` (\
    `id` INTEGER PRIMARY KEY AUTOINCREMENT, `name` TEXT UNIQUE NOT NULL,\
    `password` TEXT NOT NULL, `last_login` INTEGER NOT NULL DEFAULT 0);\
CREATE TABLE IF NOT EXISTS `user_privileges` (\
    `id` INTEGER, `privilege` TEXT, PRIMARY KEY (id, privilege)\
    CONSTRAINT fk_id FOREIGN KEY (id) REFERENCES auth (id) ON DELETE CASCADE );\
CREATE TABLE IF NOT EXISTS `entries` (\
    `modname` TEXT NOT NULL, `key` BLOB NOT NULL, `value` BLOB NOT NULL,\
    PRIMARY KEY (`modname`, `key`)\
);";

/// The unified world storage: one sqlite connection holding all four engine
/// storages. Per-database-type methods live in the sub-modules as
/// `impl WorldStorage` blocks; this type owns the single connection.
pub struct WorldStorage {
    conn: Connection,
}

/// Serializes access to the single sqlite connection. rusqlite's Connection
/// is !Sync (its internal RefCell panics — "already mutably borrowed" — on
/// concurrent borrows) and the engine calls the storage FFI from several
/// threads at once: the server thread saves blocks on unload / players on
/// shutdown while the Emerge threads load blocks. Without this lock a save
/// racing a load aborts the process.
pub static STORAGE_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

/// Take the storage serialization guard (poison-tolerant: a poisoned lock
/// still serializes instead of cascading the failure).
pub fn storage_lock() -> std::sync::MutexGuard<'static, ()> {
    STORAGE_LOCK
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

impl WorldStorage {
    /// Open (creating on a fresh world) the unified `<world>/world.sqlite`,
    /// apply the durability pragmas, and create the combined schema
    /// (idempotently -- every statement is `CREATE TABLE IF NOT EXISTS`).
    ///
    /// The schema is ALWAYS applied, even on an existing database: a pre-created
    /// `world.sqlite` (e.g. seeded by the e2e harness before the server starts)
    /// may be missing some engine tables; `execute_batch` fills the gaps.
    pub fn open(savedir: &Path, synchronous: u32) -> Result<Self, rusqlite::Error> {
        std::fs::create_dir_all(savedir).map_err(|e| {
            rusqlite::Error::SqliteFailure(
                rusqlite::ffi::Error::new(rusqlite::ffi::SQLITE_CANTOPEN),
                Some(format!(
                    "failed to create database directory {}: {}",
                    savedir.display(),
                    e
                )),
            )
        })?;

        let path = db_path(savedir);
        let conn = Connection::open(&path)?;
        conn.busy_timeout(Duration::from_millis(3000))?;

        conn.execute_batch(SCHEMA)?;
        conn.pragma_update(None, "synchronous", synchronous)?;
        conn.pragma_update(None, "foreign_keys", "ON")?;

        Ok(Self { conn })
    }

    /// The underlying connection (for the FFI layer + advanced use).
    pub fn connection(&self) -> &Connection {
        &self.conn
    }
}

/// `<savedir>/world.sqlite` -- the unified database file.
pub fn db_path(savedir: &Path) -> PathBuf {
    savedir.join(DB_FILE)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rusqlite::params;

    struct TempDir(PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!("factuanti_world_{tag}_{}", std::process::id()));
            let _ = std::fs::remove_dir_all(&p);
            std::fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }
    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn fresh_world_creates_unified_db_with_all_schemas() {
        let dir = TempDir::new("fresh");
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        assert!(db_path(&dir.0).exists());
        for table in [
            "blocks",
            "player",
            "player_metadata",
            "player_inventories",
            "player_inventory_items",
            "auth",
            "user_privileges",
            "entries",
        ] {
            let n: i64 = ws
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {} exists", table);
        }
        let fk: i64 = ws
            .conn
            .query_row("PRAGMA foreign_keys", params![], |r| r.get(0))
            .unwrap();
        assert_eq!(fk, 1);
    }

    #[test]
    fn does_not_recreate_existing_db() {
        let dir = TempDir::new("existing");
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        ws.save_block(1, 2, 3, b"x").unwrap();
        drop(ws);
        let ws2 = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        assert_eq!(ws2.load_block(1, 2, 3).unwrap().unwrap(), b"x".to_vec());
    }

    // A pre-created `world.sqlite` (e.g. seeded by the e2e harness before the
    // server starts) may contain only some of the engine tables; open() must
    // fill the gaps idempotently instead of failing on the first missing table.
    #[test]
    fn open_completes_a_partially_seeded_db() {
        let dir = TempDir::new("seeded");
        {
            let conn = Connection::open(db_path(&dir.0)).unwrap();
            conn.execute_batch(
                "CREATE TABLE `auth` (\
                 `id` INTEGER PRIMARY KEY AUTOINCREMENT, `name` TEXT UNIQUE NOT NULL,\
                 `password` TEXT NOT NULL, `last_login` INTEGER NOT NULL DEFAULT 0);\
                 CREATE TABLE `user_privileges` (\
                 `id` INTEGER, `privilege` TEXT, PRIMARY KEY (id, privilege)\
                 CONSTRAINT fk_id FOREIGN KEY (id) REFERENCES auth (id) ON DELETE CASCADE );",
            )
            .unwrap();
        }
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        for table in [
            "blocks",
            "player",
            "player_metadata",
            "player_inventories",
            "player_inventory_items",
            "auth",
            "user_privileges",
            "entries",
        ] {
            let n: i64 = ws
                .conn
                .query_row(
                    "SELECT COUNT(*) FROM sqlite_master WHERE type='table' AND name=?1",
                    params![table],
                    |r| r.get(0),
                )
                .unwrap();
            assert_eq!(n, 1, "table {} exists", table);
        }
        ws.save_block(4, 5, 6, b"seeded").unwrap();
        assert_eq!(ws.load_block(4, 5, 6).unwrap().unwrap(), b"seeded".to_vec());
    }

    // Opening a complete database a second time (after the first connection is
    // closed) must succeed and preserve the data.
    #[test]
    fn open_twice_on_complete_db_succeeds() {
        let dir = TempDir::new("twice");
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        ws.save_block(7, 8, 9, b"twice").unwrap();
        drop(ws);
        let ws2 = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        assert_eq!(ws2.load_block(7, 8, 9).unwrap().unwrap(), b"twice".to_vec());
    }
}
