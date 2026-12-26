// Map storage (voxel blocks) -- `impl WorldStorage` map methods. The unified
// database uses the `blocks` format (x/y/z/data).

use super::WorldStorage;
use rusqlite::params;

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

#[cfg(test)]
mod tests {
    use super::super::{WorldStorage, DEFAULT_SYNCHRONOUS};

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
}
