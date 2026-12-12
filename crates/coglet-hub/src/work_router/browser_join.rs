//! Explicit local custody composition; no new transport or private-export grant.
use super::{
    agreement::{check_completion_evidence, retained_pin},
    *,
};
use coglet_runtime::browser_work::{
    BrowserAssignmentReceipt, BrowserExecutionReadiness, BrowserJoinedEvidence,
    BrowserRegistration, BrowserReportReceipt,
};
use coglet_runtime::{RuntimeService, SurfaceSession};
pub(super) fn initialize_join(db: &Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS work_browser_receipts(
        role TEXT NOT NULL,request TEXT NOT NULL,digest TEXT NOT NULL,body TEXT NOT NULL,
        PRIMARY KEY(role,request));
        CREATE TABLE IF NOT EXISTS work_browser_operations(
        consumer TEXT NOT NULL,action TEXT NOT NULL,request TEXT NOT NULL,digest TEXT NOT NULL,
        PRIMARY KEY(consumer,action));
        CREATE TABLE IF NOT EXISTS work_browser_report_acks(
        request TEXT PRIMARY KEY NOT NULL,body TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS work_browser_report_acks_i BEFORE INSERT ON work_browser_report_acks
        WHEN EXISTS(SELECT 1 FROM work_browser_report_acks WHERE request=NEW.request)
        BEGIN SELECT RAISE(ABORT,'report receiver acknowledgement replacement'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_report_acks_u BEFORE UPDATE ON work_browser_report_acks
        BEGIN SELECT RAISE(ABORT,'report receiver acknowledgement is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_report_acks_d BEFORE DELETE ON work_browser_report_acks
        BEGIN SELECT RAISE(ABORT,'report receiver acknowledgement is permanent'); END;
        CREATE TABLE IF NOT EXISTS work_browser_assignment_acks(
        request TEXT PRIMARY KEY NOT NULL,body TEXT NOT NULL);
        CREATE TRIGGER IF NOT EXISTS work_browser_assignment_acks_i BEFORE INSERT ON work_browser_assignment_acks
        WHEN EXISTS(SELECT 1 FROM work_browser_assignment_acks WHERE request=NEW.request)
        BEGIN SELECT RAISE(ABORT,'browser receiver acknowledgement replacement'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_assignment_acks_u BEFORE UPDATE ON work_browser_assignment_acks
        BEGIN SELECT RAISE(ABORT,'browser receiver acknowledgement is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_assignment_acks_d BEFORE DELETE ON work_browser_assignment_acks
        BEGIN SELECT RAISE(ABORT,'browser receiver acknowledgement is permanent'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_receipts_u BEFORE UPDATE ON work_browser_receipts
        BEGIN SELECT RAISE(ABORT,'browser evidence is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_receipts_d BEFORE DELETE ON work_browser_receipts
        BEGIN SELECT RAISE(ABORT,'browser evidence is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_operations_u BEFORE UPDATE ON work_browser_operations
        BEGIN SELECT RAISE(ABORT,'browser operation is immutable'); END;
        CREATE TRIGGER IF NOT EXISTS work_browser_operations_d BEFORE DELETE ON work_browser_operations
        BEGIN SELECT RAISE(ABORT,'browser operation is immutable'); END;")?;
    Ok(())
}
pub(in crate::work_router) trait Readiness {
    fn request(&self) -> Option<&str>;
    fn sampled_at(&self) -> u64;
    fn binding(&self) -> &BrowserBinding;
    fn registration(&self) -> Value;
}
impl Readiness for BrowserExecutionReadiness {
    fn request(&self) -> Option<&str> { self.request() }
    fn sampled_at(&self) -> u64 { self.sampled_at() }
    fn binding(&self) -> &BrowserBinding { self.binding() }
    fn registration(&self) -> Value {
        json!({"revision":self.revision(),"code_generation":self.code_generation(),
            "delegation_generation":self.delegation_generation(),"router":self.router(),
            "device":self.device()})
    }
}
pub(in crate::work_router) fn check_readiness(
    tx: &Transaction<'_>, role: WorkRole, request: &str, ready: &dyn Readiness, now: &WorkClock,
) -> Result<()> {
    if !guard(tx, role, request)? || now.logical_us != Some(ready.sampled_at()) {
        return Err(Error::Denied);
    }
    let (binding, reg) = retained_pin(tx, role, request)?;
    if binding != *ready.binding() || reg != ready.registration() {
        return Err(Error::Denied);
    }
    Ok(())
}
pub(in crate::work_router) fn check_work_readiness(
    tx: &Transaction<'_>, role: WorkRole, request: &str, ready: &dyn Readiness, now: &WorkClock,
) -> Result<()> {
    if ready.request() != Some(request) {
        return Err(Error::Denied);
    }
    check_readiness(tx, role, request, ready, now)
}
pub(in crate::work_router) fn check_joined(
    tx: &Transaction<'_>,
    role: WorkRole,
    request: &str,
    report: &Value,
) -> Result<()> {
    let body: String = tx
        .query_row(
            "SELECT body FROM work_browser_receipts WHERE role=?1 AND request=?2",
            params![role.as_str(), request],
            |r| r.get(0),
        )
        .optional()?
        .ok_or(Error::Unavailable)?;
    let evidence: Value = serde_json::from_str(&body)?;
    let item = load_item(tx, role, request)?.ok_or(Error::Denied)?;
    let (b, reg) = retained_pin(tx, role, request)?;
    if evidence["request_digest"] != item.digest
        || evidence["tuple"] != tuple(report)?
        || evidence["binding"] != serde_json::to_value(&b)?
        || evidence["revision"] != reg["revision"]
        || evidence["code_generation"] != reg["code_generation"]
        || evidence["delegation_generation"] != reg["delegation_generation"]
        || report["summary"] != coglet_types_current::browser_work::SUMMARY
        || report.get("error").is_some()
    {
        return Err(Error::Denied);
    }
    if let Some(projection) = evidence.get("projection") {
        let (envelope, correlation): (String, String) = tx.query_row(
            "SELECT envelope,correlation FROM work_adapter_actions WHERE id=?1 AND request=?1 AND accepted=1 AND capability='intent.request'",
            [request], |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        let envelope: Value = serde_json::from_str(&envelope)?;
        let projection = coglet_runtime::browser_work::BrowserCompletionEvidence::decode(projection.clone())
            .map_err(|_| Error::Denied)?;
        return check_completion_evidence(&envelope["act"]["action"]["args"], &correlation, &b, &reg, &projection);
    }
    for (key, operation) in [("open", "browser.open"), ("keep", "browser.keep")] {
        let op = &evidence[key];
        if op["operation"] != operation
            || op["accepted"] != true
            || op["status"] != "succeeded"
            || op["grant_epoch"].as_u64().is_none_or(|n| n == 0)
            || op["policy"] != "AllowedByAuthenticatedAdapter"
        {
            return Err(Error::Denied);
        }
    }
    if evidence["open"]["tab_id"].is_null()
        || evidence["open"]["tab_id"] != evidence["keep"]["tab_id"]
        || evidence["open"]["action_id"] == evidence["keep"]["action_id"]
    {
        return Err(Error::Denied);
    }
    Ok(())
}
impl Store {
    /// Import the actual origin runtime's opaque queue-admission tombstone.
    /// This cannot deliver/replay a report or acknowledge provider consumption.
    /// Recovery imports historical metadata without acquiring new disclosure.
    pub fn work_browser_ack_report(
        &mut self,
        w: &Witness,
        receipt: &BrowserReportReceipt,
        now: &WorkClock,
    ) -> Result<()> {
        self.work_browser_ack_report_inner(w, receipt, now, false)
    }
    pub(in crate::work_router) fn work_browser_ack_report_inner(
        &mut self,
        w: &Witness,
        receipt: &BrowserReportReceipt,
        now: &WorkClock,
        retained: bool,
    ) -> Result<()> {
        self.work_browser_ack_report_data(w, &serde_json::to_value(receipt)?, now, retained)
    }

    pub(in crate::work_router) fn work_browser_ack_report_data(
        &mut self, w: &Witness, data: &Value, now: &WorkClock, retained: bool,
    ) -> Result<()> {
        let request = field(&data["tuple"], "request")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Origin, request)?;
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        let (binding, _) = retained_pin(&tx, WorkRole::Origin, request)?;
        let terminal = item.terminal.as_ref().ok_or(Error::Unavailable)?;
        if data["tuple"] != tuple(terminal)?
            || data["request_digest"] != item.digest
            || data["request_action"] != request
            || data["receiver"] != link.owner
            || data["receiver"] != w.target
            || data["report_sha256"] != digest(terminal)?
            || data["binding"] != serde_json::to_value(binding)?
            || data["grant_epoch"].as_u64().is_none_or(|n| n == 0)
        {
            return Err(Error::Denied);
        }
        browser_delivery::check_ack_in(&tx, WorkRole::Origin, request, data, retained)?;
        let body = serde_json::to_string(data)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT body FROM work_browser_report_acks WHERE request=?1",
                [request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = previous {
            return if serde_json::from_str::<Value>(&old)? == *data {
                Ok(())
            } else {
                Err(Error::Conflict(0))
            };
        }
        let count: i64 =
            tx.query_row("SELECT COUNT(*) FROM work_browser_report_acks", [], |r| {
                r.get(0)
            })?;
        if count >= MAX_ITEMS {
            return Err(Error::Full);
        }
        if tx.execute(
            "INSERT INTO work_browser_report_acks(request,body) VALUES(?1,?2)",
            params![request, body],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_browser.report.receiver_ack","request":request,"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Historical admission only, never a current publication permit.
    pub fn work_browser_report_acknowledged(&self, request: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_browser_report_acks WHERE request=?1)",
            [request],
            |r| r.get(0),
        )?)
    }

    /// Trusted-local opaque runtime receiver receipt import. This records only
    /// metadata, never dispatches, changes work status, or authorizes disclosure.
    /// Socket writes/empty outcomes cannot construct this receipt. This local
    /// composition retains the actual assignment's original correlation; it
    /// does not wire a receipt channel into the separately running socket service
    /// and is not a report/provider-result acknowledgement.
    pub fn work_browser_ack_assignment(
        &mut self,
        w: &Witness,
        receipt: &BrowserAssignmentReceipt,
        now: &WorkClock,
    ) -> Result<()> {
        self.work_browser_ack_assignment_inner(w, receipt, now, false)
    }
    pub(in crate::work_router) fn work_browser_ack_assignment_inner(
        &mut self,
        w: &Witness,
        receipt: &BrowserAssignmentReceipt,
        now: &WorkClock,
        retained: bool,
    ) -> Result<()> {
        self.work_browser_ack_assignment_data(w, &serde_json::to_value(receipt)?, now, retained)
    }

    pub(in crate::work_router) fn work_browser_ack_assignment_data(
        &mut self, w: &Witness, data: &Value, now: &WorkClock, retained: bool,
    ) -> Result<()> {
        let request = field(&data["tuple"], "request")?;
        let registration = &data["registration"];
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        let (binding, reg) = retained_pin(&tx, WorkRole::Executor, request)?;
        if !item.attempted
            || item.state == "claimed"
            || item.digest != data["request_digest"]
            || tuple(&skeleton(&item)?)? != data["tuple"]
            || binding != serde_json::from_value::<BrowserBinding>(registration["binding"].clone())?
            || reg["revision"] != registration["revision"]
            || reg["code_generation"] != registration["code_generation"]
            || reg["delegation_generation"] != registration["delegation_generation"]
            || reg["router"] != registration["router"]
            || reg["device"] != registration["device"]
            || data["grant_epoch"].as_u64().is_none_or(|epoch| epoch == 0)
        {
            return Err(Error::Denied);
        }
        browser_delivery::check_ack_in(
            &tx,
            WorkRole::Executor,
            request,
            data,
            retained,
        )?;
        let body = serde_json::to_string(data)?;
        let previous: Option<String> = tx
            .query_row(
                "SELECT body FROM work_browser_assignment_acks WHERE request=?1",
                [request],
                |row| row.get(0),
            )
            .optional()?;
        if let Some(previous) = previous {
            return if serde_json::from_str::<Value>(&previous)? == *data {
                Ok(())
            } else {
                Err(Error::Conflict(0))
            };
        }
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM work_browser_assignment_acks",
            [],
            |row| row.get(0),
        )?;
        if count >= MAX_ITEMS {
            return Err(Error::Full);
        }
        if tx.execute(
            "INSERT INTO work_browser_assignment_acks(request,body) VALUES(?1,?2)",
            params![request, body],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_browser.assign.receiver_ack","request":request,"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Historical metadata only; a true result is NOT a live execution permit.
    pub fn work_browser_assignment_acknowledged(&self, request: &str) -> Result<bool> {
        Ok(self.db.query_row(
            "SELECT EXISTS(SELECT 1 FROM work_browser_assignment_acks WHERE request=?1)",
            [request],
            |row| row.get(0),
        )?)
    }
    /// Release only the fixed redacted report under current original-owner,
    /// independent return-route and actual executor readiness fences.
    pub fn work_browser_take_report(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
        mut observe: impl FnMut() -> Result<(WorkClock, BrowserExecutionReadiness)>,
    ) -> Result<Value> {
        self.work_router_take_report_browser_guarded(
            w,
            request,
            authority_current,
            now,
            |_| Ok(()),
            Some(&mut observe),
        )
        .map(|(report, ())| report)
    }
    /// Final report transport poll, separate from receipt materialization.
    /// The caller must retain its original event envelope/partial-write cursor
    /// and perform one nonblocking poll only; Face independently fences injection.
    /// This does not grant provider disclosure or acknowledge receiver custody.
    pub fn work_browser_poll_report<T>(
        &mut self,
        w: &Witness,
        request: &str,
        observe: impl FnMut() -> Result<(WorkClock, BrowserExecutionReadiness)>,
        poll: impl FnOnce(&Value) -> T,
    ) -> Result<T> {
        self.work_browser_poll_report_inner(w, request, observe, |_, report| poll(report))
    }
    pub(in crate::work_router) fn work_browser_poll_report_inner<T>(
        &mut self,
        w: &Witness,
        request: &str,
        mut observe: impl FnMut() -> Result<(WorkClock, BrowserExecutionReadiness)>,
        poll: impl FnOnce(&Transaction<'_>, &Value) -> T,
    ) -> Result<T> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Origin, request)?;
        let report = item.terminal.as_ref().ok_or(Error::Unavailable)?;
        if item.cancel || item.state != "reported" {
            return Err(Error::Denied);
        }
        let (now, ready) = observe()?;
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        check_work_readiness(&tx, WorkRole::Origin, request, &ready, &now)?;
        if report["status"] == "succeeded" {
            check_joined(&tx, WorkRole::Origin, request, report)?;
        }
        if item.remote_terminal {
            crate::peering::authorize_disclosure_in(
                &tx,
                &inbound_pin(&link, true),
                &link.recv_actor,
                link.recv_ticket.as_deref(),
                private_claim(&link).as_ref(),
                true,
            )?;
        }
        let (fresh, ready) = observe()?;
        if fresh.unix_s < now.unix_s
            || fresh.logical_us < now.logical_us
            || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &link, Some(w), fresh.unix_s)?;
        check_work_readiness(&tx, WorkRole::Origin, request, &ready, &fresh)?;
        let result = poll(&tx, report);
        // Authorization observed a durable Unix clock high-water. Do not roll
        // it back after an external receiver may have committed its WAL. A
        // commit error is uncertain delivery, resolved only by receiver receipt.
        tx.commit()?;
        Ok(result)
    }
    /// Actual current runtime readiness is sampled INSIDE the original writer.
    /// No adapter/wire caller can supply a readiness boolean or deserialize one.
    pub fn work_browser_assign_for(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        mut observe: impl FnMut() -> Result<(WorkClock, BrowserExecutionReadiness)>,
    ) -> Result<Value> {
        let slot = std::cell::RefCell::new(None);
        self.work_router_assign_inner_browser(
            Some(w),
            request,
            authority_current,
            |_| {
                let (clock, ready) = observe()?;
                *slot.borrow_mut() = Some(ready);
                Ok(clock)
            },
            Some(&mut || Ok(Box::new(slot.borrow_mut().take().ok_or(Error::Unavailable)?))),
        )
    }
    /// Local authenticated receipt import, not a new complete payload field.
    /// Late receipts are retained as audit only; this never changes terminal state.
    pub fn work_browser_retain_joined(
        &mut self,
        role: WorkRole,
        w: &Witness,
        evidence: &BrowserJoinedEvidence,
        now: &WorkClock,
    ) -> Result<()> {
        let request = field(evidence.request(), "request")?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, role, request)?;
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        let (b, reg) = retained_pin(&tx, role, request)?;
        if b != *evidence.binding()
            || item.digest != evidence.request_digest()
            || item
                .body
                .as_ref()
                .is_some_and(|body| body != evidence.request())
            || tuple(&skeleton(&item)?)? != tuple(evidence.request())?
            || reg["revision"] != evidence.revision()
            || reg["code_generation"] != evidence.code_generation()
            || reg["delegation_generation"] != evidence.delegation_generation()
            || !evidence.open().permits_success()
            || !evidence.keep().permits_success()
            || evidence.open().correlation_id() != evidence.correlation_id()
            || evidence.keep().correlation_id() != evidence.correlation_id()
        {
            return Err(Error::Denied);
        }
        // Compiled adapter admissions carry the original correlation. Historical
        // direct Store fixtures without an adapter action keep their local path.
        let correlation: Option<String> = tx
            .query_row(
                "SELECT correlation FROM work_adapter_actions WHERE coglet=?1 AND id=?2
             AND request=?2 AND capability='intent.request' AND accepted=1",
                params![link.owner, request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(correlation) = correlation {
            let projection = evidence.completion_evidence().map_err(|_| Error::Denied)?;
            check_completion_evidence(evidence.request(), &correlation, &b, &reg, &projection)?;
        }
        let body = serde_json::to_string(evidence)?;
        let existing: Option<String> = tx
            .query_row(
                "SELECT body FROM work_browser_receipts WHERE role=?1 AND request=?2",
                params![role.as_str(), request],
                |r| r.get(0),
            )
            .optional()?;
        if let Some(old) = existing {
            return if old == body {
                Ok(())
            } else {
                Err(Error::Conflict(0))
            };
        }
        let n: i64 = tx.query_row("SELECT COUNT(*) FROM work_browser_receipts", [], |r| {
            r.get(0)
        })?;
        if n >= MAX_ITEMS {
            return Err(Error::Full);
        }
        for operation in [evidence.open(), evidence.keep()] {
            let op_body = serde_json::to_value(operation)?;
            let op_digest = digest(&op_body)?;
            let old: Option<(String,String)> = tx.query_row("SELECT request,digest FROM work_browser_operations WHERE consumer=?1 AND action=?2",
                params![operation.consumer(),operation.action_id()],|r|Ok((r.get(0)?,r.get(1)?))).optional()?;
            if let Some((r, d)) = old {
                if r != request || d != op_digest {
                    return Err(Error::Conflict(0));
                }
            } else if tx.execute(
                "INSERT INTO work_browser_operations VALUES(?1,?2,?3,?4)",
                params![
                    operation.consumer(),
                    operation.action_id(),
                    request,
                    op_digest
                ],
            )? != 1
            {
                return Err(Error::Unavailable);
            }
        }
        if tx.execute(
            "INSERT INTO work_browser_receipts VALUES(?1,?2,?3,?4)",
            params![role.as_str(), request, evidence.request_digest(), body],
        )? != 1
        {
            return Err(Error::Unavailable);
        }
        audit(
            &tx,
            json!({"method":"work_browser.joined","request":request,"outcome":if item.terminal.is_some() || item.cancel {"audit_only"} else {"retained"}}),
        )?;
        tx.commit()?;
        Ok(())
    }
    /// Reuses the ordinary terminal transaction with joined receipts and a fresh
    /// actual runtime snapshot. No report is sent by this method.
    pub fn work_browser_complete(
        &mut self,
        w: &Witness,
        report: &Value,
        mut observe: impl FnMut() -> Result<(WorkClock, BrowserExecutionReadiness)>,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (now, ready) = observe()?;
        let (state, persist) = complete_browser_tx(&tx, w, report, &now, Some(&ready))?;
        // Recheck after terminal persistence, still before commit/publication.
        let (fresh, ready) = observe()?;
        if fresh.unix_s < now.unix_s || fresh.logical_us < now.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        let id = field(report, "request")?;
        check_work_readiness(&tx, WorkRole::Executor, id, &ready, &fresh)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, id)?;
        if fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &link, Some(w), fresh.unix_s)?;
        if persist {
            tx.commit()?;
        }
        Ok(state)
    }
    /// The actual browser transport poll stays inside the sole Store writer.
    /// `attempt` is minted once by preparation, cannot be cloned/deserialized,
    /// and owns a monotone byte cursor. Call only on bounded blocking execution.
    /// `poll` must perform one nonblocking write to the original connection;
    /// no waiting, Store re-entry, replacement socket or copying the slice out.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_poll_dispatch(
        &mut self,
        w: &Witness,
        runtime: &RuntimeService,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        attempt: &mut coglet_runtime::browser_work::BrowserDispatchAttempt,
        mut clock: impl FnMut() -> WorkClock,
        poll: impl FnOnce(
            &[u8],
            &mut dyn FnMut() -> std::io::Result<()>,
        ) -> std::task::Poll<std::io::Result<usize>>,
    ) -> Result<std::task::Poll<std::io::Result<bool>>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = attempt.request();
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        let now = clock();
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        if item.cancel
            || item.terminal.is_some()
            || item.state != "assigned"
            || link.clock_offset != 0
            || item.body.as_ref()
                != Some(
                    &runtime
                        .browser_work_request(request)
                        .map_err(|_| Error::Denied)?,
                )
        {
            return Err(Error::Denied);
        }
        let fresh = clock();
        if fresh.unix_s < now.unix_s
            || fresh.logical_us < now.logical_us
            || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
        {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &link, Some(w), fresh.unix_s)?;
        let time = fresh.logical_us.ok_or(Error::DeadlineExceeded)?;
        let ready = runtime
            .browser_work_readiness(registration, router, browser, request, time)
            .map_err(|_| Error::Denied)?;
        check_work_readiness(&tx, WorkRole::Executor, request, &ready, &fresh)?;
        // Runtime/session immutable borrows prevent a local concurrent grant or
        // Stop mutation; the IMMEDIATE writer prevents Store cancellation/revoke.
        // Neither lock purports to fence remote Stop or already-buffered bytes.
        let (result, observed) = {
            let mut windows = vec![check_witness_window(
                &tx,
                &link.witness,
                Some(w),
                fresh.unix_s,
            )?];
            if let Some((origin, executor)) = browser_local::pair(&tx, &link)? {
                for pin in [&origin.witness, &executor.witness] {
                    windows.push(check_witness_window(&tx, pin, None, fresh.unix_s)?);
                }
            }
            let mut observed = fresh;
            let mut recheck = || {
                let current = clock();
                let valid = current.unix_s >= observed.unix_s
                    && current.logical_us >= observed.logical_us
                    && current.logical_us.is_some_and(|t| t < item.local_deadline)
                    && windows
                        .iter()
                        .all(|window| window.check_at(current.unix_s).is_ok());
                observed.unix_s = observed.unix_s.max(current.unix_s);
                observed.logical_us = observed.logical_us.max(current.logical_us);
                if valid {
                    Ok(())
                } else {
                    Err(std::io::Error::from(std::io::ErrorKind::PermissionDenied))
                }
            };
            let result = runtime
                .poll_browser_work_dispatch(registration, router, browser, attempt, time, |bytes| {
                    poll(bytes, &mut recheck)
                })
                .map_err(|_| Error::Denied);
            (result, observed)
        };
        // Persist even a physical-poll sample, outside publication custody.
        let result = crate::memory_boundary::clock(&tx, observed.unix_s).and(result);
        let result = commit_dispatch_boundary(tx, result);
        if result.is_err() {
            attempt.retire();
        }
        result
    }
    /// Final provider publication boundary, entered ONLY from the opaque native
    /// poll after locking the original origin, then executor. Unlike dispatch,
    /// both Store items are terminal here; immutable receipts are not permits.
    /// `poll` performs one nonblocking original-writer poll, invoking `check`
    /// at every physical write/flush, including a later response.create frame.
    /// NEVER call Authority or acquire runtime locks inside this callback: both
    /// signed generations are re-intersected in this SAME IMMEDIATE transaction.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_poll_provider<T>(
        &mut self,
        owner: &Witness,
        original: &Value,
        owner_generation: u64,
        executor_generation: u64,
        ready: &BrowserExecutionReadiness,
        initial: (Option<u64>, u64, u64),
        poll: impl FnOnce(&dyn Fn(Option<u64>, u64, u64) -> std::result::Result<(), String>) -> T,
    ) -> Result<T> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let request = field(original, "request")?;
        let (origin_item, origin_link) = guard_item(&tx, WorkRole::Origin, request)?;
        let (executor_item, executor_link) = guard_item(&tx, WorkRole::Executor, request)?;
        let (o, e) = browser_local::pair(&tx, &origin_link)?.ok_or(Error::Denied)?;
        if origin_item.link != o.id()?
            || executor_item.link != e.id()?
            || executor_link.id()? != e.id()?
            || origin_link.owner != owner.target
            || original["owner"] != origin_link.owner
            || original["executor"] != executor_link.executor
            || origin_link.witness.delegation_generation != owner_generation
            || executor_link.witness.delegation_generation != executor_generation
            || ready.delegation_generation() != executor_generation
            || origin_item.digest != digest(original)?
            || executor_item.digest != origin_item.digest
            || tuple(&skeleton(&origin_item)?)? != tuple(original)?
            || tuple(&skeleton(&executor_item)?)? != tuple(original)?
            || origin_item.cancel
            || executor_item.cancel
            || origin_item.state != "reported"
            || executor_item.state != "terminal"
            || origin_item.terminal.is_none()
            || executor_item.terminal != origin_item.terminal
        {
            return Err(Error::Denied);
        }
        let (unix, origin_now, executor_now) = initial;
        if origin_now >= origin_item.local_deadline
            || executor_now >= executor_item.local_deadline
            || executor_now < ready.sampled_at()
        {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &origin_link, Some(owner), unix)?;
        check_link_witness(&tx, &executor_link, None, unix)?;
        // Terminal compaction scrubbed item.body; revalidate the actual original
        // request against BOTH selected current catalog bindings explicitly.
        catalog::validate_opt(&tx, &origin_item.link, "intent.request", original)?;
        catalog::validate_opt(&tx, &executor_item.link, "intent.request", original)?;
        let sampled = WorkClock {
            unix_s: unix,
            logical_us: Some(ready.sampled_at()),
        };
        check_work_readiness(&tx, WorkRole::Origin, request, ready, &sampled)?;
        check_work_readiness(&tx, WorkRole::Executor, request, ready, &sampled)?;
        let report = origin_item.terminal.as_ref().ok_or(Error::Denied)?;
        if report["status"] == "succeeded" {
            check_joined(&tx, WorkRole::Origin, request, report)?;
            check_joined(&tx, WorkRole::Executor, request, report)?;
        }
        let observed = std::cell::Cell::new((
            unix.ok_or(Error::DeadlineExceeded)?,
            origin_now,
            executor_now,
        ));
        let refused = std::cell::Cell::new(false);
        let result = {
            // These borrowed windows retain BOTH exact grant/scope/ticket and
            // signed-delegation intervals until the final syscall has returned.
            let origin_window = check_witness_window(&tx, &o.witness, Some(owner), unix)?;
            let executor_window = check_witness_window(&tx, &e.witness, None, unix)?;
            let check = |unix: Option<u64>, origin: u64, executor: u64| {
                check_provider_poll_clocks(
                    &observed,
                    &refused,
                    (unix, origin, executor),
                    (origin_item.local_deadline, executor_item.local_deadline),
                    |u| {
                        origin_window.check_at(Some(u)).is_ok()
                            && executor_window.check_at(Some(u)).is_ok()
                    },
                )
            };
            poll(&check)
        };
        // Keep the observed floor even after Pending, callback denial or a
        // physical error. COMMIT uncertainty must never authorize a new cursor.
        crate::memory_boundary::clock(&tx, Some(observed.get().0))?;
        commit_dispatch_boundary(tx, Ok(result))
    }
    /// Trusted-local cancellation bridge: runtime publication is durably fenced
    /// before committing Store cancellation or returning for ordinary delivery.
    /// A Store commit failure leaves the stricter runtime fence in place.
    pub fn work_browser_fence_local(
        &mut self,
        request: &str,
        runtime: &mut RuntimeService,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, _) = guard_item(&tx, WorkRole::Executor, request)?;
        let original = runtime
            .browser_work_request(request)
            .map_err(|_| Error::Denied)?;
        // Terminal compaction deliberately drops item.body. A lifecycle fence
        // must still cut off a not-yet-published return using the retained digest
        // and original tuple, rather than becoming unavailable after completion.
        if item.digest != digest(&original)?
            || tuple(&skeleton(&item)?)? != tuple(&original)?
            || item.body.as_ref().is_some_and(|body| body != &original)
        {
            return Err(Error::Denied);
        }
        runtime
            .fence_browser_work(request)
            .map_err(|_| Error::Unavailable)?;
        tx.execute(
            "UPDATE work_router_items SET cancel=1 WHERE role='executor' AND request=?1",
            [request],
        )?;
        tx.commit()?;
        Ok(())
    }
    /// The Store writer fences original owner/turn/delegation before runtime
    /// reserves an opaque original attempt. No raw bytes are returned to callers.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_prepare_dispatch(
        &mut self,
        w: &Witness,
        request: &str,
        action: &str,
        runtime: &mut RuntimeService,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        mut clock: impl FnMut() -> WorkClock,
    ) -> Result<coglet_runtime::browser_work::BrowserDispatchAttempt> {
        self.work_browser_prepare_dispatch_current(
            w,
            request,
            action,
            runtime,
            registration,
            router,
            browser,
            |_| clock(),
        )
    }
    /// Native mutable receiver samples its own established clock inside writer.
    #[allow(clippy::too_many_arguments)]
    pub fn work_browser_prepare_dispatch_current(
        &mut self,
        w: &Witness,
        request: &str,
        action: &str,
        runtime: &mut RuntimeService,
        registration: &BrowserRegistration,
        router: &SurfaceSession,
        browser: &SurfaceSession,
        mut clock: impl FnMut(&RuntimeService) -> WorkClock,
    ) -> Result<coglet_runtime::browser_work::BrowserDispatchAttempt> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (item, link) = guard_item(&tx, WorkRole::Executor, request)?;
        let now = clock(runtime);
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        let ready = runtime
            .browser_work_readiness(
                registration,
                router,
                browser,
                request,
                now.logical_us.ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Denied)?;
        check_readiness(&tx, WorkRole::Executor, request, &ready, &now)?;
        if item.cancel
            || item.terminal.is_some()
            || item.state != "assigned"
            || now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
            || item.body.as_ref()
                != Some(
                    &runtime
                        .browser_work_request(request)
                        .map_err(|_| Error::Unavailable)?,
                )
        {
            return Err(Error::Denied);
        }
        let fresh = clock(runtime);
        if fresh.unix_s < now.unix_s || fresh.logical_us < now.logical_us {
            return Err(Error::DeadlineExceeded);
        }
        check_link_witness(&tx, &link, Some(w), fresh.unix_s)?;
        let ready = runtime
            .browser_work_readiness(
                registration,
                router,
                browser,
                request,
                fresh.logical_us.ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Denied)?;
        check_readiness(&tx, WorkRole::Executor, request, &ready, &fresh)?;
        if fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline {
            return Err(Error::DeadlineExceeded);
        }
        // Retain the writer through the reservation, then persist its authority
        // clock. A failed commit drops the token, NOT the runtime reservation.
        let result = runtime
            .prepare_browser_work_dispatch(
                registration,
                router,
                browser,
                request,
                action,
                fresh.logical_us.ok_or(Error::DeadlineExceeded)?,
            )
            .map_err(|_| Error::Unavailable);
        commit_dispatch_boundary(tx, result)
    }
}

// Clock projection only: current-row SQL/signatures are verified by the two
// transaction-borrowed windows above. Denial is sticky within one physical poll.
fn check_provider_poll_clocks(
    observed: &std::cell::Cell<(u64, u64, u64)>,
    refused: &std::cell::Cell<bool>,
    current: (Option<u64>, u64, u64),
    deadlines: (u64, u64),
    windows: impl FnOnce(u64) -> bool,
) -> std::result::Result<(), String> {
    let (old_unix, old_origin, old_executor) = observed.get();
    let (unix, origin, executor) = current;
    let valid = !refused.get()
        && unix.is_some_and(|u| u >= old_unix && windows(u))
        && origin >= old_origin
        && executor >= old_executor
        && origin < deadlines.0
        && executor < deadlines.1;
    observed.set((
        unix.unwrap_or(old_unix).max(old_unix),
        origin.max(old_origin),
        executor.max(old_executor),
    ));
    if valid {
        Ok(())
    } else {
        refused.set(true);
        Err("permission_denied".into())
    }
}

// Called only AFTER runtime/physical-writer custody has returned. Retain the
// sampled authorization floor even for Pending and runtime errors: the external
// boundary may already have reserved or written. SQL failure returns no permit
// and never rewinds the runtime reservation or the caller's byte cursor.
fn commit_dispatch_boundary<T>(tx: Transaction<'_>, result: Result<T>) -> Result<T> {
    tx.commit()?;
    result
}

#[cfg(test)]
mod dispatch_clock_tests {
    use super::*;
    #[test]
    fn provider_clock_projection_checks_both_windows_and_both_runtime_epochs() {
        use std::cell::Cell;
        // Pure clock unit proof, not signed Store/native-provider qualification.
        for (owner_bound, executor_bound) in [(200, 300), (300, 200)] {
            let observed = Cell::new((100, 10, 20));
            let refused = Cell::new(false);
            let check = |u| {
                check_provider_poll_clocks(&observed, &refused, (Some(u), 11, 21), (40, 50), |t| {
                    t < owner_bound && t < executor_bound
                })
            };
            assert!(check(199).is_ok());
            assert!(check(200).is_err());
            assert_eq!(observed.get(), (200, 11, 21));
            assert!(check(199).is_err(), "expired window cannot be revived");
        }
        for current in [
            (None, 11, 21),
            (Some(99), 11, 21),
            (Some(101), 9, 21),
            (Some(101), 11, 19),
            (Some(101), 40, 21),
            (Some(101), 11, 50),
        ] {
            let observed = Cell::new((100, 10, 20));
            let refused = Cell::new(false);
            assert!(
                check_provider_poll_clocks(&observed, &refused, current, (40, 50), |_| true)
                    .is_err()
            );
            assert!(
                check_provider_poll_clocks(
                    &observed,
                    &refused,
                    (Some(102), 39, 49),
                    (40, 50),
                    |_| true
                )
                .is_err(),
                "denial is sticky"
            );
            assert!(observed.get().0 >= 100);
        }
    }
    #[test]
    fn dispatch_commit_failure_never_returns_reserved_token() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::open(dir.path().join("store.db")).unwrap();
        // Deferred FK failure occurs at COMMIT, after the external boundary.
        store.db.execute_batch("PRAGMA foreign_keys=ON;
            CREATE TABLE dispatch_parent(id INTEGER PRIMARY KEY);
            CREATE TABLE dispatch_child(id INTEGER REFERENCES dispatch_parent(id) DEFERRABLE INITIALLY DEFERRED);
            CREATE TRIGGER fail_dispatch_commit AFTER UPDATE ON scoped_memory_clock
            BEGIN INSERT INTO dispatch_child VALUES(1); END;").unwrap();
        let tx = store
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .unwrap();
        crate::memory_boundary::clock(&tx, Some(105)).unwrap();
        let dropped = std::cell::Cell::new(false);
        struct Token<'a>(&'a std::cell::Cell<bool>);
        impl Drop for Token<'_> {
            fn drop(&mut self) {
                self.0.set(true);
            }
        }
        // The runtime reservation/cursor is owned outside the SQL transaction;
        // failure must drop the return token, never undo that external state.
        assert!(commit_dispatch_boundary(tx, Ok(Token(&dropped))).is_err());
        assert!(dropped.get());
        let count: i64 = store
            .db
            .query_row("SELECT COUNT(*) FROM dispatch_child", [], |r| r.get(0))
            .unwrap();
        assert_eq!(count, 0);
    }
}
