//! Durable presence delivery operations.
use super::*;

impl Store {
    /// Record an authenticated call originated by the cogent's CURRENT attention
    /// to `sender` with `correlation_id`. Only retained authenticated calls
    /// permit correlated answers and follow-up updates to bypass holds.
    pub fn presence_record_attention_call(
        &mut self,
        cogent: &str,
        sender: &str,
        correlation_id: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("coglet-id", &json!(sender))
            || !valid("correlation-id", &json!(correlation_id))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        if !members.contains_key(sender) {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT OR IGNORE INTO presence_calls(cogent, origin_attention, sender, correlation_id)
             VALUES(?1, ?2, ?3, ?4)",
            params![cogent, state.attention, sender, correlation_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Retire a previously recorded call by its ORIGINAL `origin_attention`
    /// identity (not today's attention), so handoff-then-return cannot resurrect
    /// a retired or revoked call.
    pub fn presence_end_attention_call(
        &mut self,
        cogent: &str,
        origin_attention: &str,
        sender: &str,
        correlation_id: &str,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM presence_calls WHERE cogent=?1 AND origin_attention=?2 AND sender=?3 AND correlation_id=?4",
            params![cogent, origin_attention, sender, correlation_id],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Route an inbox delivery from `sender` addressed to `target` under ADR-0045
    /// holding, correlation bypass, per-record byte cap, hold-byte budget,
    /// 10s early check-in boundary, and counted oldest-drop rules.
    pub fn presence_route_message(
        &mut self,
        cogent: &str,
        sender: &str,
        target: &str,
        delivery: Value,
        status_provider: impl FnOnce(&str) -> Option<Value>,
        sample: Option<&MonotonicSample>,
    ) -> Result<MessageRouteOutcome> {
        if !valid("hub-inbox-delivery", &delivery)
            || !valid("coglet-id", &json!(sender))
            || !valid("coglet-id", &json!(target))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        let now_ms = advance_clock(&tx, sample)?;

        if !members.contains_key(sender)
            || delivery["sender"].as_str() != Some(sender)
            || delivery["event"]["source"].as_str() != Some(sender)
        {
            return Err(Error::Denied);
        }

        let correlation_id = delivery["event"]["correlation_id"]
            .as_str()
            .ok_or(Error::Invalid)?;
        let has_authenticated_call: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM presence_calls WHERE cogent=?1 AND origin_attention=?2 AND sender=?3 AND correlation_id=?4)",
            params![cogent, target, sender, correlation_id],
            |r| r.get(0),
        )?;

        if target != state.attention
            || sender == target
            || state.present.iter().any(|p| p == sender)
            || has_authenticated_call
        {
            tx.commit()?;
            return Ok(MessageRouteOutcome::DeliveredImmediately(delivery));
        }

        // Absent coglet unsolicited message addressed to attention -> hold path.
        let cbor_bytes = encode(&delivery).map_err(|_| Error::Invalid)?;
        if cbor_bytes.len() > MAX_HELD_RECORD_BYTES {
            return Err(Error::Full);
        }

        let holds = load_holds(&tx, cogent, sender)?;
        let (dropped, last_early_ms, last_check_in_ms) = load_hold_meta(&tx, cogent, sender)?;
        let total_bytes = total_held_bytes(&tx, cogent)?;
        let hold_cap = state.hold_cap;

        let early_eligible = holds.len() >= hold_cap - 1
            && last_early_ms
                .is_none_or(|prev| now_ms.saturating_sub(prev) >= EARLY_CHECK_IN_INTERVAL_MS);

        if early_eligible {
            let status_val = status_provider(sender);
            let status = validate_check_in_status(status_val.as_ref())?;
            let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;

            if holds.len() == hold_cap {
                // Already full from earlier rate-limited period: drain old 64
                // first and retain the incoming message for the next batch
                // (never emit 65 entries in a single check-in).
                let old_bytes: usize = holds.iter().map(|(_, len, _)| *len).sum();
                if total_bytes
                    .saturating_sub(old_bytes)
                    .checked_add(cbor_bytes.len())
                    .is_none_or(|b| b > state.max_held_bytes)
                {
                    return Err(Error::Full);
                }
                let held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
                let entries = build_and_enqueue_check_in(
                    &tx,
                    &state,
                    attention_device,
                    sender,
                    status,
                    &held_values,
                    dropped,
                )?;
                tx.execute(
                    "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
                    params![cogent, sender],
                )?;
                tx.execute(
                    "INSERT INTO presence_holds(cogent, coglet, cbor_bytes, delivery_json) VALUES(?1, ?2, ?3, ?4)",
                    params![cogent, sender, cbor_bytes, serde_json::to_string(&delivery)?],
                )?;
                save_hold_meta(&tx, cogent, sender, 0, Some(now_ms), Some(now_ms))?;
                audit(
                    &tx,
                    json!({"method":"presence.check_in.early","cogent":cogent,"coglet":sender,"count":held_values.len(),"dropped":dropped,"outcome":"queued"}),
                )?;
                tx.commit()?;
                return Ok(MessageRouteOutcome::CheckInQueued(entries));
            } else {
                // Reached capacity with this incoming message: include it and drain.
                let mut held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
                held_values.push(delivery);
                let entries = build_and_enqueue_check_in(
                    &tx,
                    &state,
                    attention_device,
                    sender,
                    status,
                    &held_values,
                    dropped,
                )?;
                tx.execute(
                    "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
                    params![cogent, sender],
                )?;
                save_hold_meta(&tx, cogent, sender, 0, Some(now_ms), Some(now_ms))?;
                audit(
                    &tx,
                    json!({"method":"presence.check_in.early","cogent":cogent,"coglet":sender,"count":held_values.len(),"dropped":dropped,"outcome":"queued"}),
                )?;
                tx.commit()?;
                return Ok(MessageRouteOutcome::CheckInQueued(entries));
            }
        }

        if holds.len() == hold_cap {
            // Rate-limited overflow: drop oldest and increment dropped atomically.
            let next_dropped = dropped.checked_add(1).ok_or(Error::Full)?;
            let (oldest_id, oldest_len, _) = holds.first().ok_or(Error::Invalid)?;
            let projected_bytes = total_bytes
                .saturating_sub(*oldest_len)
                .checked_add(cbor_bytes.len())
                .ok_or(Error::Full)?;
            if projected_bytes > state.max_held_bytes {
                return Err(Error::Full);
            }
            tx.execute("DELETE FROM presence_holds WHERE id=?1", [oldest_id])?;
            tx.execute(
                "INSERT INTO presence_holds(cogent, coglet, cbor_bytes, delivery_json) VALUES(?1, ?2, ?3, ?4)",
                params![cogent, sender, cbor_bytes, serde_json::to_string(&delivery)?],
            )?;
            save_hold_meta(
                &tx,
                cogent,
                sender,
                next_dropped,
                last_early_ms,
                last_check_in_ms,
            )?;
            tx.commit()?;
            return Ok(MessageRouteOutcome::Held);
        }

        // Room in hold queue.
        let projected_bytes = total_bytes
            .checked_add(cbor_bytes.len())
            .ok_or(Error::Full)?;
        if projected_bytes > state.max_held_bytes {
            return Err(Error::Full);
        }
        tx.execute(
            "INSERT INTO presence_holds(cogent, coglet, cbor_bytes, delivery_json) VALUES(?1, ?2, ?3, ?4)",
            params![cogent, sender, cbor_bytes, serde_json::to_string(&delivery)?],
        )?;
        tx.commit()?;
        Ok(MessageRouteOutcome::Held)
    }

    /// Trigger a scheduled or handoff check-in for one absent coglet, atomically
    /// committing dequeue, dropped-counter reset, and pre-encoded outbox frames.
    /// If `status` is missing or exceeds 16384 CBOR bytes, returns `Unavailable`
    /// WITHOUT draining the hold.
    pub fn presence_check_in(
        &mut self,
        cogent: &str,
        coglet: &str,
        status: Option<&Value>,
        sample: Option<&MonotonicSample>,
    ) -> Result<Vec<PresenceOutboxEntry>> {
        let status = validate_check_in_status(status)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        if !members.contains_key(coglet) {
            return Err(Error::Denied);
        }
        let now_ms = advance_clock(&tx, sample)?;
        let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;
        let holds = load_holds(&tx, cogent, coglet)?;
        let (dropped, last_early_ms, _) = load_hold_meta(&tx, cogent, coglet)?;
        let held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
        let entries = build_and_enqueue_check_in(
            &tx,
            &state,
            attention_device,
            coglet,
            status,
            &held_values,
            dropped,
        )?;
        tx.execute(
            "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
        )?;
        save_hold_meta(&tx, cogent, coglet, 0, last_early_ms, Some(now_ms))?;
        audit(
            &tx,
            json!({"method":"presence.check_in","cogent":cogent,"coglet":coglet,"attention":state.attention,"count":held_values.len(),"dropped":dropped,"outcome":"queued"}),
        )?;
        tx.commit()?;
        Ok(entries)
    }

    /// Handle a coglet stopping or being removed: leaves presence (emitting
    /// `presence.changed` if it was present) and delivers its hold in a final
    /// check-in to `attention`.
    pub fn presence_stop_coglet(
        &mut self,
        cogent: &str,
        coglet: &str,
        status: Option<&Value>,
        sample: Option<&MonotonicSample>,
    ) -> Result<(Value, Vec<PresenceOutboxEntry>)> {
        let status = validate_check_in_status(status)?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        if !members.contains_key(coglet) {
            return Err(Error::Denied);
        }
        let now_ms = advance_clock(&tx, sample)?;
        let mut outbox = Vec::new();
        if state.present.iter().any(|p| p == coglet) {
            state.present.retain(|p| p != coglet);
            state.revision = state.revision.checked_add(1).ok_or(Error::Full)?;
            tx.execute(
                "UPDATE presence_state SET present_json=?2, revision=?3 WHERE cogent=?1",
                params![
                    cogent,
                    serde_json::to_string(&state.present)?,
                    state.revision.to_string(),
                ],
            )?;
            let entering = BTreeSet::new();
            let mut leaving = BTreeSet::new();
            leaving.insert(coglet.to_owned());
            outbox.extend(enqueue_presence_changed(
                &tx, &state, &members, &entering, &leaving,
            )?);
        }
        let attention_device = members.get(&state.attention).ok_or(Error::Unavailable)?;
        let holds = load_holds(&tx, cogent, coglet)?;
        let (dropped, last_early_ms, _) = load_hold_meta(&tx, cogent, coglet)?;
        let held_values: Vec<Value> = holds.into_iter().map(|(_, _, v)| v).collect();
        let check_ins = build_and_enqueue_check_in(
            &tx,
            &state,
            attention_device,
            coglet,
            status,
            &held_values,
            dropped,
        )?;
        tx.execute(
            "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
        )?;
        save_hold_meta(&tx, cogent, coglet, 0, last_early_ms, Some(now_ms))?;
        outbox.extend(check_ins);
        audit(
            &tx,
            json!({"method":"presence.coglet_stopped","cogent":cogent,"coglet":coglet,"revision":state.revision,"outcome":"applied"}),
        )?;
        let snapshot = state.as_value();
        tx.commit()?;
        Ok((snapshot, outbox))
    }

    /// Return absent coglets due for periodic check-in under router cadence
    /// (slower cadence when hold is empty and dropped == 0).
    #[deprecated(note = "no production scheduler; embeddings must own cadence")]
    pub fn presence_due_check_ins(
        &mut self,
        cogent: &str,
        sample: Option<&MonotonicSample>,
    ) -> Result<Vec<String>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let state = load_state(&tx, cogent)?;
        let members = load_members(&tx, cogent)?;
        let now_ms = advance_clock(&tx, sample)?;
        let mut due = Vec::new();
        for coglet in members.keys() {
            if coglet == &state.attention || state.present.iter().any(|p| p == coglet) {
                continue;
            }
            let holds = load_holds(&tx, cogent, coglet)?;
            let (dropped, _, last_check_in_ms) = load_hold_meta(&tx, cogent, coglet)?;
            let cadence = if !holds.is_empty() || dropped > 0 {
                state.non_empty_cadence_ms
            } else {
                state.empty_cadence_ms
            };
            let is_due = match last_check_in_ms {
                None => now_ms >= cadence,
                Some(prev) => now_ms.saturating_sub(prev) >= cadence,
            };
            if is_due {
                due.push(coglet.clone());
            }
        }
        tx.commit()?;
        Ok(due)
    }

    /// Inspect retained outbox entries for retry with identical IDs and CBOR bytes.
    pub fn presence_pending_outbox(&self, cogent: &str) -> Result<Vec<PresenceOutboxEntry>> {
        let mut stmt = self.db.prepare(
            "SELECT id, cogent, method, recipient_device, recipient_coglet, request_json, cbor_bytes
             FROM presence_outbox WHERE cogent=?1 ORDER BY created_order ASC",
        )?;
        let rows = stmt.query_map([cogent], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, Option<String>>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, Vec<u8>>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (id, cogent, method, recipient_device, recipient_coglet, req, cbor_bytes) = row?;
            out.push(PresenceOutboxEntry {
                id,
                cogent,
                method,
                recipient_device,
                recipient_coglet,
                request: serde_json::from_str(&req)?,
                cbor_bytes,
            });
        }
        Ok(out)
    }

    /// Remove a retained outbox notification only after recipient acknowledgement.
    pub fn presence_ack_outbox(&mut self, notification_id: &str) -> Result<bool> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let removed = tx.execute("DELETE FROM presence_outbox WHERE id=?1", [notification_id])?;
        tx.commit()?;
        Ok(removed > 0)
    }

    /// Inspect a coglet's current held count and dropped counter (trusted-local).
    pub fn presence_hold_counts(&self, cogent: &str, coglet: &str) -> Result<(usize, u64)> {
        let count: i64 = self.db.query_row(
            "SELECT count(*) FROM presence_holds WHERE cogent=?1 AND coglet=?2",
            params![cogent, coglet],
            |r| r.get(0),
        )?;
        let dropped: Option<String> = self
            .db
            .query_row(
                "SELECT dropped FROM presence_hold_meta WHERE cogent=?1 AND coglet=?2",
                params![cogent, coglet],
                |r| r.get(0),
            )
            .optional()?;
        Ok((
            usize::try_from(count).map_err(|_| Error::Invalid)?,
            dropped.as_deref().map(parse_u64).transpose()?.unwrap_or(0),
        ))
    }

    /// Test-only helper to position revision/dropped counters near `u64::MAX` for
    /// overflow verification without mutating production interfaces.
    #[cfg(any(test, feature = "test-controls"))]
    pub fn presence_test_set_counters(
        &mut self,
        cogent: &str,
        revision: Option<u64>,
        dropped_for: Option<(&str, u64)>,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        if let Some(rev) = revision {
            tx.execute(
                "UPDATE presence_state SET revision=?2 WHERE cogent=?1",
                params![cogent, rev.to_string()],
            )?;
        }
        if let Some((coglet, dropped)) = dropped_for {
            let (_, early, checkin) = load_hold_meta(&tx, cogent, coglet)?;
            save_hold_meta(&tx, cogent, coglet, dropped, early, checkin)?;
        }
        tx.commit()?;
        Ok(())
    }

    /// Persist an unread companion-app speech update (`<= 8` distinct domains
    /// per cogent, `<= 16` newest updates per `(cogent, domain)`).
    pub fn domain_record_unread_update(
        &mut self,
        cogent: &str,
        domain: &str,
        delivery_id: &str,
        text: &str,
    ) -> Result<()> {
        if !coglet_proto::conversation::valid_companion_domain(domain)
            || delivery_id.is_empty()
            || delivery_id.len() > 128
            || text.trim().is_empty()
            || text.len() > 512
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM domain_unread_updates WHERE cogent=?1 AND delivery_id=?2 AND domain!='')",
            params![cogent, delivery_id],
            |r| r.get(0),
        )?;
        if exists {
            tx.commit()?;
            return Ok(());
        }
        let has_domain: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM domain_unread_updates WHERE cogent=?1 AND domain=?2)",
            params![cogent, domain],
            |r| r.get(0),
        )?;
        if !has_domain {
            loop {
                let distinct: i64 = tx.query_row(
                    "SELECT COUNT(DISTINCT domain) FROM domain_unread_updates WHERE cogent=?1 AND domain!=''",
                    [cogent],
                    |r| r.get(0),
                )?;
                if distinct < 8 {
                    break;
                }
                let victim: Option<String> = tx
                    .query_row(
                        "SELECT domain FROM domain_unread_updates WHERE cogent=?1 AND domain!=''
                         GROUP BY domain ORDER BY MAX(id) ASC LIMIT 1",
                        [cogent],
                        |r| r.get(0),
                    )
                    .optional()?;
                let Some(victim) = victim else {
                    break;
                };
                tx.execute(
                    "DELETE FROM domain_unread_updates WHERE cogent=?1 AND domain=?2",
                    params![cogent, victim],
                )?;
            }
        }
        tx.execute(
            "INSERT OR IGNORE INTO domain_unread_updates(cogent, domain, delivery_id, text)
             VALUES(?1, ?2, ?3, ?4) ON CONFLICT(cogent,delivery_id) DO UPDATE SET domain=excluded.domain,text=excluded.text",
            params![cogent, domain, delivery_id, text],
        )?;
        tx.execute(
            "DELETE FROM domain_unread_updates
             WHERE cogent=?1 AND domain=?2 AND id NOT IN (
                 SELECT id FROM domain_unread_updates
                 WHERE cogent=?1 AND domain=?2
                 ORDER BY id DESC LIMIT 16
             )",
            params![cogent, domain],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Deterministic `(domain, count)` unread summaries ordered by `domain ASC`.
    pub fn domain_pending_updates(&self, cogent: &str) -> Result<Vec<(String, u32)>> {
        let mut stmt = self.db.prepare(
            "SELECT domain, COUNT(*) FROM domain_unread_updates
             WHERE cogent=?1 AND domain!='' GROUP BY domain ORDER BY domain ASC LIMIT 8",
        )?;
        let rows = stmt.query_map([cogent], |r| {
            Ok((r.get::<_, String>(0)?, r.get::<_, i64>(1)?))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (domain, count) = row?;
            if count > 0 {
                out.push((domain, u32::try_from(count).unwrap_or(256).clamp(1, 256)));
            }
        }
        Ok(out)
    }

    /// Every `(domain, delivery_id, text)` unread update, newest first.
    pub(crate) fn domain_unread_items(
        &self,
        cogent: &str,
    ) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.db.prepare(
            "SELECT domain, delivery_id, text FROM domain_unread_updates
             WHERE cogent=?1 AND domain!='' ORDER BY id DESC LIMIT 128",
        )?;
        let rows = stmt.query_map([cogent], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))?;
        Ok(rows.collect::<std::result::Result<_, _>>()?)
    }

    /// Remove the given unread updates of `domain`, returning the `(delivery_id, text)`
    /// of those that existed, oldest first. Removing the last one also clears its holds,
    /// as a drain does.
    pub(crate) fn domain_dismiss_unread_updates(
        &mut self,
        cogent: &str,
        domain: &str,
        domain_coglet: &str,
        ids: &[String],
    ) -> Result<Vec<(String, String)>> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut out: Vec<(i64, String, String)> = Vec::new();
        for id in ids {
            let row = tx
                .query_row(
                    "SELECT id, text FROM domain_unread_updates
                     WHERE cogent=?1 AND domain=?2 AND delivery_id=?3",
                    params![cogent, domain, id],
                    |r| Ok((r.get(0)?, r.get(1)?)),
                )
                .optional()?;
            if let Some((order, text)) = row {
                tx.execute("DELETE FROM domain_unread_updates WHERE cogent=?1 AND domain=?2 AND delivery_id=?3", params![cogent,domain,id])?;
                out.push((order, id.clone(), text));
            }
        }
        let left: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM domain_unread_updates WHERE cogent=?1 AND domain=?2)",
            params![cogent, domain],
            |r| r.get(0),
        )?;
        if !out.is_empty() && !left {
            clear_domain_holds(&tx, cogent, domain_coglet)?;
        }
        tx.commit()?;
        out.sort_by_key(|row| row.0);
        Ok(out.into_iter().map(|(_, id, text)| (id, text)).collect())
    }

    /// Newest up to `8` `(domain, text)` unread updates across `cogent`.
    pub fn domain_peek_unread_updates(&self, cogent: &str) -> Result<Vec<(String, String)>> {
        Ok(self
            .domain_peek_unread_updates_ordered(cogent)?
            .into_iter()
            .map(|(_, domain, text)| (domain, text))
            .collect())
    }

    pub(crate) fn domain_peek_unread_updates_ordered(
        &self,
        cogent: &str,
    ) -> Result<Vec<(String, String, String)>> {
        let mut stmt = self.db.prepare(
            "SELECT delivery_id, domain, text FROM domain_unread_updates
             WHERE cogent=?1 AND domain!='' ORDER BY id DESC LIMIT 8",
        )?;
        let rows = stmt.query_map([cogent], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            out.push(row?);
        }
        out.reverse();
        Ok(out)
    }

    /// Atomically drain unread updates and clear any retained `presence_holds`
    /// + `dropped` counter for `domain` in a single `Immediate` transaction.
    pub fn domain_drain_unread_updates(
        &mut self,
        cogent: &str,
        domain: &str,
        domain_coglet: &str,
    ) -> Result<Vec<String>> {
        Ok(self
            .domain_drain_unread_updates_ordered(cogent, domain, domain_coglet)?
            .into_iter()
            .map(|(_, text)| text)
            .collect())
    }

    pub(crate) fn domain_drain_unread_updates_ordered(
        &mut self,
        cogent: &str,
        domain: &str,
        domain_coglet: &str,
    ) -> Result<Vec<(String, String)>> {
        if !coglet_proto::conversation::valid_companion_domain(domain) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let mut out = Vec::new();
        {
            let mut stmt = tx.prepare(
                "SELECT delivery_id, text FROM domain_unread_updates
                 WHERE cogent=?1 AND domain=?2 ORDER BY id ASC",
            )?;
            let rows = stmt.query_map(params![cogent, domain], |r| {
                Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
            })?;
            for row in rows {
                out.push(row?);
            }
        }
        tx.execute(
            "DELETE FROM domain_unread_updates WHERE cogent=?1 AND domain=?2",
            params![cogent, domain],
        )?;
        clear_domain_holds(&tx, cogent, domain_coglet)?;
        tx.commit()?;
        Ok(out)
    }
}

fn clear_domain_holds(
    tx: &rusqlite::Transaction<'_>,
    cogent: &str,
    domain_coglet: &str,
) -> Result<()> {
    tx.execute(
        "DELETE FROM presence_holds WHERE cogent=?1 AND coglet=?2",
        params![cogent, domain_coglet],
    )?;
    let (dropped, last_early_ms, last_check_in_ms) = load_hold_meta(tx, cogent, domain_coglet)?;
    if dropped != 0 || last_early_ms.is_some() || last_check_in_ms.is_some() {
        save_hold_meta(
            tx,
            cogent,
            domain_coglet,
            0,
            last_early_ms,
            last_check_in_ms,
        )?;
    }
    Ok(())
}
