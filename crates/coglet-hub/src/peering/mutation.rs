//! Conservative refusal for the audited trusted-local peering setters.
//!
//! This is not a drain executor or successful revoke. A caller must first stage
//! its authenticated original-operation drain, release locks, and supervise real
//! transport retirement. In particular a kill caller must not treat unavailable
//! as a successful latch. No private serving or remote drain ACK is implied.
use crate::{Error, Result};
use rusqlite::Transaction;

pub(crate) fn require_retirement_in(tx: &Transaction<'_>) -> Result<()> {
    // Serialize the check with both registration and each real write. Also make
    // accidental use in a Deferred stale snapshot fail instead of creating a
    // read-check/write gap. This zero-row write never mutates a pin or audit.
    tx.execute("UPDATE peering_links SET active=active WHERE 0", [])?;
    let registry_tables: i64 = tx.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN
         ('proto_publications','proto_publication_drains')",
        [],
        |r| r.get(0),
    )?;
    // A current Store initializes ONLY the two custody tables. Authority adds
    // all seven core tables. Do not confuse that intentional Store-only shape
    // with a damaged Authority missing peers (or any other core table).
    let authority_tables: i64 = tx.query_row(
        "SELECT count(*) FROM sqlite_schema WHERE type='table' AND name IN
         ('proto_peers','proto_grants','proto_scopes','proto_ended_tickets',
          'proto_delegations','proto_invites','proto_operator_windows')",
        [],
        |r| r.get(0),
    )?;
    if authority_tables == 0 {
        let partial: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table'
             AND name GLOB 'proto_*'
             AND name NOT IN ('proto_publications','proto_publication_drains'))",
            [],
            |r| r.get(0),
        )?;
        if partial {
            return Err(Error::Unavailable);
        }
        if registry_tables == 0 {
            // Historical pristine Store: no Authority/registry could own I/O.
            return Ok(());
        }
    } else if authority_tables != 7 {
        return Err(Error::Unavailable);
    }
    if registry_tables != 2 {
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
