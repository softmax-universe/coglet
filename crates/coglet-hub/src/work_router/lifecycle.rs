//! Link administration and origin request/report lifecycle.
use super::*;

impl Store {
    // ---------------------------------------------------------------- admin
    /// Pin (or re-activate an identical) exact work link. Never installs a grant.
    pub fn work_router_pin_link(&mut self, link: &WorkLink) -> Result<()> {
        // All identifiers are validated by the peering/Authority APIs again at use;
        // reject empty/malformed here so a bad pin can never match.
        for (rule, v) in [
            ("hub-id", &link.local_router),
            ("hub-id", &link.remote_router),
            ("coglet-id", &link.origin),
            ("coglet-id", &link.owner),
            ("coglet-id", &link.executor),
            ("node-id", &link.send_actor),
            ("node-id", &link.recv_actor),
            ("correlation-id", &link.household),
        ] {
            if !valid_common(rule, v) {
                return Err(Error::Invalid);
            }
        }
        if link.local_router == link.remote_router
            || link.witness.target
                != match link.role() {
                    WorkRole::Origin => &link.origin,
                    WorkRole::Executor => &link.executor,
                }
                .as_str()
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let body = serde_json::to_string(link)?;
        let old: Option<String> = tx
            .query_row(
                "SELECT body FROM work_router_links WHERE link=?1",
                [link.id()?],
                |r| r.get(0),
            )
            .optional()?;
        // A request retains a complete route/privacy/clock binding, not just a
        // runtime Witness. Never rebind existing custody by changing any other
        // link field under the same identity, even after local revocation.
        if old.as_ref().is_some_and(|old| old != &body) {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO work_router_links VALUES(?1,?2,?3,?4,?5,?6,?7,?8,?9,?10,1)
             ON CONFLICT(link) DO UPDATE SET active=1",
            params![
                link.id()?,
                link.role().as_str(),
                link.household,
                link.local_router,
                link.remote_router,
                link.origin,
                link.owner,
                link.executor,
                serde_json::to_string(link)?,
                link.witness.digest()?
            ],
        )?;
        audit(
            &tx,
            json!({"method":"work_router.link.pin","role":link.role().as_str(),"outcome":"retained"}),
        )?;
        tx.commit()?;
        Ok(())
    }
    pub fn work_router_revoke_link(&mut self, link: &WorkLink) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE work_router_links SET active=0 WHERE link=?1",
            [link.id()?],
        )?;
        tx.commit()?;
        Ok(())
    }

    // --------------------------------------------------------------- origin
    /// Admit one Face `intent.request` from the authenticated source `w`.
    /// Requires: closed payload; an ACTIVE link whose pinned Witness equals `w`
    /// and whose owner/executor equal the request's EXACTLY; current Authority;
    /// unexpired logical deadline. Retains the Witness pin digest. Identical
    /// retries (original request ID) return the retained receipt only after the
    /// same current-authority re-check; any difference conflicts.
    pub fn work_router_admit_request(
        &mut self,
        w: &Witness,
        request: &Value,
        now: &WorkClock,
    ) -> Result<WorkReceipt> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (receipt, persist) = admit_request_tx(&tx, w, request, now)?;
        if persist {
            tx.commit()?;
        }
        Ok(receipt)
    }

    /// Face cancellation (`intent.cancel` tuple) from the SAME pinned source.
    /// Before any send attempt: local terminal `cancelled`, effect none. After:
    /// retains the fence and schedules a cancel message; an external effect cannot
    /// be undone and the executor's truthful terminal is still retained.
    pub fn work_router_cancel(
        &mut self,
        w: &Witness,
        cancel: &Value,
        now: &WorkClock,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, persist) = cancel_tx(&tx, w, cancel, now)?;
        if persist {
            tx.commit()?;
        }
        Ok(state)
    }

    /// Fence deadlines: every live item whose (receiver-mapped) deadline has
    /// passed becomes terminal `failed/deadline_exceeded`; `details.effect =
    /// unknown` exactly when a send attempt or executor assignment may have
    /// happened. Returns the affected request IDs.
    pub fn work_router_expire(&mut self, now_logical_us: Option<u64>) -> Result<Vec<String>> {
        let now = now_logical_us.ok_or(Error::DeadlineExceeded)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut out = vec![];
        for role in [WorkRole::Origin, WorkRole::Executor] {
            let ids: Vec<String> = {
                let mut q = tx.prepare(
                    "SELECT request FROM work_router_items i WHERE role=?1 AND terminal IS NULL AND NOT EXISTS(SELECT 1 FROM work_router_retirements r WHERE r.role=i.role AND r.request=i.request) ORDER BY request",
                )?;
                q.query_map([role.as_str()], |r| r.get(0))?
                    .collect::<std::result::Result<_, _>>()?
            };
            for id in ids {
                if retirement::contains(&tx, role, &id)? {
                    continue;
                }
                let item = load_item(&tx, role, &id)?.ok_or(Error::Denied)?;
                if now < item.local_deadline {
                    continue;
                }
                let unknown = item.attempted || item.state == "assigned";
                let rep = failed_report(
                    &skeleton(&item)?,
                    "deadline_exceeded",
                    "deadline exceeded",
                    unknown,
                )?;
                set_terminal(&tx, role, &id, &rep, false)?;
                out.push(id);
            }
        }
        tx.commit()?;
        Ok(out)
    }

    /// Disclose the terminal report to the authenticated Face source. Requires a
    /// durable terminal (never a pending/progress state), the same pinned Witness
    /// under current Authority, and — for an executor-originated terminal —
    /// current peering disclosure authority for the retained return route.
    /// After a cancel fence only a `cancelled` report is disclosed; any other
    /// outcome is replaced, never leaked stale.
    pub fn work_router_take_report(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Value> {
        self.work_router_take_report_guarded(w, request, authority_current, now, |_| Ok(()))
            .map(|(report, ())| report)
    }

    /// Recheck a trusted adapter's current pin in the SAME writer transaction
    /// that materializes the report. The guard must not perform external I/O.
    pub(crate) fn work_router_take_report_guarded<T>(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
        guard: impl FnOnce(&Transaction<'_>) -> Result<T>,
    ) -> Result<(Value, T)> {
        self.work_router_take_report_browser_guarded(
            w,
            request,
            authority_current,
            now,
            guard,
            None,
        )
    }
    pub(super) fn work_router_take_report_browser_guarded<T>(
        &mut self,
        w: &Witness,
        request: &str,
        authority_current: bool,
        now: &WorkClock,
        guard: impl FnOnce(&Transaction<'_>) -> Result<T>,
        mut browser_current: Option<
            &mut dyn FnMut() -> Result<(
                WorkClock,
                coglet_runtime::browser_work::BrowserExecutionReadiness,
            )>,
        >,
    ) -> Result<(Value, T)> {
        let (item, link) = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let (item, link) = guard_item(&tx, WorkRole::Origin, request)?;
            check_link_witness(&tx, &link, Some(w), now.unix_s)?;
            (item, link)
        };
        if item.terminal.is_none() {
            return Err(Error::Unavailable);
        }
        if item.remote_terminal {
            self.peering_authorize_disclosure(
                &inbound_pin(&link, true),
                &link.recv_actor,
                link.recv_ticket.as_deref(),
                private_claim(&link).as_ref(),
                authority_current,
            )?;
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        check_link_witness(&tx, &link, Some(w), now.unix_s)?;
        let guarded = guard(&tx)?;
        // Cancellation/acknowledgement may have committed during the external
        // peering authorization. Materialize only the CURRENT terminal bytes.
        let (item, _) = guard_item(&tx, WorkRole::Origin, request)?;
        let report = item.terminal.clone().ok_or(Error::Unavailable)?;
        if !item.cancel
            && report["status"] == "succeeded"
            && browser::guard(&tx, WorkRole::Origin, request)?
        {
            let (fresh, ready) = browser_current.as_mut().ok_or(Error::Unavailable)?()?;
            if fresh.unix_s < now.unix_s
                || fresh.logical_us < now.logical_us
                || fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= item.local_deadline
            {
                return Err(Error::DeadlineExceeded);
            }
            check_link_witness(&tx, &link, Some(w), fresh.unix_s)?;
            browser::check_work_readiness(&tx, WorkRole::Origin, request, &ready, &fresh)?;
            browser::check_joined(&tx, WorkRole::Origin, request, &report)?;
            if item.remote_terminal {
                crate::peering::authorize_disclosure_in(
                    &tx,
                    &inbound_pin(&link, true),
                    &link.recv_actor,
                    link.recv_ticket.as_deref(),
                    private_claim(&link).as_ref(),
                    authority_current,
                )?;
            }
        }
        tx.execute(
            "UPDATE work_router_items SET state='reported' WHERE role='origin' AND request=?1 AND terminal IS NOT NULL",
            [request],
        )?;
        audit(
            &tx,
            json!({"method":"work_router.report.disclose","request":request,"status":report["status"],"outcome":"disclosed"}),
        )?;
        tx.commit()?;
        if item.cancel && report["status"] != "cancelled" {
            return Ok((
                cancelled_report(&report, "cancelled; outcome not disclosed")?,
                guarded,
            ));
        }
        Ok((report, guarded))
    }
    /// Face confirms durable consumption; scrubs retained summary/error text.
    /// Dedup/terminal digests remain permanently.
    pub fn work_router_ack_report(&mut self, request: &str) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        // The immutability trigger pins terminal_digest, so text is scrubbed to an
        // identity-only report (status kept) via a dedicated column rewrite.
        let item = load_item(&tx, WorkRole::Origin, request)?.ok_or(Error::Denied)?;
        if item.state != "reported" {
            return Err(Error::Denied);
        }
        let mut t = item.terminal.ok_or(Error::Denied)?;
        t["summary"] = json!("");
        if let Some(e) = t.get_mut("error") {
            e["message"] = json!("scrubbed");
        }
        tx.execute(
            "UPDATE work_router_items SET terminal=?2 WHERE role='origin' AND request=?1",
            params![request, serde_json::to_string(&t)?],
        )?;
        tx.commit()?;
        Ok(())
    }
}
