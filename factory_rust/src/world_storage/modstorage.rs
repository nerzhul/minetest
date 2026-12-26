// Mod-storage (per-mod key/value, exposed to Lua) -- `impl WorldStorage`
// mod-storage methods + the legacy `mod_storage.sqlite` migration. The unified
// database reuses the C++ `entries` schema verbatim (modname TEXT, key/value
// BLOB, PK(modname, key)).

use super::WorldStorage;
use rusqlite::{params, Connection};

/// A mod-storage (key, value) pair; both are byte-safe BLOBs.
type EntryPair = (Vec<u8>, Vec<u8>);

impl WorldStorage {
    /// All (key, value) pairs for a mod, matching `getModEntries`.
    pub fn get_mod_entries(&self, modname: &str) -> Result<Vec<EntryPair>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT `key`, `value` FROM `entries` WHERE `modname` = ?1")?;
        let rows = stmt.query_map(params![modname], |row| {
            Ok((row.get::<_, Vec<u8>>(0)?, row.get::<_, Vec<u8>>(1)?))
        })?;
        rows.collect()
    }

    /// All keys for a mod, matching `getModKeys`.
    pub fn get_mod_keys(&self, modname: &str) -> Result<Vec<Vec<u8>>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT `key` FROM `entries` WHERE `modname` = ?1")?;
        let rows = stmt.query_map(params![modname], |row| row.get::<_, Vec<u8>>(0))?;
        rows.collect()
    }

    /// Whether a key exists for a mod, matching `hasModEntry`.
    pub fn has_mod_entry(&self, modname: &str, key: &[u8]) -> Result<bool, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT 1 FROM `entries` WHERE `modname` = ?1 AND `key` = ?2 LIMIT 1")?;
        let found = stmt
            .query_map(params![modname, key], |_| Ok(()))?
            .next()
            .transpose()?;
        Ok(found.is_some())
    }

    /// Read one value (None when absent), matching `getModEntry`.
    pub fn get_mod_entry(
        &self,
        modname: &str,
        key: &[u8],
    ) -> Result<Option<Vec<u8>>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT `value` FROM `entries` WHERE `modname` = ?1 AND `key` = ?2 LIMIT 1")?;
        let mut rows = stmt.query_map(params![modname, key], |row| row.get::<_, Vec<u8>>(0))?;
        match rows.next() {
            Some(Ok(v)) => Ok(Some(v)),
            Some(Err(e)) => Err(e),
            None => Ok(None),
        }
    }

    /// Write one value (REPLACE), matching `setModEntry`.
    pub fn set_mod_entry(
        &self,
        modname: &str,
        key: &[u8],
        value: &[u8],
    ) -> Result<(), rusqlite::Error> {
        self.conn.execute(
            "REPLACE INTO `entries` (`modname`, `key`, `value`) VALUES (?1, ?2, ?3)",
            params![modname, key, value],
        )?;
        Ok(())
    }

    /// Remove one key; true when a row was removed, matching `removeModEntry`.
    pub fn remove_mod_entry(&self, modname: &str, key: &[u8]) -> Result<bool, rusqlite::Error> {
        let changes = self.conn.execute(
            "DELETE FROM `entries` WHERE `modname` = ?1 AND `key` = ?2",
            params![modname, key],
        )?;
        Ok(changes > 0)
    }

    /// Remove every key of a mod; true when any row was removed, matching
    /// `removeModEntries`.
    pub fn remove_mod_entries(&self, modname: &str) -> Result<bool, rusqlite::Error> {
        let changes = self.conn.execute(
            "DELETE FROM `entries` WHERE `modname` = ?1",
            params![modname],
        )?;
        Ok(changes > 0)
    }

    /// List every mod name, matching `listMods`.
    pub fn list_mods(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT DISTINCT `modname` FROM `entries`")?;
        let rows = stmt.query_map(params![], |row| row.get::<_, String>(0))?;
        rows.collect()
    }
}

/// Migrate a legacy `mod_storage.sqlite` (`entries`) into the unified database.
/// Non-destructive.
pub fn migrate_modstorage(src: &Connection, conn: &Connection) -> Result<(), rusqlite::Error> {
    let mut stmt = src.prepare("SELECT `modname`, `key`, `value` FROM `entries`")?;
    let rows = stmt.query_map(params![], |row| {
        Ok((
            row.get::<_, String>(0)?,
            row.get::<_, Vec<u8>>(1)?,
            row.get::<_, Vec<u8>>(2)?,
        ))
    })?;
    for row in rows {
        let (modname, key, value) = row?;
        conn.execute(
            "INSERT OR IGNORE INTO `entries` (`modname`, `key`, `value`) VALUES (?1, ?2, ?3)",
            params![modname, key, value],
        )?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{WorldStorage, DEFAULT_SYNCHRONOUS};

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!("factuanti_ws_mod_{tag}_{}", std::process::id()));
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
    fn set_get_has_remove_round_trip() {
        let dir = TempDir::new("roundtrip");
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        assert!(!ws.has_mod_entry("mymod", b"k1").unwrap());
        ws.set_mod_entry("mymod", b"k1", b"v1").unwrap();
        assert!(ws.has_mod_entry("mymod", b"k1").unwrap());
        assert_eq!(ws.get_mod_entry("mymod", b"k1").unwrap().unwrap(), b"v1");
        ws.set_mod_entry("mymod", b"k1", b"v2").unwrap();
        assert_eq!(ws.get_mod_entry("mymod", b"k1").unwrap().unwrap(), b"v2");
        // Binary-safe key/value.
        ws.set_mod_entry("mymod", b"\x00\xff", b"\x01\x02").unwrap();
        assert_eq!(
            ws.get_mod_entry("mymod", b"\x00\xff").unwrap().unwrap(),
            b"\x01\x02"
        );
        assert!(ws.remove_mod_entry("mymod", b"k1").unwrap());
        assert!(!ws.remove_mod_entry("mymod", b"k1").unwrap());
    }

    #[test]
    fn entries_keys_and_mods_listing() {
        let dir = TempDir::new("listing");
        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        ws.set_mod_entry("alpha", b"k1", b"v1").unwrap();
        ws.set_mod_entry("alpha", b"k2", b"v2").unwrap();
        ws.set_mod_entry("beta", b"k3", b"v3").unwrap();
        let mut entries = ws.get_mod_entries("alpha").unwrap();
        entries.sort();
        assert_eq!(
            entries,
            vec![
                (b"k1".to_vec(), b"v1".to_vec()),
                (b"k2".to_vec(), b"v2".to_vec())
            ]
        );
        let mut mods = ws.list_mods().unwrap();
        mods.sort();
        assert_eq!(mods, vec!["alpha".to_string(), "beta".to_string()]);
        assert!(ws.remove_mod_entries("alpha").unwrap());
        assert!(ws.get_mod_entries("alpha").unwrap().is_empty());
    }
}
