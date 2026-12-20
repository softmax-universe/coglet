//! Incoming action cancellation and recovery capacity checks share the WAL.
use super::*;

impl RuntimeService {
    // The ABI journal remains the guest's authentic emission. Only its adapter
    // publication is refused; commit the ordinary deterministic rejection in
    // the same host frame, rather than poisoning an already-entered guest turn.
    pub(in crate::execution) fn reject_receiver_guest_collision(
        next: &mut ServiceState,
        action: &Value,
    ) -> Result<()> {
        if !Self::receiver_action_id_reserved(
            next,
            action["id"].as_str().ok_or("missing action ID")?,
        ) {
            return Ok(());
        }
        let now = next.runtime.time;
        let payload = json!({"id":action["id"],"correlation_id":action["correlation_id"],"accepted":false,
            "error":{"code":"conflict","message":"Action ID reserved by router receiver","retryable":false}});
        let event = json!({"source":action["coglet"],"kind":"runtime.action_rejected",
            "seq":next.runtime.next_source_seq,"logical_time":now,"payload":payload,
            "correlation_id":action["correlation_id"]});
        Self::stage_terminal(next, event, now)
    }

    pub(in crate::execution) fn stage_incoming_action_cancel(
        &self,
        id: &str,
        actor: &str,
        ticket: Option<&str>,
    ) -> Result<Option<(ServiceState, Value)>> {
        let canonical = self
            .state
            .receiver
            .incoming_action_aliases
            .get(id)
            .map(String::as_str)
            .unwrap_or(id);
        let Some(saved) = self.state.receiver.incoming_actions.get(canonical) else {
            return Ok(None);
        };
        let scope = receiver_scope(&saved.request);
        if scope.actor != actor || scope.ticket.as_deref() != ticket {
            return Err("not_found".into());
        }
        if saved.receipt["state"] != "queued" || saved.dispatch.is_some() {
            return Err("conflict".into());
        }
        let mut next = self.state.clone();
        Self::cancel_incoming_row(
            next.receiver.incoming_actions.get_mut(canonical).unwrap(),
            canonical,
        );
        Ok(Some((next, mutation_receipt(id, "cancelled", None, None))))
    }

    fn cancel_incoming_row(row: &mut IncomingAction, id: &str) {
        let action = &row.request["params"]["action"];
        row.accept = Some(
            json!({"id":action["id"],"correlation_id":action["correlation_id"],
            "accepted":false,"error":{"code":"cancelled","message":"Runtime cancelled before adapter dispatch","retryable":false}}),
        );
        row.receipt = mutation_receipt(id, "cancelled", None, None);
    }

    pub(in crate::execution) fn cancel_undispatched_incoming(next: &mut ServiceState) {
        for (id, row) in &mut next.receiver.incoming_actions {
            if let Some(dispatch) = &mut row.dispatch {
                dispatch.stopped = true;
            }
            if row.dispatch.is_none() && row.receipt["state"] == "queued" {
                Self::cancel_incoming_row(row, id);
            }
        }
    }

    // Bound retained action state AND worst-case remaining adapter evidence.
    // Common accept/outcome frames each fit SURFACE_MAX_FRAME; both the row and
    // event/dispatch projection retain copies. Reserve before any effect.
    pub(in crate::execution) fn incoming_capacity(state: &ServiceState) -> Result<()> {
        let receiver = &state.receiver;
        let mut bytes = cbor(&json!({"incoming":receiver.incoming_actions,
            "aliases":receiver.incoming_action_aliases,"rejected":receiver.rejected_actions,
            "events":receiver.action_events}))?
        .len();
        for row in receiver
            .incoming_actions
            .values()
            .filter(|r| r.receipt["state"] == "queued")
        {
            let reserve = if let Some(dispatch) = &row.dispatch {
                usize::from(dispatch.accept.is_none()) * 2 * crate::SURFACE_MAX_FRAME
                    + usize::from(dispatch.outcome.is_none()) * 2 * crate::SURFACE_MAX_FRAME
                    + 4096
            } else {
                4 * crate::SURFACE_MAX_FRAME + 3 * cbor(&row.request)?.len() + 4096
            };
            bytes = bytes.checked_add(reserve).ok_or("resource_exhausted")?;
        }
        if bytes > 32 * 1024 * 1024 {
            return Err("resource_exhausted".into());
        }
        Ok(())
    }

    pub(in crate::execution) fn validate_incoming_pending(state: &ServiceState) -> Result<()> {
        let mut count = 0usize;
        let mut bytes = 0usize;
        for row in state
            .receiver
            .incoming_actions
            .values()
            .filter(|r| r.receipt["state"] == "queued")
        {
            count = count.checked_add(1).ok_or("invalid incoming count")?;
            bytes = bytes
                .checked_add(cbor(&row.request)?.len())
                .ok_or("invalid incoming bytes")?;
        }
        if count > PENDING_LIMIT || bytes > PENDING_BYTES {
            return Err("invalid recovered incoming pending bounds".into());
        }
        Ok(())
    }
}
