//! Canonical Store custody spanning one remote nonblocking poll.
use super::browser_remote::{Lease, exact};
use super::*;
use coglet_proto::transport::BrowserPollKey;

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS work_browser_polls(
        request TEXT NOT NULL, kind TEXT NOT NULL, cursor TEXT NOT NULL, ordinal INTEGER NOT NULL,
        token TEXT NOT NULL UNIQUE, channel TEXT NOT NULL, lifetime TEXT NOT NULL,
        origin_link TEXT NOT NULL, executor_link TEXT NOT NULL,
        origin_surface TEXT NOT NULL, executor_surface TEXT NOT NULL,
        held INTEGER NOT NULL, finished INTEGER NOT NULL,
        PRIMARY KEY(request,kind,cursor));",
    )?;
    for (table, scope) in [
        ("scoped_memory_clock", "ROW.id=1"),
        ("work_router_items", "ROW.request=p.request"),
        ("work_router_retirements", "ROW.request=p.request"),
        (
            "work_router_links",
            "ROW.link IN (p.origin_link,p.executor_link)",
        ),
        (
            "work_browser_heads",
            "ROW.link IN (p.origin_link,p.executor_link)",
        ),
        (
            "work_catalog_bindings",
            "ROW.link IN (p.origin_link,p.executor_link)",
        ),
        (
            "work_adapter_surfaces",
            "ROW.surface IN (p.origin_surface,p.executor_surface)",
        ),
        (
            "work_adapter_epochs",
            "ROW.surface IN (p.origin_surface,p.executor_surface)",
        ),
    ] {
        for (verb, rows) in [
            ("INSERT", &["NEW"][..]),
            ("DELETE", &["OLD"][..]),
            ("UPDATE", &["OLD", "NEW"][..]),
        ] {
            for row in rows {
                let unchanged = if table == "scoped_memory_clock" && verb == "UPDATE" {
                    " AND (OLD.id IS NOT NEW.id OR OLD.high IS NOT NEW.high)"
                } else {
                    ""
                };
                db.execute_batch(&format!(
                    "CREATE TRIGGER IF NOT EXISTS browser_poll_{table}_{verb}_{row} BEFORE {verb} ON {table}
                     WHEN EXISTS(SELECT 1 FROM work_browser_polls p WHERE held=1 AND {}){unchanged}
                     BEGIN SELECT RAISE(ABORT,'browser poll unresolved'); END;",
                    scope.replace("ROW", row)
                ))?;
            }
        }
    }
    Ok(())
}

pub(super) fn require_ack_epoch(
    db: &Connection,
    request: &str,
    provider: bool,
    epoch: u64,
) -> Result<()> {
    let table = if provider {
        "work_browser_report_acks"
    } else {
        "work_browser_assignment_acks"
    };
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

pub(super) fn resolve(store: &mut Store, body: &Value, channel: &[u8; 32]) -> Result<Value> {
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
pub(super) fn begin(
    store: &mut Store,
    body: &Value,
    lease: &Lease,
    witnesses: [&Witness; 2],
    surfaces: [&str; 2],
    clock: WorkClock,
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
    let now = clock.logical_us.ok_or(Error::DeadlineExceeded)?;
    let tx = store
        .db
        .transaction_with_behavior(TransactionBehavior::Immediate)?;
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
    let unix = crate::memory_boundary::clock(&tx, clock.unix_s)?;
    let expires = check_witness_window(&tx, &o.witness, Some(owner), Some(unix))?
        .expires_at()
        .min(check_witness_window(&tx, &e.witness, Some(executor), Some(unix))?.expires_at());
    check_link_witness(&tx, &o, Some(owner), Some(unix))?;
    check_link_witness(&tx, &e, Some(executor), Some(unix))?;
    let deadline = deadlines
        .0
        .min(deadlines.1)
        .min(lease.anchor.1.saturating_add(30_000_000));
    if now >= deadline {
        return Err(Error::DeadlineExceeded);
    }
    for (i, role) in [WorkRole::Origin, WorkRole::Executor]
        .into_iter()
        .enumerate()
    {
        adapter::check_event_epoch(
            &tx,
            surfaces[i],
            role,
            &witnesses[i].target,
            lease.epoch[i],
            witnesses[i],
            now,
        )?;
    }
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
                "UPDATE work_browser_polls SET ordinal=?4,token=?5,held=1
                WHERE request=?1 AND kind=?2 AND cursor=?3",
                params![request, poll.kind, poll.cursor, poll.ordinal, token],
            )?;
        }
        None if poll.ordinal == 1 => {
            let (count, unfinished): (u32, u32) = tx.query_row(
                "SELECT COUNT(*),COUNT(CASE WHEN finished=0 THEN 1 END)
                 FROM work_browser_polls WHERE request=?1 AND kind=?2",
                params![request, poll.kind],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )?;
            if count >= if provider { 1 } else { 2 } || unfinished != 0 {
                return Err(Error::Denied);
            }
            tx.execute(
                "INSERT INTO work_browser_polls VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,?11,1,0)",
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
                    surfaces[1]
                ],
            )?;
        }
        _ => return Err(Error::Denied),
    }
    Authority::retain_browser_poll_in(&tx, &token, owner.hub, [&owner.target, &executor.target])?;
    tx.commit()?;
    Ok(json!({"poll":poll,"unix":unix,"expires":expires,"clock":now,"deadline":deadline}))
}
