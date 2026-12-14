//! Finite same-Store browser WorkRouter composition. No peering identity is
//! invented, no ingress-authority booleans are accepted and no guest is invoked.
//! The ordinary adapter ledgers remain the only request/completion producers.
//! Installation pins confer neither per-request private consent nor disclosure.
use super::*;
use coglet_runtime::browser_work::{
    BrowserBinding, BrowserExecutionReadiness, BrowserRegistration,
};

pub(in crate::work_router) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_browser_local_pairs(
        origin TEXT PRIMARY KEY NOT NULL,executor TEXT UNIQUE NOT NULL);
        CREATE TRIGGER IF NOT EXISTS work_browser_local_pairs_i BEFORE INSERT ON work_browser_local_pairs
        WHEN EXISTS(SELECT 1 FROM work_browser_local_pairs WHERE origin=NEW.origin OR executor=NEW.executor)
        BEGIN SELECT RAISE(ABORT,'local browser pair replacement'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_local_pairs_u BEFORE UPDATE ON work_browser_local_pairs
        BEGIN SELECT RAISE(ABORT,'local browser pair is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_local_pairs_d BEFORE DELETE ON work_browser_local_pairs
        BEGIN SELECT RAISE(ABORT,'local browser pair is permanent'); END;")?;
    Ok(())
}

/// Equal router IDs alone do not select the local trust model. Only the explicit
/// permanent pair can do so, and ordinary remote pinning still rejects self links.
pub(in crate::work_router) fn pair(
    tx: &Transaction<'_>,
    link: &WorkLink,
) -> Result<Option<(WorkLink, WorkLink)>> {
    let id = link.id()?;
    let row: Option<(String, String)> = tx
        .query_row(
            "SELECT origin,executor FROM work_browser_local_pairs WHERE origin=?1 OR executor=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    let Some((o, e)) = row else {
        if link.local_router == link.remote_router {
            return Err(Error::Denied);
        }
        return Ok(None);
    };
    let origin = load_link(tx, &o)?;
    let executor = load_link(tx, &e)?;
    if origin.role != WorkRole::Origin
        || executor.role != WorkRole::Executor
        || origin.local_router != origin.remote_router
        || executor.local_router != origin.local_router
        || executor.remote_router != origin.local_router
        || origin.household != executor.household
        || origin.origin != executor.origin
        || origin.owner != origin.origin
        || origin.owner != executor.owner
        || origin.executor != executor.executor
        || origin.owner == origin.executor
        || origin.private.is_some()
        || executor.private.is_some()
        || origin.clock_offset != 0
        || executor.clock_offset != 0
        || origin.witness.hub != executor.witness.hub
        || origin.witness.device != executor.witness.device
        || browser::local_binding(tx, &o)? != browser::local_binding(tx, &e)?
    {
        return Err(Error::Denied);
    }
    Ok(Some((origin, executor)))
}

/// Check only the selected pair inside the existing writer. Never acquire
/// another Authority connection or treat all links sharing a Witness as one scope.
pub(in crate::work_router) fn check_link_authority(
    tx: &Transaction<'_>,
    link: &WorkLink,
    unix: Option<u64>,
) -> Result<()> {
    let Some((o, e)) = pair(tx, link)? else {
        return Ok(());
    };
    for p in [&o.witness, &e.witness] {
        check_witness(tx, p, None, unix)?;
    }
    Ok(())
}

fn insert_link(tx: &Transaction<'_>, link: &WorkLink) -> Result<()> {
    let id = link.id()?;
    let body = serde_json::to_string(link)?;
    let old: Option<(String, i64)> = tx
        .query_row(
            "SELECT body,active FROM work_router_links WHERE link=?1",
            [&id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    if let Some((previous, active)) = old {
        return if previous == body && active == 1 {
            Ok(())
        } else {
            Err(Error::Denied)
        };
    }
    if tx.execute(
        "INSERT INTO work_router_links VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1)",
        params![
            id,
            link.role.as_str(),
            link.household,
            link.local_router,
            link.remote_router,
            link.origin,
            link.owner,
            link.executor,
            body,
            link.witness.digest()?
        ],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    Ok(())
}

fn original_action(
    tx: &Transaction<'_>,
    coglet: &str,
    request: &str,
    cap: &str,
    payload: &Value,
) -> Result<String> {
    let mut q = tx.prepare(
        "SELECT correlation,envelope FROM work_adapter_actions
        WHERE coglet=?1 AND request=?2 AND capability=?3 AND accepted=1",
    )?;
    let rows: Vec<(String, String)> = q
        .query_map(params![coglet, request, cap], |r| {
            Ok((r.get(0)?, r.get(1)?))
        })?
        .collect::<std::result::Result<_, _>>()?;
    for (correlation, body) in rows {
        let v: Value = serde_json::from_str(&body)?;
        if v["act"]["action"]["args"] == *payload {
            return Ok(correlation);
        }
    }
    Err(Error::Denied)
}

impl Store {
    /// Explicit trusted-local startup for two existing independently signed
    /// runtimes on ONE actual hub/device. The opaque registration comes from
    /// DeviceHandler. No key, registration, grant, enrollment or consent is made.
    /// Both WorkLinks and registration pins commit atomically, or none do.
    pub fn work_browser_pin_local_pair(
        &mut self,
        household: &str,
        origin: &Witness,
        executor: &Witness,
        registration: &BrowserRegistration,
        now: &WorkClock,
    ) -> Result<(WorkLink, WorkLink)> {
        self.work_browser_pin_device_pair(
            household,
            origin,
            executor,
            registration.binding(),
            &browser::registration_value(registration),
            || Ok(*now),
        )
    }

    pub(in crate::work_router) fn work_browser_pin_device_pair(
        &mut self,
        household: &str,
        origin: &Witness,
        executor: &Witness,
        binding: &BrowserBinding,
        registration: &Value,
        clock: impl Fn() -> Result<WorkClock>,
    ) -> Result<(WorkLink, WorkLink)> {
        if !valid_common("correlation-id", household)
            || !valid_common("coglet-id", &origin.target)
            || !valid_common("coglet-id", &executor.target)
            || origin.target == executor.target
            || origin.hub != executor.hub
            || origin.device != executor.device
            || registration["router"] != executor.hub.to_string()
            || registration["device"] != executor.device.to_string()
            || binding.browser_executor != executor.target
        {
            return Err(Error::Denied);
        }
        let make = |role, w: &Witness| WorkLink {
            role,
            household: household.into(),
            local_router: format!("hub:{}", w.hub),
            remote_router: format!("hub:{}", w.hub),
            origin: origin.target.clone(),
            owner: origin.target.clone(),
            executor: executor.target.clone(),
            send_actor: w.hub.to_string(),
            send_ticket: w.scope.ticket.clone(),
            recv_actor: w.hub.to_string(),
            recv_ticket: w.scope.ticket.clone(),
            private: None,
            clock_offset: 0,
            witness: WitnessPin::of(w),
        };
        let (o, e) = (
            make(WorkRole::Origin, origin),
            make(WorkRole::Executor, executor),
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = &clock()?;
        check_witness(&tx, &o.witness, Some(origin), now.unix_s)?;
        check_witness(&tx, &e.witness, Some(executor), now.unix_s)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT executor FROM work_browser_local_pairs WHERE origin=?1",
                [o.id()?],
                |r| r.get(0),
            )
            .optional()?;
        // Validate the old coherent pair before staging either replacement.
        if old.is_some() {
            check_link_authority(&tx, &o, now.unix_s)?;
        }
        if old
            .as_ref()
            .is_some_and(|id| *id != e.id().unwrap_or_default())
        {
            return Err(Error::Denied);
        }
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM work_browser_local_pairs", [], |r| {
            r.get(0)
        })?;
        if old.is_none() && n >= 128 {
            return Err(Error::Full);
        }
        insert_link(&tx, &o)?;
        insert_link(&tx, &e)?;
        Self::work_browser_pin_registration_record(&tx, &o, origin, binding, registration, now)?;
        Self::work_browser_pin_registration_record(&tx, &e, executor, binding, registration, now)?;
        if old.is_none()
            && tx.execute(
                "INSERT INTO work_browser_local_pairs VALUES(?1,?2)",
                params![o.id()?, e.id()?],
            )? != 1
        {
            return Err(Error::Unavailable);
        }
        pair(&tx, &o)?.ok_or(Error::Denied)?;
        check_link_authority(&tx, &o, now.unix_s)?;
        audit(
            &tx,
            json!({"method":"work_browser.local.pin","owner":o.owner,
            "executor":e.executor,"outcome":"pinned_not_activated"}),
        )?;
        tx.commit()?;
        Ok((o, e))
    }

    /// Move only an ordinary accepted original Face request to the paired local
    /// executor. The body/digest/correlation are read from the original ledger;
    /// no peer/host payload is accepted and no receiver ack is implied.
    pub fn work_browser_local_admit(
        &mut self,
        origin: &Witness,
        request: &str,
        now: &WorkClock,
    ) -> Result<WorkReceipt> {
        self.work_browser_local_admit_clock(origin, request, || Ok(*now))
    }
    pub(in crate::work_router) fn work_browser_local_admit_clock(
        &mut self,
        origin: &Witness,
        request: &str,
        clock: impl Fn() -> Result<WorkClock>,
    ) -> Result<WorkReceipt> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let now = &clock()?;
        let (item, link) = guard_item(&tx, WorkRole::Origin, request)?;
        let (_, e) = pair(&tx, &link)?.ok_or(Error::Denied)?;
        check_link_witness(&tx, &link, Some(origin), now.unix_s)?;
        if let Some(old) = load_item(&tx, WorkRole::Executor, request)? {
            if old.digest != item.digest || old.link != e.id()? {
                return Err(Error::Conflict(0));
            }
            return Ok(WorkReceipt {
                request: request.into(),
                state: old.state,
                digest: old.digest,
                witness_digest: old.witness_digest,
            });
        }
        if !browser::guard(&tx, WorkRole::Origin, request)?
            || item.cancel
            || item.state != "admitted"
            || now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::Denied);
        }
        let body = item.body.as_ref().ok_or(Error::Denied)?;
        let correlation = original_action(&tx, &link.owner, request, "intent.request", body)?;
        let (total, live) = counts(&tx, WorkRole::Executor)?;
        if total >= MAX_ITEMS || live >= MAX_LIVE_ITEMS {
            return Err(Error::Full);
        }
        browser::local_retain_origin_pin(&tx, &link, &e, body, &item.digest, &correlation)?;
        browser::retain(&tx, WorkRole::Executor, &e.id()?, body)?;
        if tx.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline)
            VALUES('executor',?1,?2,?3,?4,'claimed',?5,?6,?6)",params![request,e.id()?,item.digest,
            serde_json::to_string(body)?,e.witness.digest()?,item.deadline.to_string()])? != 1
        { return Err(Error::Unavailable); }
        // An executor reservation exists from this commit onward. Cancellation
        // must no longer claim that dispatch/executor entry definitely did not occur.
        if tx.execute(
            "UPDATE work_router_items SET attempted=1 WHERE role='origin' AND request=?1",
            [request],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_browser.local.request","request":request,"outcome":"claimed_not_received"}),
        )?;
        tx.commit()?;
        Ok(WorkReceipt {
            request: request.into(),
            state: "claimed".into(),
            digest: item.digest,
            witness_digest: e.witness.digest()?,
        })
    }

    /// Transfer only the paired executor's immutable ordinary completion. A
    /// caller cannot provide a report. Current opaque runtime readiness is
    /// sampled inside the sole writer; receiver admission/disclosure stay separate.
    pub fn work_browser_local_report(
        &mut self,
        origin: &Witness,
        request: &str,
        mut observe: impl FnMut() -> Result<(WorkClock, BrowserExecutionReadiness)>,
    ) -> Result<bool> {
        self.work_browser_pair_report(origin, request, || {
            let (clock, ready) = observe()?;
            Ok((clock, Box::new(ready)))
        })
    }

    pub(in crate::work_router) fn work_browser_pair_report(
        &mut self,
        origin: &Witness,
        request: &str,
        mut observe: impl FnMut() -> Result<(WorkClock, Box<dyn browser::Readiness>)>,
    ) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Origin, request)?;
        let (_, e) = pair(&tx, &link)?.ok_or(Error::Denied)?;
        let exec = load_item(&tx, WorkRole::Executor, request)?.ok_or(Error::Denied)?;
        let report = exec.terminal.as_ref().ok_or(Error::Unavailable)?;
        if exec.link != e.id()?
            || exec.digest != item.digest
            || tuple(&skeleton(&item)?)? != tuple(report)?
        {
            return Err(Error::Denied);
        }
        original_action(&tx, &e.executor, request, "intent.complete", report)?;
        let (now, ready) = observe()?;
        check_link_witness(&tx, &link, Some(origin), now.unix_s)?;
        if item.terminal.is_some() || item.cancel || exec.cancel {
            audit(
                &tx,
                json!({"method":"work_browser.local.report","request":request,"outcome":"audit_only"}),
            )?;
            tx.commit()?;
            return Ok(false);
        }
        browser::check_work_readiness(&tx, WorkRole::Origin, request, ready.as_ref(), &now)?;
        if report["status"] == "succeeded" {
            browser::check_joined(&tx, WorkRole::Origin, request, report)?;
        }
        if now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline {
            return Err(Error::DeadlineExceeded);
        }
        set_terminal(&tx, WorkRole::Origin, request, report, false)?;
        let (fresh, ready) = observe()?;
        if fresh.unix_s < now.unix_s
            || fresh.logical_us < now.logical_us
            || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &link, Some(origin), fresh.unix_s)?;
        browser::check_work_readiness(&tx, WorkRole::Origin, request, ready.as_ref(), &fresh)?;
        tx.commit()?;
        Ok(true)
    }
}

/// Ordinary Face cancel already authenticated its exact tuple and stamped a
/// durable origin fence. Join the corresponding local executor in the SAME
/// action transaction; runtime publication must have been fenced before cancel.
/// True proves this transaction cancelled a reservation before executor entry.
pub(in crate::work_router) fn cancel_executor_in(
    tx: &Transaction<'_>,
    origin: &WorkLink,
    request: &str,
    cancel: &Value,
) -> Result<bool> {
    let Some((_, e)) = pair(tx, origin)? else {
        return Ok(false);
    };
    let Some(item) = load_item(tx, WorkRole::Executor, request)? else {
        return Ok(false);
    };
    if item.link != e.id()? || tuple(&skeleton(&item)?)? != *cancel {
        return Err(Error::Denied);
    }
    if tx.execute(
        "UPDATE work_router_items SET cancel=1 WHERE role='executor' AND request=?1",
        [request],
    )? != 1
    {
        return Err(Error::Unavailable);
    }
    let not_entered = item.state == "claimed" && !item.attempted && item.terminal.is_none();
    if not_entered {
        set_terminal(
            tx,
            WorkRole::Executor,
            request,
            &cancelled_report(cancel, "cancelled before execution")?,
            false,
        )?;
    }
    Ok(not_entered)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_cancel_distinguishes_unentered_reservations_from_unknown_effects() {
        // Store-only trusted SQL fixture, not registration or execution authority.
        let mut db = Connection::open_in_memory().unwrap();
        super::super::initialize(&db).unwrap();
        db.execute_batch("CREATE TABLE audit(id INTEGER PRIMARY KEY,record TEXT NOT NULL)")
            .unwrap();
        let owner = format!("coglet:{}", "a".repeat(64));
        let executor = format!("coglet:{}", "b".repeat(64));
        let mut o: WorkLink = serde_json::from_value(json!({"role":"Origin","household":"1".repeat(32),
            "local_router":"hub:fixture","remote_router":"hub:fixture","origin":owner,"owner":owner,
            "executor":executor,"send_actor":"fixture","send_ticket":null,"recv_actor":"fixture",
            "recv_ticket":null,"private":null,"clock_offset":0,
            "witness":{"hub":"fixture","device":"device","target":owner,"actor":"fixture","ticket":null,
            "method":"hub.inbox","generation":1,"expires":1000,"delegation_generation":1}})).unwrap();
        let mut e = o.clone();
        e.role = WorkRole::Executor;
        e.witness.target = executor.clone();
        let binding = json!({"role":"browser-work/v1","browser_executor":executor,"wasm_sha256":"c".repeat(64),
            "browser_adapter":format!("surface:{}","d".repeat(64)),"intent_catalog_sha256":coglet_types_current::browser_work::INTENT_PIN,
            "browser_catalog_sha256":coglet_types_current::browser_work::BROWSER_PIN,"generation":1});
        let tx = db.transaction().unwrap();
        for link in [&o, &e] {
            insert_link(&tx, link).unwrap();
            tx.execute(
                "INSERT INTO work_browser_bindings VALUES(?1,'1',?2,'{}')",
                params![link.id().unwrap(), binding.to_string()],
            )
            .unwrap();
            tx.execute(
                "INSERT INTO work_browser_heads VALUES(?1,'1',1)",
                [link.id().unwrap()],
            )
            .unwrap();
        }
        tx.execute(
            "INSERT INTO work_browser_local_pairs VALUES(?1,?2)",
            params![o.id().unwrap(), e.id().unwrap()],
        )
        .unwrap();
        for (state, attempted, expected) in [
            ("claimed", 0, true),
            ("claimed", 1, false),
            ("assigned", 1, false),
        ] {
            let request = format!(
                "{:032x}",
                attempted + if state == "assigned" { 2 } else { 0 }
            );
            let body = json!({"request":request,"owner":owner,"executor":executor,"turn":"2".repeat(32),
                "call":"3".repeat(32),"epoch":1,"deadline":100,"kind":"do","app":"browser","text":"open https://example.com/"});
            tx.execute("INSERT INTO work_router_items(role,request,link,digest,body,state,witness_digest,deadline,local_deadline,attempted)
                VALUES('executor',?1,?2,?3,?4,?5,'fixture','100','100',?6)",
                params![request,e.id().unwrap(),digest(&body).unwrap(),body.to_string(),state,attempted]).unwrap();
            let cancel = tuple(&body).unwrap();
            assert_eq!(
                cancel_executor_in(&tx, &o, &request, &cancel).unwrap(),
                expected
            );
            let item = load_item(&tx, WorkRole::Executor, &request)
                .unwrap()
                .unwrap();
            assert!(item.cancel);
            assert_eq!(item.terminal.is_some(), expected);
            if expected {
                assert_eq!(item.terminal.unwrap()["status"], "cancelled");
                assert!(
                    !cancel_executor_in(&tx, &o, &request, &cancel).unwrap(),
                    "terminal retry is not new proof"
                );
            }
        }
        o.owner = executor;
        assert!(cancel_executor_in(&tx, &o, "missing", &json!({})).is_err());
        tx.commit().unwrap();
    }
}
