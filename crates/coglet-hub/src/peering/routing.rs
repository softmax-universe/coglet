//! Peering routing operations in the owning Store.
use super::*;

impl Store {
    /// Sender-side outbound preparation:
    /// - Fails closed if peer link is offline/not enrolled or locally killed
    ///   (NO automatic offline cross-router queue!).
    /// - Maps deadline ONCE to receiver runtime epoch before retention.
    /// - Persists exact canonical CBOR bytes BEFORE first send.
    /// - Identical retry returns exact retained bytes without remapping deadline.
    pub fn peering_prepare_outbound_route(
        &mut self,
        peer_online_and_enrolled: bool,
        request: Value,
        receiver_clock_offset: Option<i64>,
    ) -> Result<PreparedPeerRoute> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if request["capability"] == "intent.report" {
            let id = request["payload"]["request"]
                .as_str()
                .ok_or(Error::Invalid)?;
            crate::work_router::work_admission::refuse_generic_report(&tx, id)?;
        }
        let prepared = prepare_outbound_in(
            &tx,
            peer_online_and_enrolled,
            request,
            receiver_clock_offset,
            false,
        )?;
        tx.commit()?;
        Ok(prepared)
    }

    /// Receiver-side atomic admission of one `peer.route` request.
    ///
    /// Evaluates EVERY ADR-0046 invariant (mutual enrollment, transport identity,
    /// bilateral link pin, exact 1-hop route, origin attestation binding, local
    /// kill latch, authority currency, receiver-logical deadline, 4-layer
    /// authority intersection, capability payload catalog, retained ADR-0038
    /// private classification/owner/epoch gate, and bounded inbox/tombstone
    /// capacity), then atomically commits inbox admission + permanent text-free
    /// dedup tombstone + metadata-only audit.
    pub fn peering_admit_route(
        &mut self,
        input: &RouteAdmissionInput,
        request: &Value,
    ) -> Result<Value> {
        validate_peering("peer-route", request).map_err(|_| Error::Invalid)?;
        let canonical = encode(request).map_err(|_| Error::Invalid)?;
        if canonical.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let req_digest = hex::encode(Sha256::digest(&canonical));

        let corr = request["correlation_id"].as_str().ok_or(Error::Invalid)?;
        let household = request["household"].as_str().ok_or(Error::Invalid)?;
        let sender = request["sender"].as_str().ok_or(Error::Invalid)?;
        let receiver = request["receiver"].as_str().ok_or(Error::Invalid)?;
        let origin = request["origin"].as_str().ok_or(Error::Invalid)?;
        let target = request["target"].as_str().ok_or(Error::Invalid)?;
        let actor = request["actor"].as_str().ok_or(Error::Invalid)?;
        let ticket = request.get("ticket").and_then(Value::as_str);
        let capability = request["capability"].as_str().ok_or(Error::Invalid)?;
        let deadline = request["deadline"].as_u64().ok_or(Error::Invalid)?;

        // 1. Transport mutual enrollment & identity binding.
        if !input.mutual_enrollment
            || input.transport_peer_hub != sender
            || input.local_router_hub != receiver
            || sender == receiver
        {
            return Err(Error::Unauthenticated);
        }

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        // 2. Bilateral link pin & attending check.
        let attending: Option<String> = tx
            .query_row(
                "SELECT attending FROM peering_links
                 WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1",
                params![household, receiver, sender],
                |r| r.get(0),
            )
            .optional()?;
        let attending = attending.ok_or(Error::Denied)?;
        if attending != sender && attending != receiver {
            return Err(Error::Denied);
        }

        // 3. Exact origin attestation binding (never trust asserted strings).
        let origin_ok: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_origin_bindings
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4 AND active=1)",
            params![sender, origin, actor, ticket.unwrap_or("")],
            |r| r.get(0),
        )?;
        if !origin_ok {
            return Err(Error::Denied);
        }

        // 4. Exact 1-hop route pin.
        let route_ok: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_routes
             WHERE household=?1 AND sender=?2 AND receiver=?3 AND origin=?4 AND target=?5 AND capability=?6 AND active=1)",
            params![household, sender, receiver, origin, target, capability],
            |r| r.get(0),
        )?;
        if !route_ok {
            return Err(Error::Denied);
        }

        // 5. Local kill latch & authority currency.
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed || !input.authority_current {
            return Err(Error::Denied);
        }

        // 6. Receiver-logical deadline (missing clock map or now >= deadline fails).
        let now = input.receiver_logical_now.ok_or(Error::DeadlineExceeded)?;
        if deadline == 0 || now >= deadline {
            return Err(Error::DeadlineExceeded);
        }

        // 7. Strict 4-layer authority intersection.
        check_four_layer_intersection(&tx, capability, kill_gen)?;

        // 8. Selected capability payload validation.
        if capability.starts_with("intent.") {
            crate::work_router::validate_peering_intent(&tx, request, false)?;
        } else {
            validate_capability_payload(capability, &request["payload"])?;
        }

        // 9. Retained ADR-0038 private observation classification & owner gate.
        let rkey = route_key(household, sender, receiver, origin, target, capability);
        check_private_gate(&tx, &rkey, actor, target, request.get("private"))?;

        // 10. Check permanent text-free dedup receipt AFTER current disclosure
        // authority has been verified (revoked callers never learn cached receipts).
        let existing: Option<(String, String, String, String)> = tx
            .query_row(
                "SELECT request_digest, actor, ticket, target FROM peering_receipts
                 WHERE sender=?1 AND origin=?2 AND correlation_id=?3",
                params![sender, origin, corr],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
            )
            .optional()?;
        if let Some((old_digest, old_actor, old_ticket, old_target)) = existing {
            return if old_digest == req_digest
                && old_actor == actor
                && old_ticket == ticket.unwrap_or("")
                && old_target == target
            {
                Ok(peer_accepted(corr))
            } else {
                Err(Error::Conflict(0))
            };
        }

        // 11. Bound pending inbox, retained bytes, and permanent receipt capacity
        // BEFORE admission (never evict dedup tombstones!).
        let pending_count: i64 =
            tx.query_row("SELECT count(*) FROM peering_inbox", [], |r| r.get(0))?;
        let pending_bytes: i64 = tx.query_row(
            "SELECT COALESCE(SUM(cbor_len), 0) FROM peering_inbox",
            [],
            |r| r.get(0),
        )?;
        let tombstone_count: i64 =
            tx.query_row("SELECT count(*) FROM peering_receipts", [], |r| r.get(0))?;
        if (pending_count as usize) >= input.limits.max_pending_inbox
            || (pending_bytes as usize)
                .checked_add(canonical.len())
                .is_none_or(|b| b > input.limits.max_inbox_bytes)
            || (tombstone_count as usize) >= input.limits.max_receipt_tombstones
        {
            return Err(Error::Full);
        }

        // 12. Atomic commit: inbox admission + text-free dedup tombstone +
        // metadata-only audit (NO private payload in audit or tombstone!).
        let private_json = request
            .get("private")
            .map(serde_json::to_string)
            .transpose()?;
        tx.execute(
            "INSERT INTO peering_inbox(sender, origin, correlation_id, household, receiver, capability, target, actor, ticket, payload_json, private_json, cbor_len)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12)",
            params![
                sender,
                origin,
                corr,
                household,
                receiver,
                capability,
                target,
                actor,
                ticket.unwrap_or(""),
                serde_json::to_string(&request["payload"])?,
                private_json,
                canonical.len() as i64,
            ],
        )?;
        tx.execute(
            "INSERT INTO peering_receipts(sender, origin, correlation_id, request_digest, actor, ticket, target)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                sender,
                origin,
                corr,
                req_digest,
                actor,
                ticket.unwrap_or(""),
                target,
            ],
        )?;
        audit(
            &tx,
            json!({
                "method": "peer.route",
                "correlation_id": corr,
                "household": household,
                "sender": sender,
                "receiver": receiver,
                "origin": origin,
                "target": target,
                "capability": capability,
                "private": request.get("private").is_some(),
                "outcome": "admitted",
            }),
        )?;
        tx.commit()?;
        Ok(peer_accepted(corr))
    }

    /// Re-verify ALL authoritative local state at dequeue / execution /
    /// disclosure boundary (including after blocked I/O). Revocation, kill,
    /// or private-source fencing immediately refuses without disclosing.
    pub fn peering_dequeue_authorized(
        &mut self,
        authority_current: bool,
    ) -> Result<Option<PeerInboxItem>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let row = tx
            .query_row(
                "SELECT id, sender, origin, correlation_id, household, receiver, capability, target, actor, ticket, payload_json, private_json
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
                        r.get::<_, Option<String>>(11)?,
                    ))
                },
            )
            .optional()?;
        let Some((
            id,
            sender,
            origin,
            correlation_id,
            household,
            receiver,
            capability,
            target,
            actor,
            ticket,
            payload_json,
            private_json,
        )) = row
        else {
            return Ok(None);
        };

        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed || !authority_current {
            return Err(Error::Denied);
        }
        let link_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_links
             WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1)",
            params![household, receiver, sender],
            |r| r.get(0),
        )?;
        let route_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_routes
             WHERE household=?1 AND sender=?2 AND receiver=?3 AND origin=?4 AND target=?5 AND capability=?6 AND active=1)",
            params![household, sender, receiver, origin, target, capability],
            |r| r.get(0),
        )?;
        let origin_active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM peering_origin_bindings
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4 AND active=1)",
            params![sender, origin, actor, ticket],
            |r| r.get(0),
        )?;
        if !link_active || !route_active || !origin_active {
            return Err(Error::Denied);
        }
        check_four_layer_intersection(&tx, &capability, kill_gen)?;
        let private_val: Option<Value> = private_json
            .as_deref()
            .map(serde_json::from_str)
            .transpose()?;
        let rkey = route_key(
            &household,
            &sender,
            &receiver,
            &origin,
            &target,
            &capability,
        );
        check_private_gate(&tx, &rkey, &actor, &target, private_val.as_ref())?;

        tx.execute("DELETE FROM peering_inbox WHERE id=?1", [id])?;
        tx.commit()?;
        Ok(Some(PeerInboxItem {
            id,
            sender,
            origin,
            correlation_id,
            capability,
            target,
            actor,
            ticket: (!ticket.is_empty()).then_some(ticket),
            payload: serde_json::from_str(&payload_json)?,
            private_meta: private_val,
        }))
    }

    /// Re-verify current disclosure authority before emitting any reply/result
    /// for a previously admitted route (e.g. after blocked I/O).
    pub fn peering_authorize_disclosure(
        &self,
        route: &PeerRoutePin,
        actor: &str,
        ticket: Option<&str>,
        private_meta: Option<&Value>,
        authority_current: bool,
    ) -> Result<()> {
        let tx = self.db.unchecked_transaction()?;
        authorize_disclosure_in(&tx, route, actor, ticket, private_meta, authority_current)
    }
}
