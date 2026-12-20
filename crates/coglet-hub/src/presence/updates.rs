//! Durable presence updates operations.
use super::*;

impl Store {
    /// Execute `presence.set` atomically: CAS revision check, exact + attention
    /// grant check, membership/uniqueness/disjointness/cap check, idempotent
    /// receipt retention, and durable `presence.changed` outbox fanout.
    pub fn presence_set(
        &mut self,
        correlation_id: &str,
        params: &Value,
        actor: &str,
        ticket: Option<&str>,
    ) -> Result<Value> {
        if !valid("correlation-id", &json!(correlation_id)) || !valid("presence-set-params", params)
        {
            return Err(Error::Invalid);
        }
        check_reason_utf8(params)?;
        let cogent = params["cogent"].as_str().ok_or(Error::Invalid)?;
        let digest = intent_digest("presence.set", params, actor, ticket)?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;

        // Admission and application both recheck current authority.
        if !has_grant(&tx, cogent, actor, ticket, "presence.set")? {
            return Err(Error::Denied);
        }
        let touches_attention = params.get("attention").is_some() || params.get("limit").is_some();
        if touches_attention && !has_grant(&tx, cogent, actor, ticket, "presence.attention")? {
            return Err(Error::Denied);
        }

        // Exact-ID idempotent retry or conflicting reuse.
        let prior: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT method, intent_digest, actor, ticket, result_json FROM presence_receipts WHERE correlation_id=?1",
                [correlation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((old_method, old_digest, old_actor, old_ticket, result_json)) = prior {
            return if old_method == "presence.set"
                && old_digest == digest
                && old_actor == actor
                && old_ticket == ticket.unwrap_or("")
            {
                Ok(serde_json::from_str(&result_json)?)
            } else {
                Err(Error::Conflict(state.revision))
            };
        }

        let base = params["base"].as_u64().ok_or(Error::Invalid)?;
        if base != state.revision {
            return Err(Error::Conflict(state.revision));
        }

        let members = load_members(&tx, cogent)?;
        let add_arr = params["add"].as_array().ok_or(Error::Invalid)?;
        let remove_arr = params["remove"].as_array().ok_or(Error::Invalid)?;
        let mut add_set = BTreeSet::new();
        for item in add_arr {
            let id = item.as_str().ok_or(Error::Invalid)?.to_owned();
            if !add_set.insert(id.clone()) || !members.contains_key(&id) {
                return Err(Error::Invalid);
            }
        }
        let mut remove_set = BTreeSet::new();
        for item in remove_arr {
            let id = item.as_str().ok_or(Error::Invalid)?.to_owned();
            if !remove_set.insert(id.clone()) || add_set.contains(&id) || !members.contains_key(&id)
            {
                return Err(Error::Invalid);
            }
        }

        let next_attention = params
            .get("attention")
            .and_then(Value::as_str)
            .unwrap_or(&state.attention)
            .to_owned();
        if !members.contains_key(&next_attention) {
            return Err(Error::Invalid);
        }
        let next_limit = match params.get("limit") {
            Some(v) => {
                u8::try_from(v.as_u64().ok_or(Error::Invalid)?).map_err(|_| Error::Invalid)?
            }
            None => state.limit,
        };

        let old_present_set: BTreeSet<String> = state.present.iter().cloned().collect();
        let mut next_present_set: BTreeSet<String> =
            old_present_set.difference(&remove_set).cloned().collect();
        for id in &add_set {
            next_present_set.insert(id.clone());
        }
        if next_present_set.contains(&next_attention)
            || next_present_set.len() > usize::from(next_limit)
        {
            return Err(Error::Invalid);
        }
        let next_present: Vec<String> = next_present_set.iter().cloned().collect();

        let changed = next_present != state.present
            || next_attention != state.attention
            || next_limit != state.limit;

        let next_state = if changed {
            let next_revision = state.revision.checked_add(1).ok_or(Error::Full)?;
            let updated = CogentState {
                attention: next_attention.clone(),
                present: next_present,
                limit: next_limit,
                revision: next_revision,
                ..state.clone()
            };
            tx.execute(
                "UPDATE presence_state SET attention=?2, present_json=?3, limit_cap=?4, revision=?5 WHERE cogent=?1",
                params![
                    cogent,
                    updated.attention,
                    serde_json::to_string(&updated.present)?,
                    i64::from(updated.limit),
                    updated.revision.to_string(),
                ],
            )?;
            let mut entering: BTreeSet<String> = next_present_set
                .difference(&old_present_set)
                .cloned()
                .collect();
            let mut leaving: BTreeSet<String> = old_present_set
                .difference(&next_present_set)
                .cloned()
                .collect();
            if updated.attention != state.attention {
                entering.insert(updated.attention.clone());
                leaving.insert(state.attention.clone());
            }
            enqueue_presence_changed(&tx, &updated, &members, &entering, &leaving)?;
            updated
        } else {
            state
        };

        let result = next_state.as_value();
        tx.execute(
            "INSERT INTO presence_receipts(correlation_id, method, intent_digest, actor, ticket, result_json)
             VALUES(?1, 'presence.set', ?2, ?3, ?4, ?5)",
            params![
                correlation_id,
                digest,
                actor,
                ticket.unwrap_or(""),
                serde_json::to_string(&result)?,
            ],
        )?;
        audit(
            &tx,
            json!({
                "method": "presence.set",
                "cogent": cogent,
                "correlation_id": correlation_id,
                "actor": actor,
                "revision": next_state.revision,
                "changed": changed,
                "outcome": "applied",
            }),
        )?;
        tx.commit()?;
        Ok(result)
    }

    /// Execute `presence.request` atomically:
    /// - verifies runtime-stamped `authenticated_source == params.coglet`
    /// - verifies UTF-8 byte bound (`1..=1024`)
    /// - checks idempotent receipt BEFORE consuming a second rate slot
    /// - enforces 60,000 ms durable monotonic rate limit (exact boundary admitted)
    /// - checks outbox capacity BEFORE consuming rate timestamp
    /// - forwards immediately to current `attention` via durable outbox
    pub fn presence_request(
        &mut self,
        correlation_id: &str,
        params: &Value,
        actor: &str,
        ticket: Option<&str>,
        authenticated_source: &str,
        sample: Option<&MonotonicSample>,
    ) -> Result<Value> {
        if !valid("correlation-id", &json!(correlation_id))
            || !valid("presence-request-params", params)
        {
            return Err(Error::Invalid);
        }
        check_reason_utf8(params)?;
        let cogent = params["cogent"].as_str().ok_or(Error::Invalid)?;
        let claimed = params["coglet"].as_str().ok_or(Error::Invalid)?;
        let digest = intent_digest("presence.request", params, actor, ticket)?;

        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;

        if !has_grant(&tx, cogent, actor, ticket, "presence.request")?
            || claimed != authenticated_source
            || !members.contains_key(authenticated_source)
        {
            return Err(Error::Denied);
        }

        // Exact-ID retry returns saved {} without consuming a second rate slot
        // or creating another forward.
        let prior: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT method, intent_digest, actor, ticket, result_json FROM presence_receipts WHERE correlation_id=?1",
                [correlation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((old_method, old_digest, old_actor, old_ticket, result_json)) = prior {
            return if old_method == "presence.request"
                && old_digest == digest
                && old_actor == actor
                && old_ticket == ticket.unwrap_or("")
            {
                Ok(serde_json::from_str(&result_json)?)
            } else {
                Err(Error::Conflict(0))
            };
        }

        let now_ms = advance_clock(&tx, sample)?;
        let last_ms: Option<u64> = tx
            .query_row(
                "SELECT last_request_ms FROM presence_requests_rate WHERE cogent=?1 AND coglet=?2",
                params![cogent, authenticated_source],
                |r| r.get::<_, String>(0),
            )
            .optional()?
            .as_deref()
            .map(parse_u64)
            .transpose()?;
        if let Some(prev) = last_ms
            && now_ms.saturating_sub(prev) < REQUEST_RATE_LIMIT_MS
        {
            return Err(Error::Full);
        }

        // Missing capacity returns resource_exhausted WITHOUT consuming timestamp.
        if outbox_len(&tx, cogent)? + 1 > state.outbox_capacity {
            return Err(Error::Full);
        }

        let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;
        let (order, forward_id) =
            next_notification_id(&tx, "presence.request.forward", correlation_id)?;
        let mut context = json!({"actor": actor});
        if let Some(t) = ticket {
            context["ticket"] = json!(t);
        }
        let forward_request = json!({
            "method": "presence.request",
            "target": Value::Null,
            "correlation_id": forward_id,
            "timeout_ms": 5000,
            "params": params,
            "context": context,
        });
        if !valid("presence-request-request", &forward_request) {
            return Err(Error::Invalid);
        }
        let cbor_bytes = encode(&forward_request).map_err(|_| Error::Invalid)?;
        if cbor_bytes.len() > MAX_FRAME {
            return Err(Error::Full);
        }
        let entry = PresenceOutboxEntry {
            id: forward_id.clone(),
            cogent: cogent.to_owned(),
            method: "presence.request".into(),
            recipient_device: attention_device.clone(),
            recipient_coglet: Some(state.attention.clone()),
            request: forward_request,
            cbor_bytes,
        };
        insert_outbox(&tx, &entry, order)?;

        tx.execute(
            "INSERT INTO presence_requests_rate(cogent, coglet, last_request_ms)
             VALUES(?1, ?2, ?3)
             ON CONFLICT(cogent, coglet) DO UPDATE SET last_request_ms=excluded.last_request_ms",
            params![cogent, authenticated_source, now_ms.to_string()],
        )?;
        let result = json!({});
        tx.execute(
            "INSERT INTO presence_receipts(correlation_id, method, intent_digest, actor, ticket, result_json)
             VALUES(?1, 'presence.request', ?2, ?3, ?4, '{}')",
            params![correlation_id, digest, actor, ticket.unwrap_or("")],
        )?;
        audit(
            &tx,
            json!({
                "method": "presence.request",
                "cogent": cogent,
                "coglet": authenticated_source,
                "correlation_id": correlation_id,
                "forward_id": forward_id,
                "urgency": params["urgency"],
                "outcome": "forwarded",
            }),
        )?;
        tx.commit()?;
        Ok(result)
    }
}
