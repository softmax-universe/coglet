//! Caller-owned transaction cores shared with adapter custody.
use super::*;

// Transaction-aware cores. Each runs inside a caller-owned Immediate
// transaction and NEVER commits; the returned flag says whether the legacy
// public wrapper committed (false: the historical read-only/no-op return
// dropped the transaction). The durable adapter ledger composes them with its
// own rows in ONE transaction.
pub(super) fn admit_request_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    request: &Value,
    now: &WorkClock,
) -> Result<(WorkReceipt, bool)> {
    // Bounded common tuple only; exact link selects the immutable schema.
    catalog::validate_tuple(request)?;
    let id = field(request, "request")?.to_owned();
    let (owner, executor) = (field(request, "owner")?, field(request, "executor")?);
    let deadline = num(request, "deadline")?;
    let pin = WitnessPin::of(w);
    let mut links = tx.prepare(
        "SELECT link FROM work_router_links WHERE role='origin' AND origin=?1 AND owner=?2 AND executor=?3 AND witness_digest=?4 AND active=1",
    )?;
    let ids = links
        .query_map(params![w.target, owner, executor, pin.digest()?], |r| {
            r.get::<_, String>(0)
        })?
        .collect::<std::result::Result<Vec<_>, _>>()?;
    let link_id = match ids.as_slice() {
        [id] => id.clone(),
        _ => return Err(Error::Denied),
    };
    let link = load_link(tx, &link_id)?;
    browser::validate(tx, &link_id, "intent.request", request)?;
    check_link_witness(tx, &link, Some(w), now.unix_s)?;
    let d = digest(request)?;
    if let Some(old) = load_item(tx, WorkRole::Origin, &id)? {
        if old.digest != d || old.link != link_id {
            return Err(Error::Conflict(0));
        }
        return Ok((
            WorkReceipt {
                request: id,
                state: old.state,
                digest: d,
                witness_digest: old.witness_digest,
            },
            false,
        ));
    }
    if now.logical_us.ok_or(Error::DeadlineExceeded)? >= deadline {
        return Err(Error::DeadlineExceeded);
    }
    let (total, live) = counts(tx, WorkRole::Origin)?;
    if total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS {
        return Err(Error::Full);
    }
    let wd = link.witness.digest()?;
    browser::retain(tx, WorkRole::Origin, &link_id, request)?;
    tx.execute(
        "INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline)
         VALUES('origin',?1,?2,?3,?4,'admitted',?5,?6,?6)",
        params![id, link_id, d, serde_json::to_string(request)?, wd, deadline.to_string()],
    )?;
    audit(
        tx,
        json!({"method":"work_router.admit","role":"origin","request":id,"owner":owner,
               "executor":executor,"witness":wd,"outcome":"retained"}),
    )?;
    Ok((
        WorkReceipt {
            request: id,
            state: "admitted".into(),
            digest: d,
            witness_digest: wd,
        },
        true,
    ))
}

pub(super) fn report_payload(item: &Item) -> Result<Value> {
    if item.cancel {
        cancelled_report(&skeleton(item)?, "cancelled before publication")
    } else {
        item.terminal.clone().ok_or(Error::Denied)
    }
}
pub(super) fn cancel_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    cancel: &Value,
    now: &WorkClock,
) -> Result<(String, bool)> {
    intent_contract::validate_payload("intent.cancel", cancel)?;
    let id = field(cancel, "request")?.to_owned();
    let (item, link) = guard_item(tx, WorkRole::Origin, &id)?;
    check_link_witness(tx, &link, Some(w), now.unix_s)?;
    let req = skeleton(&item)?;
    if tuple(&req)? != *cancel {
        return Err(Error::Denied);
    }
    let local_not_entered = browser_local::cancel_executor_in(tx, &link, &id, cancel)?;
    if !item.live() {
        if !item.cancel {
            // Preserve terminal evidence, but fence any report not yet exposed.
            tx.execute(
                "UPDATE work_router_items SET cancel=1 WHERE role='origin' AND request=?1",
                [&id],
            )?;
            audit(
                tx,
                json!({"method":"work_router.cancel","request":id,"outcome":"terminal_publication_fenced"}),
            )?;
            return Ok((item.state, true));
        }
        return Ok((item.state, false));
    }
    tx.execute(
        "UPDATE work_router_items SET cancel=1 WHERE role='origin' AND request=?1",
        [&id],
    )?;
    let state = if item.attempted && !local_not_entered {
        audit(
            tx,
            json!({"method":"work_router.cancel","request":id,"outcome":"fence_retained_effect_unknown"}),
        )?;
        "cancelling"
    } else {
        let rep = cancelled_report(&req, "cancelled before dispatch")?;
        set_terminal(tx, WorkRole::Origin, &id, &rep, false)?;
        "terminal"
    };
    Ok((state.into(), true))
}

pub(super) fn complete_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    report: &Value,
    now: &WorkClock,
) -> Result<(String, bool)> {
    complete_browser_tx(tx, w, report, now, None)
}
pub(super) fn complete_browser_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    report: &Value,
    now: &WorkClock,
    readiness: Option<&coglet_runtime::browser_work::BrowserExecutionReadiness>,
) -> Result<(String, bool)> {
    if work_admission::retained(tx, field(report, "request")?)?.is_some() {
        return Err(Error::Unavailable);
    }
    complete_retained_tx(tx, w, report, now, readiness)
}
pub(super) fn complete_retained_tx(
    tx: &Transaction<'_>,
    w: &Witness,
    report: &Value,
    now: &WorkClock,
    readiness: Option<&coglet_runtime::browser_work::BrowserExecutionReadiness>,
) -> Result<(String, bool)> {
    intent_contract::validate_payload("intent.complete", report)?;
    let id = field(report, "request")?.to_owned();
    let status = field(report, "status")?.to_owned();
    let (item, link) = guard_item(tx, WorkRole::Executor, &id)?;
    check_link_witness(tx, &link, Some(w), now.unix_s)?;
    if item.cancel && status == "succeeded" && catalog::contains(tx, &item.link)? {
        return Err(Error::Denied);
    }
    // A crash can happen after durable completion but before the ordinary
    // adapter outcome reaches its runtime. Reconcile only the identical
    // original terminal under the SAME current authenticated Witness; this
    // lookup neither executes again nor renews a publication deadline.
    if let Some(terminal) = &item.terminal {
        if terminal == report {
            // retain the successful current-clock observation
            return Ok(("terminal".into(), true));
        }
        return Err(Error::Conflict(0));
    }
    if browser::guard(tx, WorkRole::Executor, &id)? {
        browser::check_work_readiness(
            tx,
            WorkRole::Executor,
            &id,
            readiness.ok_or(Error::Unavailable)?,
            now,
        )?;
        if status == "succeeded" {
            browser::check_joined(tx, WorkRole::Executor, &id, report)?;
        }
    }
    if item.state != "assigned" || tuple(&skeleton(&item)?)? != tuple(report)? {
        return Err(Error::Denied);
    }
    if now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline {
        return Err(Error::DeadlineExceeded);
    }
    if !is_terminal_status(&status) {
        audit(
            tx,
            json!({"method":"work_router.progress","request":id,"outcome":"observed"}),
        )?;
        return Ok(("working".into(), true));
    }
    set_terminal(tx, WorkRole::Executor, &id, report, false)?;
    Ok(("terminal".into(), true))
}
