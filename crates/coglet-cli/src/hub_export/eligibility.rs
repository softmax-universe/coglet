//! Refusal of known raw Hub databases, NOT a public-data classifier.
//! Inspect only the isolated, consistent snapshot. Never open it with Store or
//! Authority: their initializers can migrate data and depend on build features.
use anyhow::{Result, ensure};
use rusqlite::{Connection, OpenFlags};
use std::{collections::BTreeSet, io::Read, path::Path};

/// Receipt framing/digests do not establish that the bytes are a trace.
pub(super) fn refuse_disguised_database(path: &Path) -> Result<()> {
    let mut header = [0u8; 16];
    let mut file = crate::backup::open_regular(path)?;
    if file.read(&mut header)? == header.len() && &header == b"SQLite format 3\0" {
        refuse_protected_database(path)?;
    }
    Ok(())
}

pub(super) fn refuse_protected_database(path: &Path) -> Result<()> {
    let db = Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    let names = db
        .prepare("SELECT lower(name) FROM sqlite_schema WHERE type IN ('table','view')")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<BTreeSet<_>>>()?;
    // Store::open's base delivery schema predates private_policy. Refuse even
    // empty stores: absence of private rows now is not a publication policy.
    let store = [
        "cursors",
        "batches",
        "watermarks",
        "events",
        "actions",
        "outcomes",
    ]
    .iter()
    .all(|name| names.contains(*name));
    // Also recognize ownership/capsule and Authority schemas independently,
    // including partial/older databases. No feature-gated code or row payloads
    // are needed, and errors never include retained private content.
    let protected_marker = [
        "private_policy",
        "private_transfer",
        "private_delivery_identity",
        "operator_private",
        "operator_observations",
        "operator_operations",
        "proto_peers",
        "proto_delegations",
        "proto_invites",
        "proto_scopes",
        "proto_grants",
        "proto_ended_tickets",
        "proto_operator_windows",
    ]
    .iter()
    .any(|name| names.contains(*name));
    ensure!(
        !store && !protected_marker,
        "protected Hub Store/Authority database cannot be exported or replicated; raw logical rows are not sanitized"
    );
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn schema_refusal_does_not_depend_on_rows_filename_or_features() {
        for schema in [
            "CREATE TABLE private_policy(x)",
            "CREATE TABLE proto_invites(x)",
            "CREATE TABLE OPERATOR_PRIVATE(x)",
            "CREATE TABLE cursors(x); CREATE TABLE batches(x); CREATE TABLE watermarks(x);
             CREATE TABLE events(x); CREATE TABLE actions(x); CREATE TABLE outcomes(x)",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("ordinary.sqlite3");
            Connection::open(&path)
                .unwrap()
                .execute_batch(schema)
                .unwrap();
            let err = refuse_protected_database(&path).unwrap_err();
            assert!(err.to_string().contains("protected Hub Store/Authority"));
        }
    }

    #[test]
    fn unknown_schema_is_not_a_claim_of_public_content() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        Connection::open(&path)
            .unwrap()
            .execute_batch("CREATE TABLE synthetic(value); INSERT INTO synthetic VALUES('test')")
            .unwrap();
        refuse_protected_database(&path).unwrap();
    }
}
