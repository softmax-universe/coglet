//! Read-only lifetime witnesses. Never repair corrupt custody or infer a reset
//! from refreshed grants. Called under the Authority SQL writer transaction.
use super::*;

/// An existing partial patch schema is corruption, not a fresh patch store.
/// Patch tables are one unreleased schema family, created together. Validate
/// before CREATE IF NOT EXISTS can erase evidence of missing tables/guards.
pub(super) fn initialize(db: &mut Connection) -> Result<()> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE name GLOB 'proto_patch_*')",
        [],
        |r| r.get(0),
    )?;
    if exists {
        let expected = Connection::open_in_memory()?;
        expected.execute_batch(SCHEMA)?;
        let mut schema = expected.prepare("SELECT type,name,sql FROM sqlite_master WHERE sql IS NOT NULL AND name GLOB 'proto_patch_*'")?;
        let rows = schema.query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        for row in rows {
            let (kind, name, sql) = row?;
            let retained: Option<String> = tx
                .query_row(
                    "SELECT sql FROM sqlite_master WHERE type=?1 AND name=?2",
                    params![kind, name],
                    |r| r.get(0),
                )
                .optional()?;
            if kind == "table" {
                if retained.is_none() || columns(&tx, &name)? != columns(&expected, &name)? {
                    return Err(StoreError::Storage);
                }
            } else if retained.as_deref() != Some(sql.as_str()) {
                return Err(StoreError::Storage);
            }
        }
        // All retained identities, including ones whose summaries disappeared.
        let mut scopes = tx.prepare("SELECT peer,target FROM proto_patch_operations UNION SELECT peer,target FROM proto_patch_audit UNION SELECT hub,target FROM proto_patch_staging UNION SELECT hub,target FROM proto_patch_watermarks")?;
        let pairs =
            scopes.query_map([], |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)))?;
        for pair in pairs {
            let (peer, target) = pair?;
            watermark(&tx, peer.parse().map_err(|_| StoreError::Storage)?, &target)?;
        }
    } else {
        tx.execute_batch(SCHEMA)?;
    }
    tx.commit()?;
    Ok(())
}

// Names originate only from the fixed in-memory SCHEMA, never the caller.
fn columns(db: &Connection, table: &str) -> Result<Vec<(String, String, bool, i64)>> {
    let mut query = db.prepare(&format!("PRAGMA table_info({table})"))?;
    query
        .query_map([], |r| Ok((r.get(1)?, r.get(2)?, r.get(3)?, r.get(5)?)))?
        .collect::<std::result::Result<Vec<_>, _>>()
        .map_err(Into::into)
}

/// Compare compact immutable completion witnesses with mutable summaries.
/// Both directions matter: missing audit cannot legitimize a missing summary,
/// and a failed high-generation request must not burn a code generation.
pub(super) fn applied_floor(db: &Connection, hub: EndpointId, target: &str) -> Result<u64> {
    let peer = hub.to_string();
    let broken: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_patch_operations o
         LEFT JOIN proto_patch_audit a ON a.peer=o.peer AND a.target=o.target AND a.operation_id=o.operation_id
         WHERE o.peer=?1 AND o.target=?2 AND (
           json_extract(o.receipt,'$.state') IS NULL OR
           json_extract(o.receipt,'$.operation_id') IS NOT o.operation_id OR
           (json_extract(o.receipt,'$.state')!='queued' AND (a.operation_id IS NULL OR a.outcome!=o.receipt OR a.digest!=o.digest)) OR
           (json_extract(o.receipt,'$.state')='queued' AND a.operation_id IS NOT NULL)))",
        params![peer, target], |r| r.get(0),
    )?;
    if broken {
        return Err(StoreError::Storage);
    }
    let mut query = db.prepare(
        "SELECT a.generation,a.outcome,o.receipt,a.digest,o.digest,a.operation_id
         FROM proto_patch_audit a LEFT JOIN proto_patch_operations o
         ON o.peer=a.peer AND o.target=a.target AND o.operation_id=a.operation_id
         WHERE a.peer=?1 AND a.target=?2",
    )?;
    let mut rows = query.query(params![peer, target])?;
    let mut high = 0;
    while let Some(row) = rows.next()? {
        let generation: String = row.get(0)?;
        let generation = generation.parse::<u64>().map_err(|_| StoreError::Storage)?;
        let outcome: String = row.get(1)?;
        let receipt: String = row.get(2)?;
        let digest: String = row.get(3)?;
        let original_digest: String = row.get(4)?;
        let id: String = row.get(5)?;
        let value = parse(&outcome)?;
        if outcome != receipt
            || digest != original_digest
            || !valid("hub-mutation-receipt", &value)
            || value["operation_id"] != id
            || !matches!(
                value["state"].as_str(),
                Some("applied" | "failed" | "cancelled")
            )
        {
            return Err(StoreError::Storage);
        }
        if value["state"] == "applied" {
            if generation == 0 {
                return Err(StoreError::Storage);
            }
            high = high.max(generation);
        }
    }
    Ok(high)
}

pub(super) fn staging_witness(db: &Connection, hub: EndpointId, target: &str) -> Result<()> {
    let broken: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_patch_staging s
         LEFT JOIN proto_patch_audit a ON a.peer=s.hub AND a.target=s.target AND a.operation_id=s.operation_id
         WHERE s.hub=?1 AND s.target=?2 AND (a.operation_id IS NULL OR
           json_extract(a.outcome,'$.state') IS NOT 'applied' OR a.generation!=s.generation OR a.revision!=s.revision))",
        params![hub.to_string(), target], |r| r.get(0),
    )?;
    if broken {
        Err(StoreError::Storage)
    } else {
        Ok(())
    }
}
