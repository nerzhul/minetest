// Map storage (voxel blocks) -- `impl WorldStorage` map methods + the legacy
// `blocks` migration. The unified database always uses the new `blocks`
// format (x/y/z/data); a legacy `blocks(pos, data)` table is converted by
// `migrate_map_blocks` during the one-time world migration.

use super::WorldStorage;
use rusqlite::{params, Connection};

/// Pack a block position the legacy way (`database.cpp::getBlockAsInteger`).
/// Reproduced exactly, including its 12-bits-per-axis quirk.
pub fn block_as_integer(x: i16, y: i16, z: i16) -> i64 {
    ((z as i64) << 24) + ((y as i64) << 12) + (x as i64)
}

/// Unpack a legacy packed position (`database.cpp::getIntegerAsBlock`).
pub fn integer_as_block(i: i64) -> (i16, i16, i16) {
    let i = i + 0x800800800;
    (
        ((i & 0xFFF) - 0x800) as i16,
        (((i >> 12) & 0xFFF) - 0x800) as i16,
        (((i >> 24) & 0xFFF) - 0x800) as i16,
    )
}

fn column_exists(conn: &Connection, table: &str, column: &str) -> Result<bool, rusqlite::Error> {
    let mut stmt = conn.prepare(&format!("PRAGMA table_info({})", table))?;
    let names = stmt
        .query_map(params![], |row| row.get::<_, String>(1))?
        .collect::<Result<Vec<_>, _>>()?;
    Ok(names.iter().any(|n| n == column))
}

impl WorldStorage {
    /// Write a block (REPLACE), matching `MapDatabaseSQLite3::saveBlock`. The
    /// unified database is always the new (x/y/z) format.
    pub fn save_block(&self, x: i16, y: i16, z: i16, data: &[u8]) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "REPLACE INTO `blocks` (`x`, `y`, `z`, `data`) VALUES (?1, ?2, ?3, ?4)",
            params![x as i32, y as i32, z as i32, data],
        )?;
        Ok(())
    }

    /// Read a block's bytes (None when absent), matching `loadBlock`.
    pub fn load_block(&self, x: i16, y: i16, z: i16) -> Result<Option<Vec<u8>>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT `data` FROM `blocks` WHERE `x` = ?1 AND `y` = ?2 AND `z` = ?3 LIMIT 1",
        )?;
        let mut rows = stmt.query_map(params![x as i32, y as i32, z as i32], |row| {
            row.get::<_, Vec<u8>>(0)
        })?;
        match rows.next() {
            Some(Ok(v)) => Ok(Some(v)),
            Some(Err(e)) => Err(e),
            None => Ok(None),
        }
    }

    /// Delete a block; true when a row was removed, matching `deleteBlock`.
    pub fn delete_block(&self, x: i16, y: i16, z: i16) -> Result<bool, rusqlite::Error> {
        let changes = self.conn.execute(
            "DELETE FROM `blocks` WHERE `x` = ?1 AND `y` = ?2 AND `z` = ?3",
            params![x as i32, y as i32, z as i32],
        )?;
        Ok(changes > 0)
    }

    /// List every loadable block position, matching `listAllLoadableBlocks`.
    pub fn list_blocks(&self) -> Result<Vec<(i16, i16, i16)>, rusqlite::Error> {
        let mut stmt = self.conn.prepare("SELECT `x`, `y`, `z` FROM `blocks`")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, i32>(0)? as i16,
                row.get::<_, i32>(1)? as i16,
                row.get::<_, i32>(2)? as i16,
            ))
        })?;
        rows.collect()
    }
}

/// Migrate a legacy `map.sqlite` (`blocks`) into the unified database,
/// converting the legacy `blocks(pos, data)` format to the new (x/y/z) format.
/// Non-destructive: the legacy file is only read.
pub fn migrate_map_blocks(src: &Connection, conn: &Connection) -> Result<(), rusqlite::Error> {
    if column_exists(src, "blocks", "z")? {
        // New format: direct copy.
        let mut stmt = src.prepare("SELECT `x`, `y`, `z`, `data` FROM `blocks`")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, i32>(0)?,
                row.get::<_, i32>(1)?,
                row.get::<_, i32>(2)?,
                row.get::<_, Vec<u8>>(3)?,
            ))
        })?;
        for row in rows {
            let (x, y, z, data) = row?;
            conn.execute(
                "REPLACE INTO `blocks` (`x`, `y`, `z`, `data`) VALUES (?1, ?2, ?3, ?4)",
                params![x, y, z, data],
            )?;
        }
    } else {
        // Legacy format: unpack the packed position.
        let mut stmt = src.prepare("SELECT `pos`, `data` FROM `blocks`")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        for row in rows {
            let (pos, data) = row?;
            let (x, y, z) = integer_as_block(pos);
            conn.execute(
                "REPLACE INTO `blocks` (`x`, `y`, `z`, `data`) VALUES (?1, ?2, ?3, ?4)",
                params![x as i32, y as i32, z as i32, data],
            )?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{db_path, WorldStorage, DEFAULT_SYNCHRONOUS};
    use super::*;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!("factuanti_ws_map_{tag}_{}", std::process::id()));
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
    fn legacy_packing_matches_database_cpp() {
        assert_eq!(block_as_integer(0, 0, 0), 0);
        assert_eq!(block_as_integer(1, -2, 3), (3i64 << 24) + (-2i64 << 12) + 1);
        for (x, y, z) in [(1, 2, 3), (-1, -2, -3), (100, -200, 300)] {
            assert_eq!(integer_as_block(block_as_integer(x, y, z)), (x, y, z));
        }
    }

    #[test]
    fn block_round_trip_in_unified_db() {
        let dir = TempDir::new("roundtrip");
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        ws.save_block(1, 2, 3, b"a block").unwrap();
        assert_eq!(
            ws.load_block(1, 2, 3).unwrap().unwrap(),
            b"a block".to_vec()
        );
        ws.save_block(1, 2, 3, b"updated").unwrap();
        assert_eq!(
            ws.load_block(1, 2, 3).unwrap().unwrap(),
            b"updated".to_vec()
        );
        assert!(ws.load_block(9, 9, 9).unwrap().is_none());
        assert!(ws.delete_block(1, 2, 3).unwrap());
        assert!(!ws.delete_block(1, 2, 3).unwrap());
    }

    #[test]
    fn migrates_legacy_map_file() {
        let dir = TempDir::new("migrate");
        // Build a legacy map.sqlite (pos/data format) with two blocks.
        let legacy = db_path(&dir.0).with_file_name("map.sqlite");
        let src = Connection::open(&legacy).unwrap();
        src.execute_batch("CREATE TABLE `blocks` (`pos` INTEGER, `data` BLOB NOT NULL);")
            .unwrap();
        src.execute(
            "INSERT INTO `blocks` (`pos`, `data`) VALUES (?1, ?2)",
            params![block_as_integer(4, 5, 6), b"legacy a".to_vec()],
        )
        .unwrap();
        src.execute(
            "INSERT INTO `blocks` (`pos`, `data`) VALUES (?1, ?2)",
            params![block_as_integer(-1, 0, 2), b"legacy b".to_vec()],
        )
        .unwrap();
        drop(src);

        // Opening the unified world migrates the legacy map in.
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        assert_eq!(
            ws.load_block(4, 5, 6).unwrap().unwrap(),
            b"legacy a".to_vec()
        );
        assert_eq!(
            ws.load_block(-1, 0, 2).unwrap().unwrap(),
            b"legacy b".to_vec()
        );
        // The legacy file is left intact (non-destructive).
        assert!(legacy.exists());
    }
}
