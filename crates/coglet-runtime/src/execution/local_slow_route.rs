//! Trusted-local router delivery of committed concierge routes.
use super::*;

pub(super) fn inbox_identity(method: &str, target: &Value, original: &Value) -> Result<String> {
    Ok(digest(&cbor(&json!([method, target, original]))?)[..32].to_owned())
}

impl RuntimeService {
    pub(super) fn dispatch_snapshot(&self) -> &Runtime {
        self.state
            .staged_boundary
            .as_ref()
            .map_or(&self.state.runtime, |s| &s.runtime)
    }

    /// Trusted local router dispatch for a provisioned Fast/Slow pair.
    /// The host owns both coordinators and supplies its router actor and the
    /// current source clock. Handle one committed route in producer order.
    /// True means the route was delivered or its expired intent was rejected.
    pub fn dispatch_local_slow_route(
        &mut self,
        slow: &mut Self,
        router: &str,
        now: u64,
    ) -> Result<bool> {
        self.require_deliverable()?;
        slow.require_deliverable()?;
        self.refuse_unjoined_work()?;
        slow.refuse_unjoined_work()?;
        let source = self.dispatch_snapshot();
        let target = slow.dispatch_snapshot();
        let Some(action) = self
            .state
            .dispatch_order
            .iter()
            .filter_map(|id| source.pending_actions.get(id))
            .find(|action| {
                action["capability"] == "slow.route" && action["args"]["reason"] == "concierge"
            })
        else {
            return Ok(false);
        };
        let id = action["id"].as_str().ok_or("missing route action ID")?;
        if action["coglet"] != source.manifest["id"]
            || action["coglet"] == target.manifest["id"]
            || self.state.dispatches.contains_key(id)
        {
            return Err("permission_denied: not a local concierge route".into());
        }
        #[cfg(feature = "device")]
        if Self::receiver_action_id_reserved(&self.state, id) {
            return Err("permission_denied: receiver action ID reserved".into());
        }
        let original = json!([action["coglet"], id]);
        let identity = inbox_identity("hub.inbox", &target.manifest["id"], &original)?;
        let rows = crate::boundary::inbox_shared(&target.files, target.contract_profile)?;
        let existing = rows.iter().find(|row| row["id"] == identity);
        if let Some(row) = existing {
            let event = &row["event"];
            if event["source"] != action["coglet"]
                || event["kind"] != "slow.route"
                || event["correlation_id"] != action["correlation_id"]
                || event["payload"] != action["args"]
            {
                return Err("conflicting local route delivery".into());
            }
        } else if action["deadline"]
            .as_u64()
            .is_none_or(|deadline| now >= deadline)
        {
            self.reject_action(&action.clone(), now, "deadline_exceeded")?;
            return Ok(true);
        }
        let forwarded = if let Some(scope) = &self.task_scope {
            scope
                .check_active()
                .map_err(|e| format!("task scope: {e:?}"))?;
            if let Some(target_scope) = &slow.task_scope {
                if !target_scope
                    .is_attenuation_of(scope)
                    .map_err(|e| format!("task scope: {e:?}"))?
                {
                    return Err("task scope forwarding attenuation conflict".into());
                }
                None
            } else {
                Some(
                    scope
                        .child(
                            target.manifest["id"]
                                .as_str()
                                .ok_or("target identity")?
                                .into(),
                            scope.envelope().scopes.clone(),
                            scope.envelope().budget.clone(),
                        )
                        .map_err(|e| format!("task scope: {e:?}"))?,
                )
            }
        } else {
            None
        };
        let target_time = target.time;
        // Establish custody before publishing executable work. Cancellation may
        // refuse attachment, but must never leave a committed unscoped inbox.
        if let Some(scope) = forwarded {
            slow.attach_task_scope(scope)?;
        }
        // Stamped under the service lock; see `stage_inbox`.
        let now = now.max(self.state.runtime.time);
        let mut origin = self.state.clone();
        let terminal = json!({"source":action["coglet"],"kind":"action.outcome",
            "seq":source.next_source_seq,"logical_time":now,"correlation_id":action["correlation_id"],
            "payload":{"id":id,"correlation_id":action["correlation_id"],"status":"succeeded","result":{}}});
        Self::stage_terminal(&mut origin, terminal, now)?;
        // Append first. If the source commit fails, retry reconciles against the
        // target's original inbox row, including after either coordinator reopens.
        if existing.is_none() {
            let mut destination = slow.state.clone();
            let event = json!({"source":action["coglet"],"kind":"slow.route","seq":rows.len(),
                "logical_time":target_time,"correlation_id":action["correlation_id"],"payload":action["args"]});
            Self::stage_inbox(
                &mut destination,
                event,
                target_time,
                "hub.inbox",
                router,
                &original,
            )?;
            slow.commit_dispatch(destination)?;
        }
        self.commit_dispatch(origin)?;
        Ok(true)
    }
}
