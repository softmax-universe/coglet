//! A signing generation is burned BEFORE entering the adapter, not when the
//! later admission transaction happens to commit. This table is not live state.
//! An interrupted reservation is deliberately not retryable: only an exact final
//! receipt can replay. Otherwise use a new request ID and a higher generation.
use crate::{Error, Result, audit};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;

pub(super) struct Reservation {
    pub generation: u64,
    pub operation_id: String,
}
pub(super) enum Outcome {
    Reserved(Reservation),
    Replay(Vec<u8>),
    Conflict,
    Exhausted,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS promotion_signing_watermarks(
            target TEXT PRIMARY KEY, generation TEXT NOT NULL);
        CREATE TABLE IF NOT EXISTS promotion_signing_reservations(
            actor TEXT NOT NULL, target TEXT NOT NULL, request_id TEXT NOT NULL,
            input BLOB NOT NULL, context TEXT NOT NULL, generation TEXT NOT NULL,
            operation_id TEXT NOT NULL UNIQUE,
            PRIMARY KEY(actor,target,request_id));
        CREATE TRIGGER IF NOT EXISTS promotion_signing_reservations_no_update
            BEFORE UPDATE ON promotion_signing_reservations BEGIN SELECT RAISE(ABORT,'immutable signing reservation'); END;
        CREATE TRIGGER IF NOT EXISTS promotion_signing_reservations_no_delete
            BEFORE DELETE ON promotion_signing_reservations BEGIN SELECT RAISE(ABORT,'retained signing reservation'); END;
        CREATE TRIGGER IF NOT EXISTS promotion_signing_watermarks_no_delete
            BEFORE DELETE ON promotion_signing_watermarks BEGIN SELECT RAISE(ABORT,'retained signing watermark'); END;",
    )?;
    Ok(())
}

/// Called under the kernel boundary fence, outside the admission transaction.
/// SQL IMMEDIATE also serializes independent Kernel instances/processes. No
/// signing occurs unless this transaction (including its audit) commits. The
/// expected generation is still the existing promotion_state CAS, not a license
/// to reuse a burned signing generation. Refused requests may leave legal gaps.
pub(super) fn reserve(
    db: &mut Connection,
    actor: &str,
    target: &str,
    request_id: &str,
    input: &[u8],
    context: &str,
) -> Result<Outcome> {
    let tx = db.transaction_with_behavior(TransactionBehavior::Immediate)?;
    let receipt: Option<(Vec<u8>, String, Vec<u8>)> = tx.query_row(
        "SELECT input,context,response FROM promotion_receipts WHERE actor=?1 AND target=?2 AND id=?3",
        params![actor,target,request_id], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)),
    ).optional()?;
    if let Some((old, old_context, reply)) = receipt {
        return Ok(if old == input && old_context == context {
            Outcome::Replay(reply)
        } else {
            Outcome::Conflict
        });
    }
    let previous: Option<(Vec<u8>, String)> = tx.query_row(
        "SELECT input,context FROM promotion_signing_reservations WHERE actor=?1 AND target=?2 AND request_id=?3",
        params![actor,target,request_id], |r| Ok((r.get(0)?,r.get(1)?)),
    ).optional()?;
    if let Some((old, old_context)) = previous {
        // Even byte-identical retry cannot reconstruct whether a signature escaped
        // before a crash. Never call the adapter again for this reservation.
        return if old == input && old_context == context {
            Err(Error::Full)
        } else {
            Ok(Outcome::Conflict)
        };
    }
    let live: Option<String> = tx
        .query_row(
            "SELECT generation FROM promotion_state WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .optional()?;
    let reserved: Option<String> = tx
        .query_row(
            "SELECT generation FROM promotion_signing_watermarks WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .optional()?;
    let parse = |s: Option<String>| -> Result<u64> {
        s.map_or(Ok(0), |s| s.parse().map_err(|_| Error::Invalid))
    };
    let Some(generation) = parse(live)?.max(parse(reserved)?).checked_add(1) else {
        return Ok(Outcome::Exhausted);
    };
    let operation_id = super::admission::id();
    tx.execute(
        "INSERT INTO promotion_signing_watermarks VALUES(?1,?2) ON CONFLICT(target) DO UPDATE SET generation=excluded.generation",
        params![target,generation.to_string()],
    )?;
    tx.execute(
        "INSERT INTO promotion_signing_reservations VALUES(?1,?2,?3,?4,?5,?6,?7)",
        params![
            actor,
            target,
            request_id,
            input,
            context,
            generation.to_string(),
            operation_id
        ],
    )?;
    audit(
        &tx,
        json!({"method":"operator.promotion_reserve","target":target,
        "actor":actor,"correlation_id":request_id,"operation_id":operation_id,
        "generation":generation,"outcome":"burned"}),
    )?;
    tx.commit()?;
    Ok(Outcome::Reserved(Reservation {
        generation,
        operation_id,
    }))
}
