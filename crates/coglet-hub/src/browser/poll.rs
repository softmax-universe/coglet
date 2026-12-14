//! Canonical Store custody spanning one remote nonblocking poll.
use super::browser_remote::{Lease, exact};
use super::*;
use coglet_proto::transport::BrowserPollKey;

pub(crate) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_browser_polls(
        request TEXT NOT NULL, kind TEXT NOT NULL, cursor TEXT NOT NULL, ordinal INTEGER NOT NULL,
        token TEXT NOT NULL UNIQUE, channel TEXT NOT NULL, lifetime TEXT NOT NULL,
        origin_link TEXT NOT NULL, executor_link TEXT NOT NULL,
        origin_surface TEXT NOT NULL, executor_surface TEXT NOT NULL,
        held INTEGER NOT NULL, finished INTEGER NOT NULL, until INTEGER NOT NULL DEFAULT 0, deadline INTEGER NOT NULL DEFAULT 0,
        PRIMARY KEY(request,kind,cursor));",
    )?;
    const LINK: &str = "ROW.link IN (p.origin_link,p.executor_link)";
    const SURFACE: &str = "ROW.surface IN (p.origin_surface,p.executor_surface)";
    for (table, scope) in [
        ("work_router_items", "ROW.request=p.request"),
        ("work_router_retirements", "ROW.request=p.request"),
        ("work_router_links", LINK),
        ("work_browser_heads", LINK),
        ("work_catalog_bindings", LINK),
        ("work_adapter_surfaces", SURFACE),
        ("work_adapter_epochs", SURFACE),
    ] {
        for (verb, rows) in [
            ("INSERT", &["NEW"][..]),
            ("DELETE", &["OLD"][..]),
            ("UPDATE", &["OLD", "NEW"][..]),
        ] {
            for row in rows {
                db.execute_batch(&format!(
                    "CREATE TRIGGER IF NOT EXISTS browser_poll_{table}_{verb}_{row} BEFORE {verb} ON {table}
                     WHEN EXISTS(SELECT 1 FROM work_browser_polls p WHERE held=1 AND p.until > CAST(strftime('%s','now') AS INTEGER) AND {})
                     BEGIN SELECT RAISE(ABORT,'browser poll unresolved'); END;",
                    scope.replace("ROW", row)
                ))?;
            }
        }
    }
    db.execute_batch(
        "CREATE TRIGGER IF NOT EXISTS browser_poll_scoped_memory_clock_UPDATE_OLD
        BEFORE UPDATE ON scoped_memory_clock
        WHEN OLD.high IS NOT NEW.high AND EXISTS(SELECT 1 FROM work_browser_polls WHERE held=1 AND until > CAST(strftime('%s','now') AS INTEGER))
        BEGIN SELECT RAISE(ABORT,'browser poll unresolved'); END;",
    )?;
    Ok(())
}

pub(in crate::work_router) fn require_ack_epoch(
    db: &Connection,
    request: &str,
    provider: bool,
    epoch: u64,
) -> Result<()> {
    let table = super::receipt::ack_table(if provider {
        WorkRole::Origin
    } else {
        WorkRole::Executor
    });
    let body: String = db
        .query_row(
            &format!("SELECT body FROM {table} WHERE request=?1"),
            [request],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Denied)?;
    if serde_json::from_str::<Value>(&body)?["grant_epoch"] != epoch {
        return Err(Error::Denied);
    }
    Ok(())
}

/// `live` is true only inside the current owner lifetime. A late receipt always
/// releases its hold (the revocation fence must not outlive the poll) but is
/// audit-only: it is recorded as failed progress, never as completion evidence.
pub(in crate::work_router) fn resolve(
    store: &mut Store,
    body: &Value,
    channel: &[u8; 32],
    live_now: impl FnOnce() -> Option<u64>,
) -> Result<Value> {
    exact(body, &["owner_lifetime", "clock", "poll", "progress"])?;
    let poll = BrowserPollKey::decode(&body["poll"]).ok_or(Error::Invalid)?;
    let progress = match body["progress"].as_str() {
        Some("pending") => 0,
        Some("complete") => 1,
        Some("failed") => 2,
        _ => return Err(Error::Invalid),
    };
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    // Success progress needs a live lease AND both originals still inside their
    // own deadline; a late receipt releases the hold as failed (audit-only).
    // The effective deadline stored by `begin` (originals, epochs) also bounds it.
    let began: i64 = tx
        .query_row(
            "SELECT deadline FROM work_browser_polls WHERE token=?1 AND held=1",
            [&digest(&json!([
                hex::encode(channel),
                body["owner_lifetime"],
                body["poll"]
            ]))?],
            |r| r.get(0),
        )
        .optional()?
        .unwrap_or(0);
    let in_time = match live_now() {
        Some(anchor) => {
            let now = anchor.max(num(body, "clock")?);
            u64::try_from(began).is_ok_and(|d| now < d)
                && [WorkRole::Origin, WorkRole::Executor]
                    .into_iter()
                    .all(|role| {
                        load_item(&tx, role, &poll.request)
                            .ok()
                            .flatten()
                            .is_some_and(|item| now < item.local_deadline)
                    })
        }
        None => false,
    };
    let progress = if in_time { progress } else { progress.max(2) };
    let token = digest(&json!([
        hex::encode(channel),
        body["owner_lifetime"],
        body["poll"]
    ]))?;
    if tx.execute(
        "UPDATE work_browser_polls SET held=0,finished=?2 WHERE token=?1 AND held=1",
        params![token, progress],
    )? != 1
    {
        return Err(Error::Denied);
    }
    Authority::resolve_browser_poll_in(&tx, &token)?;
    tx.commit()?;
    Ok(json!({"resolved":poll}))
}

#[allow(clippy::too_many_arguments)]
pub(in crate::work_router) fn begin(
    store: &mut Store,
    body: &Value,
    lease: &Lease,
    witnesses: [&Witness; 2],
    surfaces: [&str; 2],
    clock: impl Fn() -> WorkClock,
    skew: u64,
    ready: &dyn browser::Readiness,
) -> Result<Value> {
    exact(body, &["owner_lifetime", "clock", "poll", "digest"])?;
    let poll = BrowserPollKey::decode(&body["poll"]).ok_or(Error::Invalid)?;
    let request = &poll.request;
    let provider = poll.kind == "provider";
    require_ack_epoch(
        &store.db,
        request,
        provider,
        lease.epoch[if provider { 0 } else { 1 }],
    )?;
    let [owner, executor] = witnesses;
    let original = store
        .work_adapter_action(&owner.target, request)?
        .filter(|a| a.accepted)
        .ok_or(Error::Denied)?;
    let original = &original.envelope["act"]["action"]["args"];
    let request_digest = digest(original)?;
    if body["digest"] != request_digest {
        return Err(Error::Denied);
    }
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
    let clock = clock();
    clock.logical_us.ok_or(Error::DeadlineExceeded)?;
    // Everything since the RPC-entry sample (ACK and original lookups, writer
    // wait) is re-projected from the lease anchor; refuse past the lease itself.
    let now = lease
        .anchor
        .1
        .checked_add(u64::try_from(lease.anchor.0.elapsed().as_micros()).map_err(|_| Error::Full)?)
        .ok_or(Error::Full)?
        .checked_add(skew)
        .ok_or(Error::Full)?;
    if std::time::Instant::now() >= lease.until {
        return Err(Error::Unavailable);
    }
    let (o, e, deadlines) = if provider {
        browser::provider_preflight(
            &tx,
            owner,
            original,
            owner.delegation_generation,
            executor.delegation_generation,
            ready,
            (clock.unix_s, now, now),
        )?
    } else {
        let (origin_item, origin_link) = guard_item(&tx, WorkRole::Origin, request)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        browser::dispatch_preflight(&item, &link, original)?;
        if origin_item.cancel
            || origin_item.terminal.is_some()
            || origin_item.digest != request_digest
        {
            return Err(Error::Denied);
        }
        browser::check_work_readiness(&tx, WorkRole::Origin, request, ready, &clock)?;
        browser::check_work_readiness(&tx, WorkRole::Executor, request, ready, &clock)?;
        (
            origin_link,
            link,
            (origin_item.local_deadline, item.local_deadline),
        )
    };
    let (pair_origin, pair_executor) = browser_local::pair(&tx, &o)?.ok_or(Error::Denied)?;
    if pair_origin != o || pair_executor != e {
        return Err(Error::Denied);
    }
    let unix = crate::memory_boundary::clock(&tx, clock.unix_s)?;
    // Both witnesses (including the local pair) and any catalog registrar
    // must remain current through the physical poll.
    let mut expires = u64::MAX;
    for (link, witness) in [(&o, owner), (&e, executor)] {
        expires = expires
            .min(check_witness_window(&tx, &link.witness, Some(witness), Some(unix))?.expires_at())
            .min(catalog::check_authority(&tx, link, Some(unix))?);
    }
    let mut deadline = deadlines.0.min(deadlines.1);
    for (i, role) in [WorkRole::Origin, WorkRole::Executor]
        .into_iter()
        .enumerate()
    {
        deadline = deadline.min(adapter::check_event_epoch(
            &tx,
            surfaces[i],
            role,
            &witnesses[i].target,
            lease.epoch[i],
            witnesses[i],
            now,
        )?);
    }
    if now >= deadline {
        return Err(Error::DeadlineExceeded);
    }
    // A dead receiver cannot resolve; bound the revocation fence in wall time.
    let hold_until = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(i64::MAX, |d| {
            d.as_secs() as i64 + coglet_proto::authority::BROWSER_POLL_HOLD_SECS
        });
    let channel = hex::encode(lease.channel_binding);
    let token = digest(&json!([channel, lease.id, body["poll"]]))?;
    if tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM work_browser_polls
        WHERE request=?1 AND (channel!=?2 OR lifetime!=?3))",
        params![request, channel, lease.id],
        |r| r.get::<_, bool>(0),
    )? {
        return Err(Error::Denied);
    }
    let old: Option<(u32, bool, bool)> = tx
        .query_row(
            "SELECT ordinal,held,finished FROM work_browser_polls
         WHERE request=?1 AND kind=?2 AND cursor=?3 AND channel=?4 AND lifetime=?5",
            params![request, poll.kind, poll.cursor, channel, lease.id],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        )
        .optional()?;
    match old {
        Some((n, false, false)) if n + 1 == poll.ordinal => {
            tx.execute(
                "UPDATE work_browser_polls SET ordinal=?4,token=?5,held=1,until=?6,deadline=?7
                WHERE request=?1 AND kind=?2 AND cursor=?3",
                params![
                    request,
                    poll.kind,
                    poll.cursor,
                    poll.ordinal,
                    token,
                    hold_until,
                    i64::try_from(deadline).unwrap_or(i64::MAX)
                ],
            )?;
        }
        None if poll.ordinal == 1 => {
            let (count, unfinished): (u32, u32) = tx.query_row(
                "SELECT COUNT(*),COUNT(CASE WHEN finished!=1 THEN 1 END)
                 FROM work_browser_polls WHERE request=?1 AND kind=?2",
                params![request, poll.kind],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if count >= if provider { 1 } else { 2 } || unfinished != 0 {
                return Err(Error::Denied);
            }
            tx.execute(
                "INSERT INTO work_browser_polls VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,0,?12,?13)",
                params![
                    request,
                    poll.kind,
                    poll.cursor,
                    poll.ordinal,
                    token,
                    channel,
                    lease.id,
                    o.id()?,
                    e.id()?,
                    surfaces[0],
                    surfaces[1],
                    hold_until,
                    i64::try_from(deadline).unwrap_or(i64::MAX)
                ],
            )?;
        }
        _ => return Err(Error::Denied),
    }
    Authority::retain_browser_poll_in(&tx, &token, owner.hub, [&owner.target, &executor.target])?;
    tx.commit()?;
    Ok(json!({"poll":poll,"unix":unix,"expires":expires,"clock":now,"deadline":deadline}))
}
