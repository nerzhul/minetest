// Player storage -- `impl WorldStorage` player methods + the legacy
// `players.sqlite` migration. The unified database reuses the C++ player
// schema verbatim (player / player_metadata / player_inventories /
// player_inventory_items). The C++ caller marshals `RemotePlayer` / `PlayerSAO`
// into the flat `PlayerSaveData` / out of `PlayerLoadData` (increment 1c).

use super::WorldStorage;
use rusqlite::{params, Connection, OptionalExtension};

/// One inventory list to store (mirrors an `InventoryList`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventorySave {
    pub inv_id: i32,
    pub width: i32,
    pub name: String,
    pub size: i32,
    /// (slot_id, serialized item bytes).
    pub items: Vec<(i32, Vec<u8>)>,
}

/// The flat player state to store.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerSaveData {
    pub name: String,
    pub pitch: f64,
    pub yaw: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hp: i64,
    pub breath: i64,
    pub inventories: Vec<InventorySave>,
    pub metadata: Vec<(String, String)>,
}

/// One inventory list loaded from the database.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InventoryLoad {
    pub inv_id: i32,
    pub width: i32,
    pub name: String,
    pub size: i32,
    pub items: Vec<(i32, Vec<u8>)>,
}

/// The flat player state read from the database.
#[derive(Debug, Clone, PartialEq)]
pub struct PlayerLoadData {
    pub pitch: f64,
    pub yaw: f64,
    pub x: f64,
    pub y: f64,
    pub z: f64,
    pub hp: i64,
    pub breath: i64,
    pub inventories: Vec<InventoryLoad>,
    pub metadata: Vec<(String, String)>,
}

/// Read an item column as bytes regardless of storage class (legacy C++ TEXT
/// vs this engine's BLOB).
fn item_bytes(value: rusqlite::types::Value) -> Result<Vec<u8>, rusqlite::Error> {
    match value {
        rusqlite::types::Value::Blob(b) => Ok(b),
        rusqlite::types::Value::Text(s) => Ok(s.into_bytes()),
        rusqlite::types::Value::Null => Ok(Vec::new()),
        _ => Err(rusqlite::Error::FromSqlConversionFailure(
            1,
            rusqlite::types::Type::Blob,
            "player item is not stored as blob/text".into(),
        )),
    }
}

impl WorldStorage {
    /// Persist a player: upsert the row, then replace its inventories + items
    /// + metadata wholesale (a transaction), matching `savePlayer`.
    pub fn save_player(&mut self, data: &PlayerSaveData) -> Result<(), rusqlite::Error> {
        let tx = self.conn.transaction()?;
        let exists: bool = tx
            .query_row(
                "SELECT 1 FROM `player` WHERE `name` = ?1 LIMIT 1",
                params![data.name],
                |_| Ok(()),
            )
            .optional()?
            .is_some();
        if exists {
            tx.execute(
                "UPDATE `player` SET `pitch` = ?1, `yaw` = ?2, `posX` = ?3, `posY` = ?4, \
                 `posZ` = ?5, `hp` = ?6, `breath` = ?7, \
                 `modification_date` = CURRENT_TIMESTAMP WHERE `name` = ?8",
                params![
                    data.pitch,
                    data.yaw,
                    data.x,
                    data.y,
                    data.z,
                    data.hp,
                    data.breath,
                    data.name
                ],
            )?;
        } else {
            tx.execute(
                "INSERT INTO `player` (`name`, `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath`) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![
                    data.name, data.pitch, data.yaw, data.x, data.y, data.z, data.hp, data.breath
                ],
            )?;
        }

        tx.execute(
            "DELETE FROM `player_inventories` WHERE `player` = ?1",
            params![data.name],
        )?;
        tx.execute(
            "DELETE FROM `player_inventory_items` WHERE `player` = ?1",
            params![data.name],
        )?;
        for inv in &data.inventories {
            tx.execute(
                "INSERT INTO `player_inventories` (`player`, `inv_id`, `inv_width`, `inv_name`, `inv_size`) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![data.name, inv.inv_id, inv.width, inv.name, inv.size],
            )?;
            for (slot, item) in &inv.items {
                tx.execute(
                    "INSERT INTO `player_inventory_items` (`player`, `inv_id`, `slot_id`, `item`) \
                     VALUES (?1, ?2, ?3, ?4)",
                    params![data.name, inv.inv_id, slot, item],
                )?;
            }
        }

        tx.execute(
            "DELETE FROM `player_metadata` WHERE `player` = ?1",
            params![data.name],
        )?;
        for (key, value) in &data.metadata {
            tx.execute(
                "INSERT INTO `player_metadata` (`player`, `metadata`, `value`) VALUES (?1, ?2, ?3)",
                params![data.name, key, value],
            )?;
        }

        tx.commit()?;
        Ok(())
    }

    /// Load a player's state (None when the name is unknown), matching
    /// `loadPlayer`.
    pub fn load_player(&self, name: &str) -> Result<Option<PlayerLoadData>, rusqlite::Error> {
        let mut stmt = self.conn.prepare(
            "SELECT `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath` \
             FROM `player` WHERE `name` = ?1",
        )?;
        let mut rows = stmt.query_map(params![name], |row| {
            Ok(PlayerLoadData {
                pitch: row.get(0)?,
                yaw: row.get(1)?,
                x: row.get(2)?,
                y: row.get(3)?,
                z: row.get(4)?,
                hp: row.get(5)?,
                breath: row.get(6)?,
                inventories: Vec::new(),
                metadata: Vec::new(),
            })
        })?;
        let mut data = match rows.next() {
            Some(Ok(d)) => d,
            Some(Err(e)) => return Err(e),
            None => return Ok(None),
        };

        let mut inv_stmt = self.conn.prepare(
            "SELECT `inv_id`, `inv_width`, `inv_name`, `inv_size` FROM `player_inventories` \
             WHERE `player` = ?1 ORDER BY inv_id",
        )?;
        let inv_rows = inv_stmt.query_map(params![name], |row| {
            Ok(InventoryLoad {
                inv_id: row.get(0)?,
                width: row.get(1)?,
                name: row.get(2)?,
                size: row.get(3)?,
                items: Vec::new(),
            })
        })?;
        for inv in inv_rows {
            let mut inv = inv?;
            let mut item_stmt = self.conn.prepare(
                "SELECT `slot_id`, `item` FROM `player_inventory_items` \
                 WHERE `player` = ?1 AND `inv_id` = ?2",
            )?;
            let item_rows = item_stmt.query_map(params![name, inv.inv_id], |row| {
                let slot: i32 = row.get(0)?;
                let item = item_bytes(row.get::<_, rusqlite::types::Value>(1)?)?;
                Ok((slot, item))
            })?;
            for item in item_rows {
                inv.items.push(item?);
            }
            data.inventories.push(inv);
        }

        let mut meta_stmt = self
            .conn
            .prepare("SELECT `metadata`, `value` FROM `player_metadata` WHERE `player` = ?1")?;
        let meta_rows = meta_stmt.query_map(params![name], |row| {
            Ok((row.get::<_, String>(0)?, row.get::<_, String>(1)?))
        })?;
        for m in meta_rows {
            data.metadata.push(m?);
        }

        Ok(Some(data))
    }

    /// Delete a player (inventories/items/metadata cascade); true when a row
    /// was removed, matching `removePlayer`.
    pub fn remove_player(&self, name: &str) -> Result<bool, rusqlite::Error> {
        let changes = self
            .conn
            .execute("DELETE FROM `player` WHERE `name` = ?1", params![name])?;
        Ok(changes > 0)
    }

    /// List every player name, matching `listPlayers`.
    pub fn list_players(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self.conn.prepare("SELECT `name` FROM `player`")?;
        let rows = stmt.query_map(params![], |row| row.get::<_, String>(0))?;
        rows.collect()
    }
}

/// Migrate a legacy `players.sqlite` into the unified database (FK order:
/// player first, then its children). Non-destructive.
pub fn migrate_players(src: &Connection, conn: &mut Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.transaction()?;
    {
        let mut stmt = src.prepare(
            "SELECT `name`, `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath` FROM `player`",
        )?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, f64>(1)?,
                row.get::<_, f64>(2)?,
                row.get::<_, f64>(3)?,
                row.get::<_, f64>(4)?,
                row.get::<_, f64>(5)?,
                row.get::<_, i64>(6)?,
                row.get::<_, i64>(7)?,
            ))
        })?;
        for row in rows {
            let (name, pitch, yaw, x, y, z, hp, breath) = row?;
            tx.execute(
                "INSERT OR IGNORE INTO `player` (`name`, `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath`) \
                 VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
                params![name, pitch, yaw, x, y, z, hp, breath],
            )?;
        }
    }
    {
        let mut stmt =
            src.prepare("SELECT `player`, `metadata`, `value` FROM `player_metadata`")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (player, key, value) = row?;
            tx.execute(
                "INSERT OR IGNORE INTO `player_metadata` (`player`, `metadata`, `value`) \
                 VALUES (?1, ?2, ?3)",
                params![player, key, value],
            )?;
        }
    }
    {
        let mut stmt = src.prepare(
            "SELECT `player`, `inv_id`, `inv_width`, `inv_name`, `inv_size` FROM `player_inventories`",
        )?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, String>(0)?,
                row.get::<_, i32>(1)?,
                row.get::<_, i32>(2)?,
                row.get::<_, String>(3)?,
                row.get::<_, i32>(4)?,
            ))
        })?;
        for row in rows {
            let (player, inv_id, width, name, size) = row?;
            tx.execute(
                "INSERT OR IGNORE INTO `player_inventories` (`player`, `inv_id`, `inv_width`, `inv_name`, `inv_size`) \
                 VALUES (?1, ?2, ?3, ?4, ?5)",
                params![player, inv_id, width, name, size],
            )?;
        }
    }
    {
        let mut stmt = src.prepare(
            "SELECT `player`, `inv_id`, `slot_id`, `item` FROM `player_inventory_items`",
        )?;
        let rows = stmt.query_map(params![], |row| {
            let player: String = row.get(0)?;
            let inv_id: i32 = row.get(1)?;
            let slot: i32 = row.get(2)?;
            let item = item_bytes(row.get::<_, rusqlite::types::Value>(3)?)?;
            Ok((player, inv_id, slot, item))
        })?;
        for row in rows {
            let (player, inv_id, slot, item) = row?;
            tx.execute(
                "INSERT OR IGNORE INTO `player_inventory_items` (`player`, `inv_id`, `slot_id`, `item`) \
                 VALUES (?1, ?2, ?3, ?4)",
                params![player, inv_id, slot, item],
            )?;
        }
    }
    tx.commit()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::{WorldStorage, DEFAULT_SYNCHRONOUS};
    use super::*;

    struct TempDir(std::path::PathBuf);
    impl TempDir {
        fn new(tag: &str) -> Self {
            let mut p = std::env::temp_dir();
            p.push(format!("factuanti_ws_players_{tag}_{}", std::process::id()));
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

    fn sample(name: &str) -> PlayerSaveData {
        PlayerSaveData {
            name: name.into(),
            pitch: 0.5,
            yaw: -1.25,
            x: 10.0,
            y: 20.0,
            z: 30.0,
            hp: 17,
            breath: 9,
            inventories: vec![InventorySave {
                inv_id: 0,
                width: 4,
                name: "main".into(),
                size: 8,
                items: vec![
                    (0, b"default:steel_pick 1".to_vec()),
                    (3, b"group:stone cobble 5".to_vec()),
                ],
            }],
            metadata: vec![("infamy".into(), "0".into())],
        }
    }

    #[test]
    fn save_load_round_trip() {
        let dir = TempDir::new("roundtrip");
        let mut ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        ws.save_player(&sample("nerzhul")).unwrap();

        let loaded = ws.load_player("nerzhul").unwrap().expect("player exists");
        assert!((loaded.pitch - 0.5).abs() < 1e-9);
        assert_eq!(loaded.hp, 17);
        assert_eq!(loaded.inventories.len(), 1);
        let mut items = loaded.inventories[0].items.clone();
        items.sort();
        assert_eq!(
            items,
            vec![
                (0, b"default:steel_pick 1".to_vec()),
                (3, b"group:stone cobble 5".to_vec())
            ]
        );
        assert_eq!(
            loaded.metadata,
            vec![("infamy".to_string(), "0".to_string())]
        );
    }

    #[test]
    fn remove_cascades() {
        let dir = TempDir::new("cascade");
        let mut ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        ws.save_player(&sample("a")).unwrap();
        assert!(ws.remove_player("a").unwrap());
        assert!(!ws.remove_player("a").unwrap());
        assert!(ws.load_player("a").unwrap().is_none());
        let n: i64 = ws
            .connection()
            .query_row(
                "SELECT COUNT(*) FROM `player_inventories` WHERE `player` = 'a'",
                params![],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(n, 0);
    }

    #[test]
    fn migrates_legacy_players_file() {
        let dir = TempDir::new("migrate");
        // Build a legacy players.sqlite (C++ schema + TEXT items).
        let legacy = super::super::db_path(&dir.0).with_file_name("players.sqlite");
        let src = Connection::open(&legacy).unwrap();
        src.execute_batch(
            "CREATE TABLE `player` (`name` TEXT NOT NULL, `pitch` NUMERIC NOT NULL, `yaw` NUMERIC NOT NULL, \
             `posX` NUMERIC NOT NULL, `posY` NUMERIC NOT NULL, `posZ` NUMERIC NOT NULL, `hp` INT NOT NULL, \
             `breath` INT NOT NULL, `creation_date` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP, \
             `modification_date` DATETIME NOT NULL DEFAULT CURRENT_TIMESTAMP, PRIMARY KEY (`name`)); \
             CREATE TABLE `player_metadata` (`player` TEXT NOT NULL, `metadata` TEXT NOT NULL, `value` TEXT NOT NULL, \
             PRIMARY KEY(`player`, `metadata`), FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE ); \
             CREATE TABLE `player_inventories` (`player` TEXT NOT NULL, `inv_id` INT NOT NULL, \
             `inv_width` INT NOT NULL, `inv_name` TEXT NOT NULL DEFAULT '', `inv_size` INT NOT NULL, \
             PRIMARY KEY(player, inv_id), FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE ); \
             CREATE TABLE `player_inventory_items` (`player` TEXT NOT NULL, `inv_id` INT NOT NULL, \
             `slot_id` INT NOT NULL, `item` TEXT NOT NULL DEFAULT '', \
             PRIMARY KEY(player, inv_id, slot_id), FOREIGN KEY (`player`) REFERENCES player (`name`) ON DELETE CASCADE );",
        )
        .unwrap();
        src.execute(
            "INSERT INTO `player` (`name`, `pitch`, `yaw`, `posX`, `posY`, `posZ`, `hp`, `breath`) \
             VALUES ('old', 0.0, 0.0, 1.0, 2.0, 3.0, 20, 10)",
            params![],
        )
        .unwrap();
        src.execute(
            "INSERT INTO `player_inventories` (`player`, `inv_id`, `inv_width`, `inv_name`, `inv_size`) \
             VALUES ('old', 0, 1, 'main', 1)",
            params![],
        )
        .unwrap();
        src.execute(
            "INSERT INTO `player_inventory_items` (`player`, `inv_id`, `slot_id`, `item`) \
             VALUES ('old', 0, 0, 'default:wood 1')",
            params![],
        )
        .unwrap();
        drop(src);

        let ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        let loaded = ws.load_player("old").unwrap().expect("migrated");
        assert_eq!(loaded.hp, 20);
        assert_eq!(
            loaded.inventories[0].items,
            vec![(0, b"default:wood 1".to_vec())]
        );
        assert!(legacy.exists(), "legacy file left intact");
    }
}
