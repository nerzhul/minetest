// Auth storage (credentials + privileges) -- `impl WorldStorage` auth methods
// + the legacy `auth.sqlite` migration. The unified database reuses the C++
// auth schema verbatim (`auth`, `user_privileges`; privileges cascade on
// delete).

use super::WorldStorage;
use rusqlite::{params, Connection};

/// One credential record (mirrors the C++ `AuthEntry`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AuthEntry {
    pub id: u64,
    pub name: String,
    pub password: String,
    pub last_login: i64,
    pub privileges: Vec<String>,
}

impl WorldStorage {
    /// Read one account + its privileges (None when unknown), matching
    /// `getAuth`.
    pub fn get_auth(&self, name: &str) -> Result<Option<AuthEntry>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT id, name, password, last_login FROM auth WHERE name = ?1")?;
        let mut rows = stmt.query_map(params![name], |row| {
            Ok(AuthEntry {
                id: row.get::<_, i64>(0)? as u64,
                name: row.get(1)?,
                password: row.get(2)?,
                last_login: row.get(3)?,
                privileges: Vec::new(),
            })
        })?;
        let mut entry = match rows.next() {
            Some(Ok(e)) => e,
            Some(Err(e)) => return Err(e),
            None => return Ok(None),
        };
        let mut priv_stmt = self
            .conn
            .prepare("SELECT privilege FROM user_privileges WHERE id = ?1")?;
        let privs = priv_stmt.query_map(params![entry.id as i64], |row| row.get::<_, String>(0))?;
        for p in privs {
            entry.privileges.push(p?);
        }
        Ok(Some(entry))
    }

    /// Update an existing account + rewrite its privileges (a transaction),
    /// matching `saveAuth`.
    pub fn save_auth(&mut self, entry: &AuthEntry) -> Result<(), rusqlite::Error> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "UPDATE auth SET name = ?1, password = ?2, last_login = ?3 WHERE id = ?4",
            params![
                entry.name,
                entry.password,
                entry.last_login,
                entry.id as i64
            ],
        )?;
        Self::write_privileges(&tx, entry)?;
        tx.commit()?;
        Ok(())
    }

    /// Create a new account (autoincrement id written back) + its privileges,
    /// matching `createAuth`.
    pub fn create_auth(&mut self, entry: &mut AuthEntry) -> Result<(), rusqlite::Error> {
        let tx = self.conn.transaction()?;
        tx.execute(
            "INSERT INTO auth (name, password, last_login) VALUES (?1, ?2, ?3)",
            params![entry.name, entry.password, entry.last_login],
        )?;
        let id: i64 = tx.query_row("SELECT last_insert_rowid()", params![], |row| row.get(0))?;
        entry.id = id as u64;
        Self::write_privileges(&tx, entry)?;
        tx.commit()?;
        Ok(())
    }

    /// Delete an account (privileges cascade); true when a row was removed,
    /// matching `deleteAuth`.
    pub fn delete_auth(&self, name: &str) -> Result<bool, rusqlite::Error> {
        let changes = self
            .conn
            .execute("DELETE FROM auth WHERE name = ?1", params![name])?;
        Ok(changes > 0)
    }

    /// List account names (descending), matching `listNames`.
    pub fn list_names(&self) -> Result<Vec<String>, rusqlite::Error> {
        let mut stmt = self
            .conn
            .prepare("SELECT name FROM auth ORDER BY name DESC")?;
        let rows = stmt.query_map(params![], |row| row.get::<_, String>(0))?;
        rows.collect()
    }

    /// No-op for SQLite, kept for interface parity (`reload`).
    pub fn reload(&self) {}

    fn write_privileges(
        tx: &rusqlite::Transaction<'_>,
        entry: &AuthEntry,
    ) -> Result<(), rusqlite::Error> {
        tx.execute(
            "DELETE FROM user_privileges WHERE id = ?1",
            params![entry.id as i64],
        )?;
        for privilege in &entry.privileges {
            tx.execute(
                "INSERT OR IGNORE INTO user_privileges (id, privilege) VALUES (?1, ?2)",
                params![entry.id as i64, privilege],
            )?;
        }
        Ok(())
    }
}

/// Migrate a legacy `auth.sqlite` (`auth`, `user_privileges`) into the unified
/// database, preserving account ids. Non-destructive.
pub fn migrate_auth(src: &Connection, conn: &mut Connection) -> Result<(), rusqlite::Error> {
    let tx = conn.transaction()?;
    {
        let mut stmt = src.prepare("SELECT id, name, password, last_login FROM auth")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((
                row.get::<_, i64>(0)?,
                row.get::<_, String>(1)?,
                row.get::<_, String>(2)?,
                row.get::<_, i64>(3)?,
            ))
        })?;
        for row in rows {
            let (id, name, password, last_login) = row?;
            tx.execute(
                "INSERT OR IGNORE INTO auth (id, name, password, last_login) VALUES (?1, ?2, ?3, ?4)",
                params![id, name, password, last_login],
            )?;
        }
    }
    {
        let mut stmt = src.prepare("SELECT id, privilege FROM user_privileges")?;
        let rows = stmt.query_map(params![], |row| {
            Ok((row.get::<_, i64>(0)?, row.get::<_, String>(1)?))
        })?;
        for row in rows {
            let (id, privilege) = row?;
            tx.execute(
                "INSERT OR IGNORE INTO user_privileges (id, privilege) VALUES (?1, ?2)",
                params![id, privilege],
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
            p.push(format!("factuanti_ws_auth_{tag}_{}", std::process::id()));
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
    fn create_get_update_delete_round_trip() {
        let dir = TempDir::new("roundtrip");
        let mut ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        let mut entry = AuthEntry {
            id: 0,
            name: "nerzhul".into(),
            password: "hashed".into(),
            last_login: 1000,
            privileges: vec!["server".into(), "privs".into()],
        };
        ws.create_auth(&mut entry).unwrap();
        assert!(entry.id > 0);

        let loaded = ws.get_auth("nerzhul").unwrap().expect("exists");
        assert_eq!(loaded.password, "hashed");
        let mut privs = loaded.privileges.clone();
        privs.sort();
        assert_eq!(privs, vec!["privs".to_string(), "server".to_string()]);

        let mut updated = loaded;
        updated.password = "newhash".into();
        updated.privileges = vec!["interact".into()];
        ws.save_auth(&updated).unwrap();
        assert_eq!(ws.get_auth("nerzhul").unwrap().unwrap().password, "newhash");

        assert!(ws.delete_auth("nerzhul").unwrap());
        assert!(ws.get_auth("nerzhul").unwrap().is_none());
    }

    #[test]
    fn list_names_descending() {
        let dir = TempDir::new("list");
        let mut ws = WorldStorage::open(&dir.0, DEFAULT_SYNCHRONOUS).unwrap();
        for name in ["alice", "bob", "carol"] {
            let mut e = AuthEntry {
                id: 0,
                name: name.into(),
                password: "p".into(),
                last_login: 0,
                privileges: vec![],
            };
            ws.create_auth(&mut e).unwrap();
        }
        assert_eq!(ws.list_names().unwrap(), vec!["carol", "bob", "alice"]);
    }
}
