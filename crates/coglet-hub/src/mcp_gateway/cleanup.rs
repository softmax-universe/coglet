//! Bounded durable custody of vendor-session obligations, not OAuth credentials.
//! A creation timeout is an unknown outcome: retain its intent, never replay it.
use super::{GatewayError, random_hex};
use rusqlite::{Connection, params};
use std::{fs::File, path::Path, sync::Mutex};

pub struct SessionJournal {
    db: Mutex<Connection>,
    max_obligations: usize,
    // One gateway owner per journal. Never unlink this lock file.
    _owner: Option<File>,
}
impl std::fmt::Debug for SessionJournal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("SessionJournal")
            .field("contents", &"[redacted]")
            .finish()
    }
}
impl SessionJournal {
    fn initialize(db: Connection, max: usize, owner: Option<File>) -> Result<Self, GatewayError> {
        if max == 0 || max > 65_536 {
            return Err(GatewayError::BadRequest("journal bounds"));
        }
        coglet_common::sqlite::delete_full(&db).map_err(|_| GatewayError::Unavailable)?;
        db.execute_batch(
            "CREATE TABLE IF NOT EXISTS mcp_sessions (
                intent TEXT PRIMARY KEY NOT NULL,
                session TEXT,
                phase TEXT NOT NULL CHECK (phase IN ('creating','active','delete')),
                attempts INTEGER NOT NULL DEFAULT 0
            );
            UPDATE mcp_sessions SET phase='delete' WHERE phase='active';",
        )
        .map_err(|_| GatewayError::Unavailable)?;
        Ok(Self {
            db: Mutex::new(db),
            max_obligations: max,
            _owner: owner,
        })
    }
    /// Ephemeral seam for isolated tests/embedders. Production must use `open`.
    pub fn in_memory(max: usize) -> Result<Self, GatewayError> {
        Self::initialize(
            Connection::open_in_memory().map_err(|_| GatewayError::Unavailable)?,
            max,
            None,
        )
    }
    /// Open in a provisioned current-user-owned 0700 directory. Other processes
    /// using this API cannot serve from the same journal concurrently. The host
    /// account and its private directory are trusted (not hostile same-UID code).
    #[cfg(unix)]
    pub fn open(directory: &Path, max: usize) -> Result<Self, GatewayError> {
        use std::{
            fs::OpenOptions,
            os::{
                fd::AsRawFd,
                unix::fs::{MetadataExt, OpenOptionsExt},
            },
        };
        if !directory.is_absolute() {
            return Err(GatewayError::BadRequest(
                "absolute journal directory required",
            ));
        }
        let dir = OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(directory)
            .map_err(|_| GatewayError::Unavailable)?;
        let meta = dir.metadata().map_err(|_| GatewayError::Unavailable)?;
        if meta.uid() != unsafe { libc::geteuid() } || meta.mode() & 0o777 != 0o700 {
            return Err(GatewayError::Denied);
        }
        fn private_file(path: &Path) -> Result<File, GatewayError> {
            let file = OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .mode(0o600)
                .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK)
                .open(path)
                .map_err(|_| GatewayError::Unavailable)?;
            let meta = file.metadata().map_err(|_| GatewayError::Unavailable)?;
            if !meta.is_file()
                || meta.nlink() != 1
                || meta.uid() != unsafe { libc::geteuid() }
                || meta.mode() & 0o777 != 0o600
                || meta.len() > 67_108_864
            {
                return Err(GatewayError::Denied);
            }
            Ok(file)
        }
        let owner = private_file(&directory.join("owner.lock"))?;
        if unsafe { libc::flock(owner.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } != 0 {
            return Err(GatewayError::Unavailable);
        }
        // SQLITE_OPEN_NOFOLLOW refuses a symlink anywhere in the path, including
        // trusted ancestors such as macOS /var. Resolve only the ancestors, so
        // SQLite still refuses a symlinked journal directory or database.
        let (Some(parent), Some(name)) = (directory.parent(), directory.file_name()) else {
            return Err(GatewayError::BadRequest("journal directory name required"));
        };
        let path = parent
            .canonicalize()
            .map_err(|_| GatewayError::Unavailable)?
            .join(name)
            .join("sessions.sqlite3");
        let db_file = private_file(&path)?;
        db_file.sync_all().map_err(|_| GatewayError::Unavailable)?;
        dir.sync_all().map_err(|_| GatewayError::Unavailable)?;
        let flags =
            rusqlite::OpenFlags::SQLITE_OPEN_READ_WRITE | rusqlite::OpenFlags::SQLITE_OPEN_NOFOLLOW;
        let db = Connection::open_with_flags(path, flags).map_err(|_| GatewayError::Unavailable)?;
        Self::initialize(db, max, Some(owner))
    }
    fn db(&self) -> Result<std::sync::MutexGuard<'_, Connection>, GatewayError> {
        self.db.lock().map_err(|_| GatewayError::Unavailable)
    }
    /// Durable capacity reservation BEFORE the external POST. Unknown outcomes
    /// retain their slot until an operator actually reconciles them.
    pub(crate) fn begin(&self) -> Result<String, GatewayError> {
        let intent = random_hex(16)?;
        let mut db = self.db()?;
        let tx = db.transaction().map_err(|_| GatewayError::Unavailable)?;
        let count: i64 = tx
            .query_row("SELECT count(*) FROM mcp_sessions", [], |r| r.get(0))
            .map_err(|_| GatewayError::Unavailable)?;
        if count >= self.max_obligations as i64 {
            return Err(GatewayError::Exhausted);
        }
        tx.execute(
            "INSERT INTO mcp_sessions(intent,phase) VALUES (?1,'creating')",
            [&intent],
        )
        .map_err(|_| GatewayError::Unavailable)?;
        tx.commit().map_err(|_| GatewayError::Unavailable)?;
        Ok(intent)
    }
    pub(crate) fn created(&self, intent: &str, session: &str) -> Result<(), GatewayError> {
        if session.is_empty()
            || session.len() > 256
            || !session.bytes().all(|b| (0x21..=0x7e).contains(&b))
        {
            return Err(GatewayError::Upstream);
        }
        let changed = self.db()?.execute("UPDATE mcp_sessions SET session=?2,phase='active' WHERE intent=?1 AND phase='creating'", params![intent, session])
            .map_err(|_| GatewayError::Unavailable)?;
        if changed != 1 {
            return Err(GatewayError::Unavailable);
        }
        Ok(())
    }
    pub(crate) fn deleting(&self, session: &str) -> Result<(), GatewayError> {
        self.db()?
            .execute(
                "UPDATE mcp_sessions SET phase='delete' WHERE session=?1",
                [session],
            )
            .map_err(|_| GatewayError::Unavailable)?;
        Ok(())
    }
    pub(crate) fn deleted(&self, session: &str) -> Result<(), GatewayError> {
        self.db()?
            .execute("DELETE FROM mcp_sessions WHERE session=?1", [session])
            .map_err(|_| GatewayError::Unavailable)?;
        Ok(())
    }
    pub(crate) fn pending(&self, limit: usize) -> Result<Vec<String>, GatewayError> {
        let mut db = self.db()?;
        let tx = db.transaction().map_err(|_| GatewayError::Unavailable)?;
        let pending = {
            let mut stmt = tx.prepare("SELECT DISTINCT session FROM mcp_sessions WHERE phase='delete' AND session IS NOT NULL ORDER BY attempts,intent LIMIT ?1")
                .map_err(|_| GatewayError::Unavailable)?;
            stmt.query_map([limit as i64], |r| r.get(0))
                .map_err(|_| GatewayError::Unavailable)?
                .collect::<Result<Vec<String>, _>>()
                .map_err(|_| GatewayError::Unavailable)?
        };
        // Persist round-robin progress before IO. Repeated failures cannot starve
        // later obligations, including after a restart. Counts saturate in SQLite.
        for session in &pending {
            tx.execute(
                "UPDATE mcp_sessions SET attempts=min(attempts+1,2147483647) WHERE session=?1",
                [session],
            )
            .map_err(|_| GatewayError::Unavailable)?;
        }
        tx.commit().map_err(|_| GatewayError::Unavailable)?;
        Ok(pending)
    }
    pub(crate) fn cleanup_count(&self) -> Result<usize, GatewayError> {
        self.db()?
            .query_row(
                "SELECT count(*) FROM mcp_sessions WHERE phase!='active'",
                [],
                |r| Ok(r.get::<_, i64>(0)? as usize),
            )
            .map_err(|_| GatewayError::Unavailable)
    }
    /// Non-secret counts only. Creating rows may be in-flight or unknown after
    /// a crash/timeout; no automatic POST retry or false 'clean' status.
    pub fn counts(&self) -> Result<(usize, usize), GatewayError> {
        self.db()?
            .query_row(
                "SELECT count(*), coalesce(sum(phase='creating'),0) FROM mcp_sessions",
                [],
                |r| Ok((r.get::<_, i64>(0)? as usize, r.get::<_, i64>(1)? as usize)),
            )
            .map_err(|_| GatewayError::Unavailable)
    }
}
