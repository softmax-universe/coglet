//! Retained peering message preparation, polling, and outcomes.
use super::*;

impl Store {
    // ------------------------------------------------------------- dispatch
    /// Prepare + fence ONE peering message. Order (all failures consume no send):
    /// 1 current pins/authority/deadline/cancel/terminal checks (own tx);
    /// 2 executor-return only: current peering disclosure authority;
    /// 3 `peering_prepare_outbound_route` (exact bytes retained, deadline mapped once);
    /// 4 own tx: re-check, record `attempted` BEFORE the driver sends;
    /// 5 executor-return only: disclosure re-check, reverting to `prepared` on loss.
    /// Returns `None` when the message is already remotely accepted.
    #[allow(clippy::too_many_arguments)]
    pub fn work_router_begin_dispatch(
        &mut self,
        role: WorkRole,
        request: &str,
        kind: MsgKind,
        peer_ready: bool,
        clock_offset: Option<i64>,
        authority_current: bool,
        now: &WorkClock,
    ) -> Result<Option<DispatchPlan>> {
        Ok(self
            .begin_dispatch_impl(
                role,
                request,
                kind,
                peer_ready,
                clock_offset,
                authority_current,
                now,
                None,
            )?
            .map(|(plan, _)| plan))
    }

    /// Shared by the boundary-sampled seam and the live driver. Also returns the
    /// item's LOCAL logical deadline (unmapped) for per-poll deadline fencing.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn begin_dispatch_impl(
        &mut self,
        role: WorkRole,
        request: &str,
        kind: MsgKind,
        peer_ready: bool,
        clock_offset: Option<i64>,
        authority_current: bool,
        now: &WorkClock,
        receiver: Option<work_admission::Receiver<'_>>,
    ) -> Result<Option<(DispatchPlan, u64)>> {
        if !authority_current
            || matches!((role, kind), (WorkRole::Origin, MsgKind::Report))
            || matches!(
                (role, kind),
                (WorkRole::Executor, MsgKind::Request | MsgKind::Cancel)
            )
        {
            return Err(Error::Denied);
        }
        let calibrated_report = role == WorkRole::Executor && kind == MsgKind::Report;
        let (payload, link, deadline, corr) = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let _receiver = work_admission::report_receiver(
                &tx,
                request,
                receiver,
                calibrated_report,
                now.unix_s,
            )?;
            let (item, link) = guard_item(&tx, role, request)?;
            if browser_local::pair(&tx, &link)?.is_some() {
                return Err(Error::Denied);
            }
            check_link_witness(&tx, &link, None, now.unix_s)?;
            if kind == MsgKind::Report && browser::contains(&tx, role, request)? {
                // No public generic materialization seam may return browser
                // report bytes without current joined runtime publication custody.
                return Err(Error::Denied);
            }
            let corr = request_correlation::dispatch(&tx, role, request, kind)?;
            if let Some(state) = msg_state(&tx, &corr, role, request, kind)? {
                if state == "accepted" {
                    return Ok(None);
                }
                if state == "attempted" || state == "refused" {
                    return Err(Error::Conflict(0));
                }
            }
            let payload = match kind {
                MsgKind::Request => {
                    if item.state != "admitted" || item.cancel {
                        return Err(Error::Denied);
                    }
                    item.body.clone().ok_or(Error::Denied)?
                }
                MsgKind::Cancel => {
                    if !item.cancel || !item.attempted {
                        return Err(Error::Denied);
                    }
                    tuple(&skeleton(&item)?)?
                }
                MsgKind::Report => {
                    if item.state != "terminal" {
                        return Err(Error::Denied); // terminal BEFORE report
                    }
                    report_payload(&item)?
                }
            };
            if kind != MsgKind::Report
                && now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.deadline
            {
                return Err(Error::DeadlineExceeded);
            }
            (payload, link, item.deadline, corr)
        };
        let report = kind == MsgKind::Report;
        // Report's outer deadline is already origin/receiver-local. Never translate it twice.
        let clock_offset = if report { Some(0) } else { clock_offset };
        let fence = |s: &Self| -> Result<()> {
            if report {
                s.peering_authorize_disclosure(
                    &inbound_pin(&link, false),
                    &link.recv_actor,
                    link.recv_ticket.as_deref(),
                    private_claim(&link).as_ref(),
                    authority_current,
                )?;
            }
            Ok(())
        };
        fence(self)?;
        let route = build_route(&link, kind, &corr, deadline, &payload);
        let prepared = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let _receiver = work_admission::report_receiver(
                &tx,
                request,
                receiver,
                calibrated_report,
                now.unix_s,
            )?;
            if report && report_payload(&guard_item(&tx, role, request)?.0)? != payload {
                return Err(Error::Denied);
            }
            if report {
                disclose_request(&tx, &link, private_claim(&link).as_ref(), authority_current)?;
            }
            let prepared =
                crate::peering::prepare_outbound_in(&tx, peer_ready, route, clock_offset, false)?;
            tx.commit()?;
            prepared
        };
        let attempt = {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            let _receiver = work_admission::report_receiver(
                &tx,
                request,
                receiver,
                calibrated_report,
                now.unix_s,
            )?;
            let (item, link2) = guard_item(&tx, role, request)?;
            check_link_witness(&tx, &link2, None, now.unix_s)?;
            if report {
                disclose_request(
                    &tx,
                    &link2,
                    private_claim(&link2).as_ref(),
                    authority_current,
                )?;
            }
            let fenced = match kind {
                MsgKind::Request => item.state == "admitted" && !item.cancel,
                MsgKind::Cancel => item.cancel && item.attempted,
                MsgKind::Report => item.state == "terminal" && report_payload(&item)? == payload,
            };
            if !fenced
                || request_correlation::dispatch(&tx, role, request, kind)? != corr
                || (kind != MsgKind::Report
                    && now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.deadline)
            {
                return Err(Error::Denied);
            }
            if tx.execute(
                "INSERT INTO work_router_msgs(corr,role,request,kind,state,attempts) VALUES(?1,?2,?3,?4,'attempted',1)
                 ON CONFLICT(corr) DO UPDATE SET state='attempted', attempts=attempts+1
                 WHERE role=excluded.role AND request=excluded.request AND kind=excluded.kind",
                params![corr, role.as_str(), request, kind.as_str()],
            )? != 1 {
                return Err(Error::Conflict(0));
            }
            if kind == MsgKind::Request {
                tx.execute(
                    "UPDATE work_router_items SET attempted=1 WHERE role=?1 AND request=?2",
                    params![role.as_str(), request],
                )?;
            }
            let n: u32 = tx.query_row(
                "SELECT attempts FROM work_router_msgs WHERE corr=?1",
                [&corr],
                |r| r.get(0),
            )?;
            audit(
                &tx,
                json!({"method":"work_router.dispatch","role":role.as_str(),"request":request,
                       "kind":kind.as_str(),"attempt":n,"outcome":"attempted"}),
            )?;
            tx.commit()?;
            n
        };
        if let Err(e) = fence(self) {
            let tx = self
                .db
                .transaction_with_behavior(TransactionBehavior::Immediate)?;
            tx.execute(
                "UPDATE work_router_msgs SET state='prepared' WHERE corr=?1 AND state='attempted'",
                [&corr],
            )?;
            tx.commit()?;
            return Err(e);
        }
        Ok(Some((
            DispatchPlan {
                corr,
                kind,
                attempt,
                route: prepared.request,
            },
            deadline,
        )))
    }

    /// Check one retained attempt without polling transport. This provides no
    /// lease: use `work_router_poll_dispatch` to enclose the actual effect.
    pub fn work_router_check_dispatch(
        &mut self,
        role: WorkRole,
        request: &str,
        plan: &DispatchPlan,
        clock_offset: Option<i64>,
        now: &WorkClock,
    ) -> Result<()> {
        self.work_router_poll_dispatch(role, request, plan, clock_offset, || *now, || ())
    }

    /// Re-derive the exact attempt, shared Authority, link, kill latch, route,
    /// sending/disclosure policy under ONE IMMEDIATE writer and call `poll` ONCE
    /// before releasing it. Call only on bounded blocking execution. The callback
    /// must be one nonblocking poll, never a wait, SQL write or Store re-entry.
    /// Pending releases the writer; every later poll must enter here anew.
    /// This serializes local writers, not remote revocation or queued QUIC bytes.
    pub fn work_router_poll_dispatch<T>(
        &mut self,
        role: WorkRole,
        request: &str,
        plan: &DispatchPlan,
        clock_offset: Option<i64>,
        clock: impl Fn() -> WorkClock,
        poll: impl FnOnce() -> T,
    ) -> Result<T> {
        self.work_router_poll_dispatch_inner(role, request, plan, clock_offset, clock, poll, None)
    }

    /// Each poll holds original receiver/mapping and Store; Pending releases both.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn work_router_poll_dispatch_inner<T>(
        &mut self,
        role: WorkRole,
        request: &str,
        plan: &DispatchPlan,
        clock_offset: Option<i64>,
        clock: impl Fn() -> WorkClock,
        poll: impl FnOnce() -> T,
        service: Option<work_admission::Receiver<'_>>,
    ) -> Result<T> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let custody = work_admission::retained(&tx, request)?;
        let calibrated_report = role == WorkRole::Executor && plan.kind == MsgKind::Report;
        let now = clock();
        let runtime =
            work_admission::report_receiver(&tx, request, service, calibrated_report, now.unix_s)?;
        let kind = plan.kind;
        let clock_offset = if kind == MsgKind::Report {
            Some(0)
        } else {
            clock_offset
        };
        let (payload, link, deadline) = {
            let (item, link) = guard_item(&tx, role, request)?;
            // The generic peering driver has no current runtime/browser custody.
            // A retained completion is not a lease for later report transmission.
            if kind == MsgKind::Report && browser::guard(&tx, role, request)? {
                return Err(Error::Unavailable);
            }
            if custody.is_some() && item.cancel {
                return Err(Error::Denied);
            }
            check_link_witness(&tx, &link, None, now.unix_s)?;
            let corr = request_correlation::dispatch(&tx, role, request, kind)?;
            if corr != plan.corr {
                return Err(Error::Denied);
            }
            let (state, attempts): (String, u32) = tx
                .query_row(
                    "SELECT state,attempts FROM work_router_msgs WHERE corr=?1 AND role=?2",
                    params![corr, role.as_str()],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?
                .ok_or(Error::Denied)?;
            if state != "attempted" || attempts != plan.attempt {
                return Err(Error::Denied);
            }
            let payload = match kind {
                MsgKind::Request if item.state == "admitted" && !item.cancel => {
                    item.body.clone().ok_or(Error::Denied)?
                }
                MsgKind::Cancel if item.cancel => tuple(&skeleton(&item)?)?,
                MsgKind::Report if item.state == "terminal" => report_payload(&item)?,
                _ => return Err(Error::Denied),
            };
            if kind != MsgKind::Report
                && now.logical_us.ok_or(Error::DeadlineExceeded)? >= item.deadline
            {
                return Err(Error::DeadlineExceeded);
            }
            (payload, link, item.deadline)
        };
        // No independently committing Store or Authority method runs here.
        if kind == MsgKind::Report {
            crate::peering::authorize_disclosure_in(
                &tx,
                &inbound_pin(&link, false),
                &link.recv_actor,
                link.recv_ticket.as_deref(),
                private_claim(&link).as_ref(),
                true,
            )?;
        }
        let route = build_route(&link, kind, &plan.corr, deadline, &payload);
        // The retained row makes this re-prepare a pure re-check: kill latch,
        // bilateral link, exact route and sending policy are re-evaluated and
        // the identical retained bytes (deadline mapped once) are returned.
        let prepared = crate::peering::prepare_outbound_in(&tx, true, route, clock_offset, true)?;
        if prepared.request != plan.route {
            return Err(Error::Conflict(0));
        }
        // The checks can be expensive. Sample again after all SQL work and
        // refuse elapsed authority/deadline before the actual transport poll.
        let fresh = clock();
        check_link_witness(&tx, &link, None, fresh.unix_s)?;
        if kind != MsgKind::Report && fresh.logical_us.ok_or(Error::DeadlineExceeded)? >= deadline {
            return Err(Error::DeadlineExceeded);
        }
        if let Some(runtime) = &runtime {
            runtime
                .check_calibrated_work_peer(request, service.ok_or(Error::Denied)?.1)
                .map_err(|_| Error::Denied)?;
            runtime
                .check_calibrated_work(request)
                .map_err(|_| Error::DeadlineExceeded)?;
        }
        let result = poll();
        // Read/recheck only: roll back the zero-row writer fence (no audit or
        // authority extension is performed). The lock spans exactly the poll.
        drop(tx);
        Ok(result)
    }

    /// The first transport poll never happened (fence refused or the caller was
    /// cancelled before I/O): no byte left this host, so the attempt returns to
    /// `prepared` instead of the unknown-effect state. Never use after any poll.
    pub fn work_router_abort_unsent(&mut self, role: WorkRole, plan: &DispatchPlan) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let n = tx.execute(
            "UPDATE work_router_msgs SET state='prepared' WHERE corr=?1 AND role=?2 AND state='attempted' AND attempts=?3",
            params![plan.corr, role.as_str(), plan.attempt],
        )?;
        if n == 1 {
            audit(
                &tx,
                json!({"method":"work_router.dispatch.record","role":role.as_str(),"kind":plan.kind.as_str(),
                       "attempt":plan.attempt,"outcome":"unsent"}),
            )?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Record the transport outcome for the attempt returned by `begin_dispatch`.
    /// `None` (transport error / timeout / crash) is UNKNOWN receipt: the message
    /// stays resendable byte-identically; nothing is assumed delivered or lost.
    pub fn work_router_record_dispatch(
        &mut self,
        role: WorkRole,
        plan: &DispatchPlan,
        reply: Option<&Value>,
    ) -> Result<String> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (state, attempts, request): (String, u32, String) = tx
            .query_row(
                "SELECT state,attempts,request FROM work_router_msgs WHERE corr=?1 AND role=?2",
                params![plan.corr, role.as_str()],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
            )
            .optional()?
            .ok_or(Error::Denied)?;
        if state != "attempted" || attempts != plan.attempt {
            return Err(Error::Conflict(0));
        }
        let new_state = match reply {
            None => "unknown".to_owned(),
            Some(r) if r["correlation_id"] != plan.corr => "unknown".to_owned(),
            Some(r) if r["method"] == "peer.accepted" => "accepted".to_owned(),
            Some(r) if r["method"] == "peer.failure" => {
                let code = r["error"]["code"].as_str().unwrap_or("internal");
                if r["error"]["retryable"] == true {
                    "prepared".to_owned()
                } else {
                    // Definitive receiver refusal: nothing was admitted remotely.
                    if plan.kind == MsgKind::Request
                        && let Some(item) = load_item(&tx, role, &request)?
                        // Expiry or a retained terminal report may have won
                        // while the transport attempt was outstanding. Record
                        // the refusal metadata without replacing that terminal.
                        && item.terminal.is_none()
                    {
                        {
                            let code = if matches!(
                                code,
                                "unauthenticated"
                                    | "invalid_argument"
                                    | "unsupported_version"
                                    | "not_found"
                                    | "conflict"
                                    | "resource_exhausted"
                                    | "deadline_exceeded"
                                    | "permission_denied"
                            ) {
                                code
                            } else {
                                "unavailable"
                            };
                            let rep = failed_report(&skeleton(&item)?, code, code, false)?;
                            set_terminal(&tx, role, &request, &rep, false)?;
                        }
                    }
                    "refused".to_owned()
                }
            }
            Some(_) => "unknown".to_owned(),
        };
        tx.execute(
            "UPDATE work_router_msgs SET state=?2 WHERE corr=?1",
            params![plan.corr, new_state],
        )?;
        if new_state == "accepted" {
            let next = match plan.kind {
                MsgKind::Request => Some(("accepted", "admitted")),
                MsgKind::Report => Some(("returned", "terminal")),
                MsgKind::Cancel => None,
            };
            if let Some((to, from)) = next {
                tx.execute(
                    "UPDATE work_router_items SET state=?3 WHERE role=?1 AND request=?2 AND state=?4",
                    params![role.as_str(), request, to, from],
                )?;
            }
        }
        audit(
            &tx,
            json!({"method":"work_router.dispatch.record","role":role.as_str(),"request":request,
                   "kind":plan.kind.as_str(),"attempt":plan.attempt,"outcome":new_state}),
        )?;
        tx.commit()?;
        Ok(new_state)
    }
}

pub(super) fn msg_state(
    tx: &Transaction<'_>,
    corr: &str,
    role: WorkRole,
    request: &str,
    kind: MsgKind,
) -> Result<Option<String>> {
    let saved: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT state,role,request,kind FROM work_router_msgs WHERE corr=?1",
            [corr],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    match saved {
        Some((state, r, id, k)) if r == role.as_str() && id == request && k == kind.as_str() => {
            Ok(Some(state))
        }
        Some(_) => Err(Error::Conflict(0)),
        None => Ok(None),
    }
}
