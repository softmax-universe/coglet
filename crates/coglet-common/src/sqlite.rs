//! Shared connection setup. Callers choose timeout and optional hardening explicitly.
//! Does not open a database, create schemas, start transactions, or change retry policy.
use rusqlite::{Connection, Result};
use std::time::Duration;

pub fn busy_timeout(db: &Connection, timeout: Duration) -> Result<()> {
    db.busy_timeout(timeout)
}

pub fn wal_full(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_mode=WAL; PRAGMA synchronous=FULL;")
}

pub fn foreign_keys(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA foreign_keys=ON;")
}

pub fn untrusted_schema(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA trusted_schema=OFF;")
}

/// Rollback journal policy used by the vendor-session obligation journal.
pub fn delete_full(db: &Connection) -> Result<()> {
    db.execute_batch("PRAGMA journal_mode=DELETE; PRAGMA synchronous=FULL;")
}
