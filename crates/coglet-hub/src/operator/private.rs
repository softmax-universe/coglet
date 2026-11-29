//! ADR-0047 private observation custody: bytes live only in a protected table,
//! never in receipts, audit records or errors. Reservation precedes dispatch.
use super::{PeerIdentity, Request, valid_current};
use crate::{Error, Result, Store};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};

/// Upper bound on one stored payload (ADR-0047: 65536 decoded bytes, hex-doubled,
/// plus JSON framing).
pub const RESULT_BOUND: u64 = 2 * 65536 + 1024;

pub(crate) fn initialize(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS operator_private(
        uid INTEGER NOT NULL, id TEXT NOT NULL, device TEXT NOT NULL, target TEXT NOT NULL,
        reserved INTEGER NOT NULL, payload TEXT,
        state TEXT NOT NULL CHECK(state IN ('reserved','committed','released','purged')),
        PRIMARY KEY(uid,id));",
    )?;
    Ok(())
}

/// Shape-check a downstream observation against its operation (ADR-0047).
fn valid_observation(op: &str, result: &Value, from_offset: Option<u64>) -> bool {
    match op {
        "manage.read" => {
            valid_current("hub-read-result", result)
                && result["text"].as_str().is_some_and(|t| t.len() <= 65536)
        }
        "manage.tail_log" => {
            let Some(o) = result.as_object().filter(|o| o.len() == 2) else {
                return false;
            };
            let (Some(hex), Some(next)) = (
                o.get("hex").and_then(Value::as_str),
                o.get("next_offset").and_then(Value::as_u64),
            ) else {
                return false;
            };
            hex.len() <= 2 * 65536
                && hex.len() % 2 == 0
                && hex
                    .bytes()
                    .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                && from_offset
                    .and_then(|f| f.checked_add((hex.len() / 2) as u64))
                    .is_some_and(|end| end == next)
        }
        _ => false,
    }
}

impl Store {
    /// Reserve quota before dispatch. Idempotent for an already-reserved ID;
    /// quota exhaustion refuses new work and never evicts.
    pub fn attach_reserve(&mut self, uid: u32, request: &Request, quota: u64) -> Result<()> {
        if !request.is_attach() {
            return Err(Error::Invalid);
        }
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let p = &request.value()["params"];
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let admitted: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM operator_operations WHERE uid=?1 AND id=?2",
                params![uid, id],
                |r| r.get(0),
            )
            .optional()?;
        if admitted.is_none() {
            return Err(Error::Denied);
        }
        let existing: Option<i64> = tx
            .query_row(
                "SELECT 1 FROM operator_private WHERE uid=?1 AND id=?2",
                params![uid, id],
                |r| r.get(0),
            )
            .optional()?;
        if existing.is_some() {
            return Ok(());
        }
        let used: i64 = tx.query_row(
            "SELECT coalesce(sum(reserved),0) FROM operator_private",
            [],
            |r| r.get(0),
        )?;
        if (used as u64).saturating_add(RESULT_BOUND) > quota {
            return Err(Error::Full);
        }
        tx.execute(
            "INSERT INTO operator_private VALUES(?1,?2,?3,?4,?5,NULL,'reserved')",
            params![
                uid,
                id,
                p["device"].as_str().ok_or(Error::Invalid)?,
                p["target"].as_str().ok_or(Error::Invalid)?,
                RESULT_BOUND as i64
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Atomically commit the observation bytes and the applied receipt. The
    /// stored receipt/response carries a null result; audit never sees bytes.
    pub fn attach_commit(&mut self, uid: u32, request: &Request, result: Value) -> Result<Value> {
        let op = request.value()["op"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        let from = request.value()["params"]["tail"]["from_offset"].as_u64();
        if !request.is_attach() || !valid_observation(&op, &result, from) {
            return Err(Error::Invalid);
        }
        let payload = serde_json::to_string(&result)?;
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        let size = payload.len() as i64;
        // Only a live reservation may commit; a retried/failed/purged ID is
        // never resurrected nor handed a caller-supplied result.
        let live: Option<i64> = self
            .db
            .query_row(
                "SELECT 1 FROM operator_private WHERE uid=?1 AND id=?2 AND state='reserved'",
                params![uid, id],
                |r| r.get(0),
            )
            .optional()?;
        if live.is_none() {
            return Err(Error::Denied);
        }
        let mut response = self.operator_terminal(uid, request, "applied", None, |tx| {
            let n = tx.execute(
                "UPDATE operator_private SET payload=?3,reserved=?4,state='committed' \
                 WHERE uid=?1 AND id=?2 AND state='reserved' AND ?4<=reserved",
                params![uid, id, payload, size],
            )?;
            if n != 1 {
                return Err(Error::Denied);
            }
            Ok(Value::Null)
        })?;
        response["result"] = result;
        Ok(response)
    }

    /// Terminal failure/cancel: release the reservation with the receipt.
    pub fn attach_fail(&mut self, uid: u32, request: &Request, error: Value) -> Result<Value> {
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?
            .to_owned();
        self.operator_terminal(uid, request, "failed", Some(error), |tx| {
            tx.execute(
                "UPDATE operator_private SET payload=NULL,reserved=0,state='released' \
                 WHERE uid=?1 AND id=?2 AND state='reserved'",
                params![uid, id],
            )?;
            Ok(Value::Null)
        })
    }

    /// Authorized exact retry: the ORIGINAL observation, never a new sample.
    /// A purged result is a pre-disclosure `permission_denied`.
    pub fn attach_retrieve(&mut self, uid: u32, request: &Request) -> Result<Value> {
        let peer = PeerIdentity {
            uid,
            gid: None,
            pid: None,
        };
        let mut response = self.operator_admit(peer, request)?;
        if response["receipt"]["state"] != "applied" {
            return Ok(response);
        }
        let id = request.value()["operation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let payload: Option<Option<String>> = self
            .db
            .query_row(
                "SELECT payload FROM operator_private WHERE uid=?1 AND id=?2 AND state='committed'",
                params![uid, id],
                |r| r.get(0),
            )
            .optional()?;
        let payload = payload.flatten().ok_or(Error::Denied)?;
        response["result"] = serde_json::from_str(&payload)?;
        Ok(response)
    }

    /// Revoke / mapping replacement / generation change / trusted retirement:
    /// atomically delete payloads and release quota. Receipts and ID/digest
    /// tombstones stay permanently. `target=None` purges the whole device.
    pub fn attach_purge(&mut self, uid: u32, device: &str, target: Option<&str>) -> Result<u64> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE operator_private SET payload=NULL,reserved=0,state='purged' \
             WHERE uid=?1 AND device=?2 AND (?3 IS NULL OR target=?3) \
             AND state IN ('reserved','committed')",
            params![uid, device, target],
        )?;
        crate::audit(
            &tx,
            json!({"method":"operator.attach_purge","uid":uid,"device":device,"target":target,"rows":n}),
        )?;
        tx.commit()?;
        Ok(n as u64)
    }

    pub fn attach_reserved_bytes(&self) -> Result<u64> {
        let used: i64 = self.db.query_row(
            "SELECT coalesce(sum(reserved),0) FROM operator_private",
            [],
            |r| r.get(0),
        )?;
        Ok(used as u64)
    }
}
