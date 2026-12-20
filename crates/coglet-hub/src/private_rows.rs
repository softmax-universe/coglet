//! Direct sole-owner hosting of Mini's four `private-row` SQLite stores
//! (`mail`, `health`, `location`, `person`) inside `coglet-hub`.
use crate::{Error, Result};
use rusqlite::{Connection, OptionalExtension, params};
use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

fn prepare_private_db_path(path: &Path) -> Result<()> {
    if let Some(parent) = path.parent() {
        fs::create_dir_all(parent).map_err(|_| Error::Unavailable)?;
        let parent_meta = fs::symlink_metadata(parent).map_err(|_| Error::Unavailable)?;
        if !parent_meta.is_dir() {
            return Err(Error::Invalid);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(parent, fs::Permissions::from_mode(0o700))
                .map_err(|_| Error::Unavailable)?;
        }
    }
    match fs::symlink_metadata(path) {
        Ok(meta) => {
            if !meta.is_file() {
                return Err(Error::Invalid);
            }
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                if meta.permissions().mode() & 0o077 != 0 {
                    fs::set_permissions(path, fs::Permissions::from_mode(0o600))
                        .map_err(|_| Error::Unavailable)?;
                }
            }
        }
        Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
            let mut opts = fs::OpenOptions::new();
            opts.read(true).write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                opts.mode(0o600);
            }
            opts.open(path).map_err(|_| Error::Unavailable)?;
        }
        Err(_) => return Err(Error::Unavailable),
    }
    Ok(())
}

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
            prepare_private_db_path(&path)?;
            let db = Connection::open(&path)?;
            crate::sqlite::busy_timeout(&db, Duration::from_secs(5))?;
            crate::sqlite::wal_full(&db)?;
            let mode: String = db.query_row("PRAGMA journal_mode", [], |r| r.get(0))?;
            if mode != "wal" {
                return Err(Error::Unavailable);
            }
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
