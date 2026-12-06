//! Monetary ledger primitives for embedding in a caller-owned sole Store writer.
//!
//! These are trusted-local accounting, NOT provider/Work/Session authorization.
//! The host must begin IMMEDIATE before authorization, bind exact configuration
//! and provenance, and commit the outer transaction before any provider I/O.
//! No provider, secret lookup, readiness RPC, retry or second database is opened.
//! Per-operation savepoints make failures atomic even if the caller elects to
//! commit unrelated outer work. Audit/custody callbacks run inside that savepoint
//! on the SAME connection; they must check affected rows and never commit it.
use super::*;
use recovery::RequestState;
use rusqlite::Transaction;

/// Observation only, never a reusable dispatch capability. Only NewlyClaimed may
/// be sent once, AFTER the outer COMMIT and fresh actual-operation authorization.
/// AlreadyClaimed and Terminal must never cause another provider call.
#[derive(Debug, PartialEq, Eq)]
pub enum Claim {
    NewlyClaimed,
    AlreadyClaimed,
    Terminal,
}

pub(super) fn one(result: rusqlite::Result<usize>) -> Result<()> {
    if result.map_err(db)? != 1 {
        return Err("required ledger write suppressed".into());
    }
    Ok(())
}

pub(super) fn initialize_schema(conn: &Connection) -> Result<()> {
    conn.execute_batch(
        "CREATE TABLE IF NOT EXISTS accounts (
            coglet TEXT PRIMARY KEY, budget INTEGER NOT NULL CHECK(budget>=0),
            spent INTEGER NOT NULL DEFAULT 0 CHECK(spent>=0),
            reserved INTEGER NOT NULL DEFAULT 0 CHECK(reserved>=0));
        CREATE TABLE IF NOT EXISTS requests (
            ordinal INTEGER PRIMARY KEY, coglet TEXT NOT NULL, id TEXT NOT NULL,
            request BLOB NOT NULL, provider TEXT NOT NULL, ceiling INTEGER NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('queued','uncertain','terminal')),
            reply BLOB, cost INTEGER, inbox BLOB, UNIQUE(coglet,id));",
    )
    .map_err(db)?;
    policies::init(conn)?;
    delivery::init(conn)?;
    driver::init(conn)
}

/// Install the EXISTING Gateway schema, without changing connection PRAGMAs.
/// Host provisioning owns WAL/FULL, schema compatibility and table namespaces.
/// No second registry/ledger is created: Gateway can read this same file later.
pub fn initialize(tx: &mut Transaction<'_>) -> Result<()> {
    let save = tx.savepoint().map_err(db)?;
    initialize_schema(&save)?;
    save.commit().map_err(db)
}

fn account(conn: &Connection, coglet: &str) -> Result<Ledger> {
    let ledger = conn
        .query_row(
            "SELECT budget,spent,reserved FROM accounts WHERE coglet=?",
            [coglet],
            |r| {
                Ok(Ledger {
                    budget: r.get(0)?,
                    spent: r.get(1)?,
                    reserved: r.get(2)?,
                })
            },
        )
        .map_err(db)?;
    if ledger.budget < 0
        || ledger.spent < 0
        || ledger.reserved < 0
        || ledger
            .spent
            .checked_add(ledger.reserved)
            .ok_or("ledger overflow")?
            > ledger.budget
    {
        return Err("inconsistent ledger exposure".into());
    }
    let (reserved, spent, invalid): (i64, i64, i64) = conn.query_row(
        "SELECT COALESCE(SUM(CASE WHEN state IN ('queued','uncertain') THEN ceiling ELSE 0 END),0),
                COALESCE(SUM(CASE WHEN state='terminal' THEN cost ELSE 0 END),0),
                COALESCE(SUM(CASE WHEN ceiling<=0 OR state NOT IN ('queued','uncertain','terminal')
                    OR (state='terminal' AND (cost IS NULL OR cost<0 OR cost>ceiling)) THEN 1 ELSE 0 END),0)
         FROM requests WHERE coglet=?",
        [coglet], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
    ).map_err(db)?;
    // SUM overflow/type failure is a refusal, never a saturating/float balance.
    // An individual reserved>=ceiling check can spend another request's money.
    if invalid != 0 || reserved != ledger.reserved || spent != ledger.spent {
        return Err("ledger request exposure mismatch".into());
    }
    Ok(ledger)
}

/// Trusted operator provisioning in the exact host transaction; never guest policy.
pub fn set_budget(tx: &mut Transaction<'_>, coglet: &str, budget: i64) -> Result<()> {
    encode_typed("coglet-id", &coglet)?;
    if budget < 0 {
        return Err("negative budget".into());
    }
    let save = tx.savepoint().map_err(db)?;
    one(save.execute(
        "INSERT INTO accounts(coglet,budget) VALUES(?,?) ON CONFLICT(coglet) DO UPDATE SET budget=excluded.budget WHERE accounts.spent+accounts.reserved<=excluded.budget",
        params![coglet,budget],
    ))?;
    account(&save, coglet)?;
    save.commit().map_err(db)
}

fn validate(call: &Call) -> Result<(&str, Vec<u8>)> {
    encode_typed("coglet-id", &call.coglet)?;
    let raw = encode_json("llm-request", &call.request)?;
    if call.request["capability"] != "llm.complete" || call.provider.is_empty() || call.ceiling <= 0
    {
        return Err("invalid call binding".into());
    }
    Ok((call.request["id"].as_str().ok_or("id")?, raw))
}

fn no_cache(conn: &Connection, coglet: &str, id: &str) -> Result<()> {
    let enabled:bool = conn.query_row(
        "SELECT EXISTS(SELECT 1 FROM policies WHERE coglet=? AND revision IS NOT NULL) OR EXISTS(SELECT 1 FROM cache_bindings WHERE coglet=? AND id=?)",
        params![coglet,coglet,id], |r|r.get(0),
    ).map_err(db)?;
    if enabled {
        return Err("transaction dispatch requires cache disabled".into());
    }
    Ok(())
}

fn exact(conn: &Connection, call: &Call, id: &str) -> Result<Option<recovery::RequestRecord>> {
    let row = recovery::lookup(conn, &call.coglet, id)?;
    if let Some(row) = &row
        && (row.call.request != call.request
            || row.call.provider != call.provider
            || row.call.ceiling != call.ceiling)
    {
        return Err("original call binding mismatch".into());
    }
    Ok(row)
}

/// Admit and claim a specifically named NEW request in one savepoint. Current
/// host authorization must already have succeeded under this same IMMEDIATE
/// writer, including on retries. Rate and full exposure use the ordinary ledger.
/// The callback must atomically retain exact Work/provider/configuration links
/// and metadata-only audit. It is called ONLY for a new claim, never a retry.
/// Queued legacy work is refused, not repurposed or resumed. No cache is used.
pub fn claim(
    tx: &mut Transaction<'_>,
    call: &Call,
    now_ms: u64,
    retain: impl FnOnce(&Connection) -> Result<()>,
) -> Result<Claim> {
    let (id, raw) = validate(call)?;
    let now = i64::try_from(now_ms).map_err(|_| "clock overflow")?;
    let save = tx.savepoint().map_err(db)?;
    no_cache(&save, &call.coglet, id)?;
    let ledger = account(&save, &call.coglet)?;
    if let Some(row) = exact(&save, call, id)? {
        if matches!(row.state, RequestState::Queued | RequestState::Uncertain)
            && ledger.reserved < call.ceiling
        {
            return Err("inconsistent original reservation".into());
        }
        return match row.state {
            RequestState::Queued => Err("queued request requires original owner".into()),
            RequestState::Uncertain => Ok(Claim::AlreadyClaimed),
            _ => Ok(Claim::Terminal),
        };
    }
    admit_new(
        &save,
        &call.coglet,
        id,
        &call.request,
        &raw,
        &Route {
            provider: call.provider.clone(),
            ceiling: call.ceiling,
        },
        now,
    )?;
    one(save.execute(
        "UPDATE requests SET state='uncertain' WHERE coglet=? AND id=? AND state='queued'",
        params![call.coglet, id],
    ))?;
    retain(&save)?;
    save.commit().map_err(db)?;
    Ok(Claim::NewlyClaimed)
}

/// Recheck the exact original uncertain call and complete ledger exposure in a
/// caller-owned writer before EACH actual operation. Administrative integrity,
/// not provider/Work/Session authority. No commit, dispatch or receipt return.
pub fn require_uncertain(tx: &Transaction<'_>, call: &Call) -> Result<()> {
    let (id, _) = validate(call)?;
    no_cache(tx, &call.coglet, id)?;
    account(tx, &call.coglet)?;
    if !matches!(
        exact(tx, call, id)?.ok_or("missing original claim")?.state,
        RequestState::Uncertain
    ) {
        return Err("not awaiting original receipt".into());
    }
    Ok(())
}

/// Retain the original receipt and settle exposure under the ACTUAL operation's
/// writer, together with host custody/audit. The host must recheck current full
/// authority, configuration and time in this writer. A failure rolls back this
/// savepoint, retaining the entire original uncertain reservation. No receipt is
/// returned; administrative lookup is not current permission to consume it.
pub fn settle(
    tx: &mut Transaction<'_>,
    call: &Call,
    completion: &Completion,
    retain: impl FnOnce(&Connection) -> Result<()>,
) -> Result<()> {
    let (id, _) = validate(call)?;
    let raw = encode_json("llm-reply", &completion.reply)?;
    if completion.reply["request_id"] != id || completion.cost < 0 || completion.cost > call.ceiling
    {
        return Err("receipt binding/cost mismatch".into());
    }
    let save = tx.savepoint().map_err(db)?;
    no_cache(&save, &call.coglet, id)?;
    let ledger = account(&save, &call.coglet)?;
    if !matches!(
        exact(&save, call, id)?
            .ok_or("missing original claim")?
            .state,
        RequestState::Uncertain
    ) || ledger.reserved < call.ceiling
    {
        return Err("not awaiting original receipt".into());
    }
    let spent = ledger
        .spent
        .checked_add(completion.cost)
        .ok_or("ledger overflow")?;
    one(save.execute(
        "UPDATE accounts SET reserved=reserved-?,spent=? WHERE coglet=?",
        params![call.ceiling, spent, call.coglet],
    ))?;
    one(save.execute("UPDATE requests SET state='terminal',reply=?,cost=? WHERE coglet=? AND id=? AND state='uncertain'",
        params![raw,completion.cost,call.coglet,id]))?;
    retain(&save)?;
    save.commit().map_err(db)
}
