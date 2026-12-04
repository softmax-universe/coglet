//! Append-only attempt and receiver evidence in the existing Store.
use crate::kernel::valid;
use crate::{Error, Result, audit};
use coglet_proto::wire;
use rusqlite::{Connection, OptionalExtension, Transaction, params};
use serde_json::{Value, json};

// Requests carry only a hash, size, identity and scope, never the patch body.
const MAX_REQUEST: usize = 4096;

pub(in crate::kernel::promotion) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS promotion_dispatch_signing_v1(
            operation_id TEXT PRIMARY KEY NOT NULL) WITHOUT ROWID;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_signing_no_replace
            BEFORE INSERT ON promotion_dispatch_signing_v1
            WHEN EXISTS(SELECT 1 FROM promotion_dispatch_signing_v1 WHERE operation_id=NEW.operation_id)
            BEGIN SELECT RAISE(ABORT,'retained signing claim'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_signing_no_update
            BEFORE UPDATE ON promotion_dispatch_signing_v1
            BEGIN SELECT RAISE(ABORT,'immutable signing claim'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_signing_no_delete
            BEFORE DELETE ON promotion_dispatch_signing_v1
            BEGIN SELECT RAISE(ABORT,'retained signing claim'); END;
         CREATE TABLE IF NOT EXISTS promotion_dispatch_attempts(
            operation_id TEXT PRIMARY KEY NOT NULL, request BLOB NOT NULL
                CHECK(length(request) BETWEEN 1 AND 4096),
            sha256 TEXT NOT NULL CHECK(length(sha256)=64));
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_attempt_no_replace
            BEFORE INSERT ON promotion_dispatch_attempts
            WHEN EXISTS(SELECT 1 FROM promotion_dispatch_attempts WHERE operation_id=NEW.operation_id)
            BEGIN SELECT RAISE(ABORT,'retained dispatch'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_attempt_no_update
            BEFORE UPDATE ON promotion_dispatch_attempts
            BEGIN SELECT RAISE(ABORT,'immutable dispatch'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_attempt_no_delete
            BEFORE DELETE ON promotion_dispatch_attempts
            BEGIN SELECT RAISE(ABORT,'retained dispatch'); END;",
    )?;
    db.prepare("SELECT operation_id FROM promotion_dispatch_signing_v1 LIMIT 0")?;
    // At most one queued and one terminal observation per attempted operation.
    // The table's blob limit mirrors the transport's frame cap.
    db.execute_batch(&format!(
        "CREATE TABLE IF NOT EXISTS promotion_dispatch_receipts(
            operation_id TEXT NOT NULL, terminal INTEGER NOT NULL CHECK(terminal IN (0,1)),
            reply BLOB NOT NULL CHECK(length(reply) BETWEEN 1 AND {}),
            PRIMARY KEY(operation_id,terminal));
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_receipt_no_replace
            BEFORE INSERT ON promotion_dispatch_receipts
            WHEN NOT EXISTS(SELECT 1 FROM promotion_dispatch_attempts WHERE operation_id=NEW.operation_id)
              OR EXISTS(SELECT 1 FROM promotion_dispatch_receipts
                         WHERE operation_id=NEW.operation_id AND (terminal=NEW.terminal OR terminal=1))
            BEGIN SELECT RAISE(ABORT,'invalid dispatch receipt transition'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_receipt_no_update
            BEFORE UPDATE ON promotion_dispatch_receipts
            BEGIN SELECT RAISE(ABORT,'immutable dispatch receipt'); END;
         CREATE TRIGGER IF NOT EXISTS promotion_dispatch_receipt_no_delete
            BEFORE DELETE ON promotion_dispatch_receipts
            BEGIN SELECT RAISE(ABORT,'retained dispatch receipt'); END;",
        wire::MAX_FRAME
    ))?;
    Ok(())
}

pub(in crate::kernel::promotion) fn ensure_fresh(
    tx: &Transaction<'_>,
    operation: &str,
) -> Result<()> {
    let blocked: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM promotion_dispatch_signing_v1 WHERE operation_id=?1)
             OR EXISTS(SELECT 1 FROM promotion_dispatch_attempts WHERE operation_id=?1)
             OR EXISTS(SELECT 1 FROM promotion_dispatch_receipts WHERE operation_id=?1)
             OR EXISTS(SELECT 1 FROM promotion_outbox WHERE operation_id=?1)
             OR EXISTS(SELECT 1 FROM promotion_outbox_bases WHERE operation_id=?1)
             OR EXISTS(SELECT 1 FROM promotion_outbox_commitments WHERE operation_id=?1)",
        [operation],
        |r| r.get(0),
    )?;
    if blocked {
        return Err(Error::Unavailable);
    }
    Ok(())
}

pub(in crate::kernel::promotion) fn claim_signing(
    tx: &Transaction<'_>,
    target: &str,
    operation: &str,
    generation: u64,
) -> Result<()> {
    if tx.execute(
        "INSERT INTO promotion_dispatch_signing_v1 VALUES(?1)",
        [operation],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    audit(
        tx,
        json!({
            "method":"promotion.dispatch.signing","target":target,"operation_id":operation,
            "generation":generation,"outcome":"claimed"
        }),
    )
}

pub(in crate::kernel::promotion) fn require_signing_claim(
    tx: &Transaction<'_>,
    operation: &str,
) -> Result<()> {
    tx.query_row(
        "SELECT 1 FROM promotion_dispatch_signing_v1 WHERE operation_id=?1",
        [operation],
        |_| Ok(()),
    )
    .optional()?
    .ok_or(Error::Denied)
}

fn encode(value: &Value, max: usize) -> Result<Vec<u8>> {
    let bytes = wire::encode(value).map_err(|_| Error::Invalid)?;
    if bytes.len() > max {
        return Err(Error::Full);
    }
    Ok(bytes)
}

pub(in crate::kernel::promotion) struct Attempt {
    request: Vec<u8>,
    sha256: String,
}

impl Attempt {
    #[cfg(unix)]
    pub(in crate::kernel::promotion) fn request(&self) -> Result<Value> {
        wire::decode(&self.request).map_err(|_| Error::Invalid)
    }

    pub(in crate::kernel::promotion) fn matches(
        &self,
        request: &Value,
        sha256: &str,
    ) -> Result<()> {
        if self.sha256 != sha256 || self.request != encode(request, MAX_REQUEST)? {
            return Err(Error::Denied);
        }
        Ok(())
    }
}

pub(in crate::kernel::promotion) fn attempt(
    tx: &Transaction<'_>,
    operation: &str,
) -> Result<Option<Attempt>> {
    Ok(tx
        .query_row(
            "SELECT request,sha256 FROM promotion_dispatch_attempts WHERE operation_id=?1
            AND length(request) BETWEEN 1 AND ?2 AND length(CAST(sha256 AS BLOB))=64",
            params![operation, MAX_REQUEST as i64],
            |r| {
                Ok(Attempt {
                    request: r.get(0)?,
                    sha256: r.get(1)?,
                })
            },
        )
        .optional()?)
}

pub(in crate::kernel::promotion) fn claim(
    tx: &Transaction<'_>,
    patch: &Value,
    sha256: &str,
) -> Result<()> {
    if !valid("hub-request", patch) {
        return Err(Error::Invalid);
    }
    let operation = patch["correlation_id"].as_str().ok_or(Error::Invalid)?;
    if tx.execute(
        "INSERT INTO promotion_dispatch_attempts(operation_id,request,sha256) VALUES(?1,?2,?3)",
        params![operation, encode(patch, MAX_REQUEST)?, sha256],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    audit(
        tx,
        json!({
            "method":"manage.patch","operation_id":operation,"target":patch["target"],
            "context":patch["context"],"sha256":sha256,"outcome":"attempted"
        }),
    )
}

fn validate_receipt(reply: &Value, operation: &str) -> Result<bool> {
    if reply["type"] == "error" {
        return Err(Error::Unavailable);
    }
    if reply["type"] != "reply"
        || !valid("hub-frame", reply)
        || !valid("hub-mutation-receipt", &reply["result"])
        || reply["result"]["operation_id"] != operation
    {
        return Err(Error::Invalid);
    }
    Ok(reply["result"]["state"] != "queued")
}

pub(in crate::kernel::promotion) fn terminal(
    tx: &Transaction<'_>,
    operation: &str,
) -> Result<Option<Value>> {
    let saved: Option<Vec<u8>> = tx
        .query_row(
            "SELECT CASE WHEN length(reply) BETWEEN 1 AND ?2 THEN reply END
            FROM promotion_dispatch_receipts WHERE operation_id=?1 AND terminal=1",
            params![operation, wire::MAX_FRAME as i64],
            |r| r.get(0),
        )
        .optional()?;
    saved
        .map(|saved| {
            let reply = wire::decode(&saved).map_err(|_| Error::Invalid)?;
            if !validate_receipt(&reply, operation)? {
                return Err(Error::Invalid);
            }
            Ok(reply)
        })
        .transpose()
}

pub(in crate::kernel::promotion) fn record(
    tx: &Transaction<'_>,
    patch: &Value,
    reply: &Value,
) -> Result<Value> {
    let operation = patch["correlation_id"].as_str().ok_or(Error::Invalid)?;
    let is_terminal = validate_receipt(reply, operation)?;
    if let Some(saved) = terminal(tx, operation)? {
        return Ok(saved);
    }
    let new = tx.execute(
        "INSERT INTO promotion_dispatch_receipts(operation_id,terminal,reply)
         SELECT ?1,?2,?3 WHERE NOT EXISTS(
            SELECT 1 FROM promotion_dispatch_receipts WHERE operation_id=?1 AND terminal=?2)",
        params![operation, is_terminal, encode(reply, wire::MAX_FRAME)?],
    )?;
    if new == 0 {
        // A repeated queued observation legitimately retains only the first
        // sample. Zero affected rows without that prior custody is instead a
        // suppressed insertion (for example RAISE(IGNORE)), never success.
        let retained: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM promotion_dispatch_receipts
             WHERE operation_id=?1 AND terminal=?2)",
            params![operation, is_terminal],
            |r| r.get(0),
        )?;
        if !retained {
            return Err(Error::Unavailable);
        }
    } else if new == 1 {
        audit(
            tx,
            json!({
                "method":"promotion.dispatch.receipt","operation_id":operation,"target":patch["target"],
                "context":patch["context"],"correlation_id":reply["correlation_id"],
                "outcome":reply["result"]["state"]
            }),
        )?;
    } else {
        return Err(Error::Unavailable);
    }
    Ok(reply.clone())
}
