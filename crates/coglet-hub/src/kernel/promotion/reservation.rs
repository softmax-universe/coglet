//! Admission reserves the operation ID and burns a generation before writing
//! the unsigned intent. This allocator is separate from live state and from
//! the one-shot dispatch signing claim. A reserved ID can only replay its
//! exact terminal admission receipt.
use crate::{Error, Result, audit};
use rusqlite::{Connection, OptionalExtension, TransactionBehavior, params};
use serde_json::json;

fn next_generation(live: u64, burned: u64, receiver: u64) -> Option<u64> {
    live.max(burned).max(receiver).checked_add(1)
}

/// Shared sole-Store allocator for restore. Transaction rollback never releases
/// a committed burn; receiver and router floors are independent.
#[cfg(unix)]
pub(super) fn burn(tx: &rusqlite::Transaction<'_>, target: &str, receiver: u64) -> Result<u64> {
    let live: Option<String> = tx
        .query_row(
            "SELECT generation FROM promotion_state WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .optional()?;
    let burned: Option<String> = tx
        .query_row(
            "SELECT generation FROM promotion_signing_watermarks WHERE target=?1",
            [target],
            |r| r.get(0),
        )
        .optional()?;
    let parse = |v: Option<String>| -> Result<u64> {
        v.map_or(Ok(0), |v| {
            let parsed: u64 = v.parse().map_err(|_| Error::Invalid)?;
            if parsed.to_string() != v {
                return Err(Error::Invalid);
            }
            Ok(parsed)
        })
    };
    let generation =
        next_generation(parse(live)?, parse(burned)?, receiver).ok_or(Error::Unavailable)?;
    if tx.execute("INSERT INTO promotion_signing_watermarks VALUES(?1,?2) ON CONFLICT(target) DO UPDATE SET generation=excluded.generation", params![target,generation.to_string()])? != 1 {
        return Err(Error::Unavailable);
    }
    Ok(generation)
}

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
/// SQL IMMEDIATE also serializes independent Kernel instances/processes. The
/// expected generation is still the existing promotion_state CAS, not a license
/// to reuse a burned signing generation. Refused requests may leave legal gaps.
pub(super) struct InstalledReservation<'a> {
    pub hub: iroh::EndpointId,
    pub caller: &'a super::PromotionCaller,
    pub request: &'a serde_json::Value,
    pub basis: &'a coglet_runtime::InstalledPatchBasis,
    pub clock: &'a dyn Fn() -> Option<u64>,
    pub authority: &'a dyn super::PromotionAuthority,
}

pub(super) fn reserve(
    db: &mut Connection,
    actor: &str,
    target: &str,
    request_id: &str,
    input: &[u8],
    context: &str,
    installed: Option<InstalledReservation<'_>>,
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
        // A reservation without a receipt owns this deduplication scope.
        // Preserve it without creating another admission or signing identity.
        return if old == input && old_context == context {
            Err(Error::Full)
        } else {
            Ok(Outcome::Conflict)
        };
    }
    let observed = if let Some(i) = &installed {
        let now = (i.clock)().ok_or(Error::Denied)?;
        super::installed_basis::check(&tx, i.hub, i.caller, i.request, i.basis, now)?;
        super::installed_basis::check_manifest(&tx, i.authority, i.request, i.basis)?;
        Some(now)
    } else {
        None
    };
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
    let floor = installed.as_ref().map_or(0, |i| i.basis.generation_floor());
    let Some(generation) = next_generation(parse(live)?, parse(reserved)?, floor) else {
        return Ok(Outcome::Exhausted);
    };
    let operation_id = super::admission::id();
    if tx.execute(
        "INSERT INTO promotion_signing_watermarks VALUES(?1,?2) ON CONFLICT(target) DO UPDATE SET generation=excluded.generation",
        params![target,generation.to_string()],
    )? != 1
        || tx.execute(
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
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    if let Some(i) = &installed {
        super::installed_basis::retain(&tx, &operation_id, generation, i.basis)?;
        let now = (i.clock)()
            .filter(|now| observed.is_some_and(|prior| *now >= prior))
            .ok_or(Error::Denied)?;
        super::installed_basis::check(&tx, i.hub, i.caller, i.request, i.basis, now)?;
    }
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
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn installed_generation_exceeds_every_independent_floor_and_refuses_overflow() {
        for (live, burned, receiver, want) in [
            (1, 10, 50, 51),
            (1, 100, 50, 101),
            (200, 100, 50, 201),
            (0, 0, 0, 1),
        ] {
            assert_eq!(next_generation(live, burned, receiver), Some(want));
        }
        for (live, burned, receiver) in [(u64::MAX, 0, 0), (0, u64::MAX, 0), (0, 0, u64::MAX)] {
            assert_eq!(next_generation(live, burned, receiver), None);
        }
    }
}
