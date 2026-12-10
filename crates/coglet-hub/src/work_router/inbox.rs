//! Authorized inbox staging, application, and crash recovery.
use super::*;

impl Store {
    /// Crash/lost-reply recovery. Applies peering items that were dequeued but not
    /// yet applied, demotes in-flight `attempted` to `unknown`, and lists messages
    /// to re-drive (identical retained bytes, current authority re-checked).
    pub fn work_router_recover(&mut self) -> Result<Vec<Pending>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE work_router_msgs SET state='unknown' WHERE state='attempted'",
            [],
        )?;
        let gone: Vec<(i64, String)> = {
            let mut q = tx.prepare(
                "SELECT inbox_id,item FROM work_router_staged s WHERE NOT EXISTS(SELECT 1 FROM peering_inbox i WHERE i.id=s.inbox_id) ORDER BY inbox_id",
            )?;
            q.query_map([], |r| Ok((r.get(0)?, r.get(1)?)))?
                .collect::<std::result::Result<_, _>>()?
        };
        for (id, body) in gone {
            let item: StagedItem = serde_json::from_str(&body)?;
            apply_staged(&tx, id, &item)?;
        }
        let out = {
            let mut q = tx.prepare(
                "SELECT m.request,m.corr,m.kind,m.state FROM work_router_msgs m JOIN work_router_items i ON i.role=m.role AND i.request=m.request
                 WHERE m.state IN ('prepared','unknown') AND NOT (m.role='executor' AND m.kind='report' AND EXISTS(SELECT 1 FROM work_report_fences f WHERE f.request=m.request)) ORDER BY m.rowid",
            )?;
            q.query_map([], |r| {
                Ok(Pending {
                    request: r.get(0)?,
                    corr: r.get(1)?,
                    kind: r.get(2)?,
                    state: r.get(3)?,
                })
            })?
            .collect::<std::result::Result<Vec<_>, _>>()?
        };
        tx.commit()?;
        Ok(out)
    }

    // ------------------------------------------------- inbox (both roles)
    /// Consume ONE head `intent.*` peering inbox item. Content is first staged
    /// INERT keyed by inbox ID; only after `peering_dequeue_authorized` (current
    /// link, route, origin binding, 4-layer intersection, private gate, kill)
    /// succeeds is it applied. A crash between dequeue and apply is repaired by
    /// `work_router_recover` (staged row whose inbox row is gone). Items refused
    /// by WorkRouter pins are consumed (audit-only) so they cannot block the head.
    pub fn work_router_ingest_inbox(&mut self, authority_current: bool) -> Result<Ingested> {
        let Some((id, staged)) = self.peek_head()? else {
            return Ok(Ingested::Nothing);
        };
        if !staged.capability.starts_with("intent.") {
            return Ok(Ingested::Nothing);
        }
        {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            if staged.capability == CAP_REQUEST {
                // Capacity is checked BEFORE dequeue so a full router leaves the
                // admitted item in the peering inbox instead of dropping it.
                let (total, live) = counts(&tx, WorkRole::Executor)?;
                let known = load_item(&tx, WorkRole::Executor, field(&staged.payload, "request")?)?
                    .is_some();
                if !known && (total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS) {
                    return Err(Error::Full);
                }
            }
            tx.execute(
                "INSERT OR IGNORE INTO work_router_staged(inbox_id,item) VALUES(?1,?2)",
                params![id, serde_json::to_string(&staged)?],
            )?;
            tx.commit()?;
        }
        let taken = self
            .peering_dequeue_authorized(authority_current)?
            .ok_or(Error::Denied)?;
        if taken.id != id {
            return Err(Error::Conflict(0));
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let out = apply_staged(&tx, id, &staged)?;
        tx.commit()?;
        Ok(out)
    }
    /// Read-only head of the peering inbox (never mutates peering custody).
    fn peek_head(&self) -> Result<Option<(i64, StagedItem)>> {
        self.db
            .query_row(
                "SELECT id,sender,origin,target,actor,ticket,capability,household,receiver,payload_json,correlation_id
                 FROM peering_inbox ORDER BY id ASC LIMIT 1",
                [],
                |r| {
                    Ok((
                        r.get::<_, i64>(0)?,
                        r.get::<_, String>(1)?,
                        r.get::<_, String>(2)?,
                        r.get::<_, String>(3)?,
                        r.get::<_, String>(4)?,
                        r.get::<_, String>(5)?,
                        r.get::<_, String>(6)?,
                        r.get::<_, String>(7)?,
                        r.get::<_, String>(8)?,
                        r.get::<_, String>(9)?,
                        r.get::<_, String>(10)?,
                    ))
                },
            )
            .optional()?
            .map(|(id, sender, origin, target, actor, ticket, capability, household, receiver, payload, correlation)| {
                Ok((
                    id,
                    StagedItem {
                        sender,
                        origin,
                        target,
                        actor,
                        ticket: (!ticket.is_empty()).then_some(ticket),
                        capability,
                        household,
                        receiver,
                        payload: serde_json::from_str(&payload)?,
                        correlation: Some(correlation),
                    },
                ))
            })
            .transpose()
    }
}

/// Inert copy of a peering inbox item awaiting authorized dequeue.
#[derive(Clone, Debug, Serialize, Deserialize)]
struct StagedItem {
    // Old inert staged rows remain decodable but cannot acquire native calibration.
    #[serde(default)]
    correlation: Option<String>,
    sender: String,
    origin: String,
    target: String,
    actor: String,
    ticket: Option<String>,
    capability: String,
    household: String,
    receiver: String,
    payload: Value,
}
/// Apply a dequeued (peering-authorized) item. Idempotent; consumes poison.
fn apply_staged(tx: &Transaction<'_>, inbox_id: i64, s: &StagedItem) -> Result<Ingested> {
    let out = match apply_inner(tx, s) {
        Ok(o) => o,
        Err(Error::Storage(e)) => return Err(Error::Storage(e)),
        // Audit persistence can refuse without a SQLite exception (for
        // example a suppressed insert). Do not reinterpret a local durability
        // failure as malformed remote input and commit partial custody.
        Err(Error::Unavailable) => return Err(Error::Unavailable),
        Err(_) => {
            audit(
                tx,
                json!({"method":"work_router.ingest","capability":s.capability,"outcome":"rejected"}),
            )?;
            Ingested::Rejected
        }
    };
    tx.execute(
        "DELETE FROM work_router_staged WHERE inbox_id=?1",
        [inbox_id],
    )?;
    Ok(out)
}
fn apply_inner(tx: &Transaction<'_>, s: &StagedItem) -> Result<Ingested> {
    let role = match s.capability.as_str() {
        CAP_REQUEST | CAP_CANCEL => WorkRole::Executor,
        CAP_REPORT => WorkRole::Origin,
        _ => return Err(Error::Denied),
    };
    // Exact link validation follows bounded common tuple extraction.
    catalog::validate_tuple(&s.payload)?;
    let request = field(&s.payload, "request")?.to_owned();
    let (owner, executor) = (field(&s.payload, "owner")?, field(&s.payload, "executor")?);
    // Exact link by every identity the wire asserted (peering already verified
    // transport identity, route, actor binding and authority at admission/dequeue).
    let mut q = tx.prepare(
        "SELECT link FROM work_router_links WHERE role=?1 AND household=?5 AND local_router=?6 AND remote_router=?2 AND owner=?3 AND executor=?4 AND active=1",
    )?;
    let ids: Vec<String> = q
        .query_map(
            params![
                role.as_str(),
                s.sender,
                owner,
                executor,
                s.household,
                s.receiver
            ],
            |r| r.get(0),
        )?
        .collect::<std::result::Result<_, _>>()?;
    let mut matched = None;
    for id in ids {
        let l = load_link(tx, &id)?;
        let (o, t) = if s.capability == CAP_REPORT {
            (&l.executor, &l.origin)
        } else {
            (&l.origin, &l.executor)
        };
        if *o == s.origin && *t == s.target && l.recv_actor == s.actor && l.recv_ticket == s.ticket
        {
            if matched.is_some() {
                return Err(Error::Denied);
            }
            matched = Some((id, l));
        }
    }
    let (link_id, link) = matched.ok_or(Error::Denied)?;
    if retirement::contains(tx, role, &request)? {
        audit(
            tx,
            json!({"method":"work_router.retired.ingest","request":request,
            "capability":s.capability,"payload_digest":digest(&s.payload)?,"outcome":"audit_only"}),
        )?;
        return Ok(Ingested::Rejected);
    }
    if browser_local::pair(tx, &link)?.is_some() {
        return Err(Error::Denied);
    }
    browser::validate(tx, &link_id, &s.capability, &s.payload).map_err(|e| {
        // Remote missing installation is a bounded semantic refusal, not a local
        // receipt-write failure which would retain a poison inbox head forever.
        if matches!(e, Error::Unavailable) {
            Error::Denied
        } else {
            e
        }
    })?;
    let wd = link.witness.digest()?;
    match s.capability.as_str() {
        CAP_REQUEST => {
            let d = digest(&s.payload)?;
            if let Some(old) = load_item(tx, role, &request)? {
                return if old.digest == d && old.link == link_id {
                    request_correlation::retain_executor(
                        tx,
                        &request,
                        s.correlation.as_deref(),
                        true,
                    )?;
                    Ok(Ingested::Request(request))
                } else {
                    Err(Error::Conflict(0))
                };
            }
            let (total, live) = counts(tx, role)?;
            if total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS {
                return Err(Error::Full);
            }
            let deadline = num(&s.payload, "deadline")?;
            let local = deadline
                .checked_add_signed(link.clock_offset)
                .filter(|d| *d > 0)
                .ok_or(Error::DeadlineExceeded)?;
            browser::retain(tx, role, &link_id, &s.payload)?;
            request_correlation::retain_executor(tx, &request, s.correlation.as_deref(), false)?;
            if tx.execute(
                "INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline)
                 VALUES('executor',?1,?2,?3,?4,'claimed',?5,?6,?7)",
                params![request, link_id, d, serde_json::to_string(&s.payload)?, wd, deadline.to_string(), local.to_string()],
            )? != 1 {
                return Err(Error::Unavailable);
            }
            audit(
                tx,
                json!({"method":"work_router.admit","role":"executor","request":request,"owner":owner,"executor":executor,"outcome":"retained"}),
            )?;
            Ok(Ingested::Request(request))
        }
        CAP_CANCEL => {
            let item = load_item(tx, role, &request)?.ok_or(Error::Denied)?;
            if item.link != link_id || tuple(&skeleton(&item)?)? != s.payload {
                return Err(Error::Denied);
            }
            if !item.cancel {
                if item.terminal.is_some() {
                    tx.execute(
                        "INSERT INTO work_report_fences(request) VALUES(?1)",
                        [&request],
                    )?;
                }
                tx.execute(
                    "UPDATE work_router_items SET cancel=1 WHERE role='executor' AND request=?1",
                    [&request],
                )?;
                if item.state == "claimed" {
                    let rep = cancelled_report(&skeleton(&item)?, "cancelled before execution")?;
                    set_terminal(tx, role, &request, &rep, false)?;
                }
            }
            Ok(Ingested::Cancel(request))
        }
        _ => {
            let item = load_item(tx, role, &request)?.ok_or(Error::Denied)?;
            if item.link != link_id || tuple(&skeleton(&item)?)? != tuple(&s.payload)? {
                return Err(Error::Denied);
            }
            let status = field(&s.payload, "status")?;
            if browser::guard(tx, role, &request)? && status == "succeeded" {
                // A peer summary alone is never evidence. Only an opaque local
                // runtime receipt import can establish this immutable join.
                browser::check_joined(tx, role, &request, &s.payload)?;
            }
            let terminal = is_terminal_status(status);
            if terminal && item.terminal.is_none() {
                set_terminal(tx, role, &request, &s.payload, true)?;
            } else {
                // Progress, duplicate or late receipt: audit only, never completes.
                audit(
                    tx,
                    json!({"method":"work_router.report.ingest","request":request,"status":status,"outcome":"audit_only"}),
                )?;
            }
            Ok(Ingested::Report { request, terminal })
        }
    }
}
