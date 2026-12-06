//! Conservative refusal for the audited trusted-local peering setters.
//!
//! This is not a drain executor or successful revoke. A caller must first stage
//! its authenticated original-operation drain, release locks, and supervise real
//! transport retirement. In particular a kill caller must not treat unavailable
//! as a successful latch. No private serving or remote drain ACK is implied.
use crate::{Error, Result};
use rusqlite::Transaction;

pub(super) fn require_retirement_in(tx: &Transaction<'_>) -> Result<()> {
    // Serialize the check with both registration and each real write. Also make
    // accidental use in a Deferred stale snapshot fail instead of creating a
    // read-check/write gap. This zero-row write never mutates a pin or audit.
    tx.execute("UPDATE peering_links SET active=active WHERE 0", [])?;
    let registry_tables: i64 = tx.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN
         ('proto_peers','proto_publications','proto_publication_drains')",
        [],
        |r| r.get(0),
    )?;
    if registry_tables == 0 {
        // Standalone Store has historically supported provisioning before the
        // first Authority opens this same file. It cannot have registrations.
        // Never interpret an incomplete Authority schema as that pristine case.
        let partial: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema
             WHERE type='table' AND name GLOB 'proto_*')",
            [],
            |r| r.get(0),
        )?;
        return if partial {
            Err(Error::Unavailable)
        } else {
            Ok(())
        };
    }
    if registry_tables != 3 {
        return Err(Error::Unavailable);
    }
    let active: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_publications WHERE active=1)",
        [],
        |r| r.get(0),
    )?;
    if active {
        Err(Error::Unavailable)
    } else {
        Ok(())
    }
}
