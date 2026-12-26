// Engine world persistence on a single Rust SQLite database (plan 13).
//
// The four engine storages -- map blocks, players, auth, mod storage -- are
// unified into ONE sqlite database (`<world>/world.sqlite`) behind ONE
// connection. The FFI surface keeps a per-database API (map / players / auth /
// mod-storage) and masks this unification, so the C++ consumers are unchanged.
//
// Parity note: the C++ backends (`src/database/`) use four separate files
// (map.sqlite, players.sqlite, auth.sqlite, mod_storage.sqlite) with
// engine-specific schemas. This engine reproduces their schemas/SQL semantics
// but stores everything in one database. Existing four-file worlds are
// migrated forward on first open (non-destructively: the legacy files are read,
// then left intact until the increment-3 sign-off retires them).
//
// The unified database always uses the NEW `blocks` format (x/y/z/data); a
// legacy `blocks(pos, data)` table is converted during migration.
//
// NOTE (increment phasing): rusqlite is linked against the SYSTEM sqlite3 for
// now (the C++ backends still link it); the `bundled` switch lands with
// increment 3, once `database-sqlite3.cpp` is deleted.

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

/// The legacy four-file database names (migration sources), in migration order.
const LEGACY_MAP: &str = "map";
const LEGACY_PLAYERS: &str = "players";
const LEGACY_AUTH: &str = "auth";
const LEGACY_MODSTORAGE: &str = "mod_storage";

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
CREATE TABLE `player_inventory_items` (\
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

impl WorldStorage {
    /// Open (creating on a fresh world) the unified `<world>/world.sqlite`,
    /// apply the durability pragmas, create the combined schema, and migrate
    /// any legacy four-file world forward (non-destructively).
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
        let needs_create = !path.exists();
        let mut conn = Connection::open(&path)?;
        conn.busy_timeout(Duration::from_millis(3000))?;

        if needs_create {
            conn.execute_batch(SCHEMA)?;
            conn.pragma_update(None, "synchronous", synchronous)?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
            // Migrate a legacy four-file world into the fresh unified database.
            migrate_legacy(savedir, &mut conn)?;
        } else {
            conn.pragma_update(None, "synchronous", synchronous)?;
            conn.pragma_update(None, "foreign_keys", "ON")?;
        }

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

/// The legacy four-file database path (`<savedir>/<name>.sqlite`).
fn legacy_path(savedir: &Path, name: &str) -> PathBuf {
    savedir.join(format!("{}.sqlite", name))
}

/// Migrate a legacy four-file world (map/players/auth/mod_storage) into the
/// fresh unified database. Non-destructive: the legacy files are only read.
/// Each source is optional; a missing/legacy file contributes nothing.
fn migrate_legacy(savedir: &Path, conn: &mut Connection) -> Result<(), rusqlite::Error> {
    // Map blocks: legacy `blocks(pos, data)` (or new `blocks(x,y,z,data)`) ->
    // the unified new-format `blocks`.
    if legacy_path(savedir, LEGACY_MAP).exists() {
        let src = Connection::open(legacy_path(savedir, LEGACY_MAP))?;
        migrate_map_blocks(&src, conn)?;
    }
    // Players: player / player_metadata / player_inventories /
    // player_inventory_items.
    if legacy_path(savedir, LEGACY_PLAYERS).exists() {
        let src = Connection::open(legacy_path(savedir, LEGACY_PLAYERS))?;
        migrate_players(&src, conn)?;
    }
    // Auth: auth / user_privileges.
    if legacy_path(savedir, LEGACY_AUTH).exists() {
        let src = Connection::open(legacy_path(savedir, LEGACY_AUTH))?;
        migrate_auth(&src, conn)?;
    }
    // Mod storage: entries.
    if legacy_path(savedir, LEGACY_MODSTORAGE).exists() {
        let src = Connection::open(legacy_path(savedir, LEGACY_MODSTORAGE))?;
        migrate_modstorage(&src, conn)?;
    }
    Ok(())
}

// The per-storage migration helpers live with their method modules.
use auth::migrate_auth;
use map::migrate_map_blocks;
use modstorage::migrate_modstorage;
use players::migrate_players;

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
}
