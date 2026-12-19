//! Direct sole-owner hosting of Mini's four `private-row` SQLite stores
//! (`mail`, `health`, `location`, `person`) inside `coglet-hub`.
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

#[derive(Clone)]
pub struct PrivateRows {
    stores: BTreeMap<String, Arc<Mutex<Connection>>>,
}

impl PrivateRows {
    pub fn open(configs: impl IntoIterator<Item = (String, PathBuf)>) -> Result<Self> {
        let mut stores = BTreeMap::new();
        for (name, path) in configs {
            if !matches!(name.as_str(), "mail" | "health" | "location" | "person") {
                return Err(Error::Invalid);
            }
            if stores.contains_key(&name) || !path.is_absolute() {
                return Err(Error::Invalid);
            }
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent).map_err(|_| Error::Unavailable)?;
            }
            let db = Connection::open(&path)?;
            crate::sqlite::busy_timeout(&db, Duration::from_secs(5))?;
            crate::sqlite::wal_full(&db)?;
            db.execute_batch(
                "CREATE TABLE IF NOT EXISTS objects(id TEXT PRIMARY KEY, value TEXT NOT NULL);",
            )?;
            stores.insert(name, Arc::new(Mutex::new(db)));
        }
        Ok(Self { stores })
    }

    pub fn get(&self, store: &str, id: &str) -> Result<Option<String>> {
        let conn = self.stores.get(store).ok_or(Error::Invalid)?;
        let db = conn.lock().map_err(|_| Error::Unavailable)?;
        let row: Option<String> = db
            .query_row("SELECT value FROM objects WHERE id=?1", [id], |r| r.get(0))
            .optional()?;
        Ok(row)
    }

    pub fn put(&self, store: &str, id: &str, value: &str) -> Result<()> {
        let conn = self.stores.get(store).ok_or(Error::Invalid)?;
        let db = conn.lock().map_err(|_| Error::Unavailable)?;
        db.execute(
            "INSERT INTO objects(id, value) VALUES(?1, ?2)
             ON CONFLICT(id) DO UPDATE SET value=excluded.value",
            params![id, value],
        )?;
        Ok(())
    }
}
