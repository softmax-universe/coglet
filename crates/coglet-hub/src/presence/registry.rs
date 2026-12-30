//! Durable presence registry operations.
use super::*;

impl Store {
    /// Trusted-local provisioning of a cogent's initial presence state and
    /// default ADR-0036/0045 authority policy:
    /// - `owner_actor` gets `presence.get`, `presence.set`, `presence.attention`
    /// - `attention` gets `presence.get`, `presence.set`
    /// - Every member coglet gets `presence.request` as itself
    ///
    /// Never inferred from transport peer or claimed actor.
    pub fn presence_init_cogent(
        &mut self,
        cogent: &str,
        attention: &str,
        owner_actor: &str,
        members: &[PresenceMember],
        config: PresenceConfig,
    ) -> Result<Value> {
        config.validate()?;
        if !valid("hub-id", &json!(cogent))
            || !valid("coglet-id", &json!(attention))
            || !valid("source-id", &json!(owner_actor))
            || members.is_empty()
        {
            return Err(Error::Invalid);
        }
        let mut seen = BTreeSet::new();
        for m in members {
            if !valid("coglet-id", &json!(m.coglet))
                || !valid("node-id", &json!(m.device))
                || !seen.insert(&m.coglet)
            {
                return Err(Error::Invalid);
            }
        }
        if !seen.contains(&attention.to_owned()) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM presence_state WHERE cogent=?1)",
            [cogent],
            |r| r.get(0),
        )?;
        if exists {
            return Err(Error::Conflict(0));
        }
        tx.execute(
            "INSERT INTO presence_state(cogent, attention, present_json, limit_cap, revision, hold_cap, max_held_bytes, outbox_capacity, non_empty_cadence_ms, empty_cadence_ms)
             VALUES(?1, ?2, '[]', ?3, '0', ?4, ?5, ?6, ?7, ?8)",
            params![
                cogent,
                attention,
                i64::from(DEFAULT_LIMIT),
                config.hold_cap as i64,
                config.max_held_bytes as i64,
                config.outbox_capacity as i64,
                config.non_empty_cadence_ms.to_string(),
                config.empty_cadence_ms.to_string(),
            ],
        )?;
        for m in members {
            tx.execute(
                "INSERT INTO presence_members(cogent, coglet, device) VALUES(?1, ?2, ?3)",
                params![cogent, m.coglet, m.device],
            )?;
            tx.execute(
                "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', 'presence.request')",
                params![cogent, m.coglet],
            )?;
        }
        for perm in ["presence.get", "presence.set", "presence.attention"] {
            tx.execute(
                "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', ?3)",
                params![cogent, owner_actor, perm],
            )?;
        }
        for perm in ["presence.get", "presence.set"] {
            tx.execute(
                "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', ?3)",
                params![cogent, attention, perm],
            )?;
        }
        audit(
            &tx,
            json!({"method":"operator.presence.init","cogent":cogent,"attention":attention,"outcome":"initialized"}),
        )?;
        let snapshot = load_state(&tx, cogent)?.as_value();
        tx.commit()?;
        Ok(snapshot)
    }

    /// Trusted-local upsert of one member's hosting device plus its own
    /// `presence.request` grant (idempotent; never inferred from a transport peer).
    pub fn presence_upsert_member(
        &mut self,
        cogent: &str,
        coglet: &str,
        device: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("coglet-id", &json!(coglet))
            || !valid("node-id", &json!(device))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = load_state(&tx, cogent)?;
        tx.execute(
            "INSERT INTO presence_members(cogent, coglet, device) VALUES(?1, ?2, ?3)
             ON CONFLICT(cogent, coglet) DO UPDATE SET device=excluded.device",
            params![cogent, coglet, device],
        )?;
        tx.execute(
            "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, '', 'presence.request')",
            params![cogent, coglet],
        )?;
        audit(
            &tx,
            json!({"method":"operator.presence.upsert_member","cogent":cogent,"coglet":coglet,"outcome":"upserted"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted-local operator grant provisioning for a cogent presence scope.
    pub fn presence_grant(
        &mut self,
        cogent: &str,
        actor: &str,
        ticket: Option<&str>,
        permission: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("source-id", &json!(actor))
            || ticket.is_some_and(|t| !valid("correlation-id", &json!(t)))
            || !valid_permission(permission)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = load_state(&tx, cogent)?;
        tx.execute(
            "INSERT OR IGNORE INTO presence_grants(cogent, actor, ticket, permission) VALUES(?1, ?2, ?3, ?4)",
            params![cogent, actor, ticket.unwrap_or(""), permission],
        )?;
        audit(
            &tx,
            json!({"method":"operator.presence.grant","cogent":cogent,"actor":actor,"permission":permission,"outcome":"granted"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted-local operator grant revocation.
    pub fn presence_revoke_grant(
        &mut self,
        cogent: &str,
        actor: &str,
        ticket: Option<&str>,
        permission: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("source-id", &json!(actor))
            || ticket.is_some_and(|t| !valid("correlation-id", &json!(t)))
            || !valid_permission(permission)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "DELETE FROM presence_grants WHERE cogent=?1 AND actor=?2 AND ticket=?3 AND permission=?4",
            params![cogent, actor, ticket.unwrap_or(""), permission],
        )?;
        audit(
            &tx,
            json!({"method":"operator.presence.revoke","cogent":cogent,"actor":actor,"permission":permission,"outcome":"revoked"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Register an authorized `presence.changed` subscriber device routing entry.
    #[deprecated(note = "embedding-only subscription; app adapters use the watch stream")]
    pub fn presence_subscribe_changed(
        &mut self,
        cogent: &str,
        actor: &str,
        device: &str,
    ) -> Result<()> {
        if !valid("hub-id", &json!(cogent))
            || !valid("source-id", &json!(actor))
            || !valid("node-id", &json!(device))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let _ = load_state(&tx, cogent)?;
        if !has_grant(&tx, cogent, actor, None, "presence.changed")? {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT OR IGNORE INTO presence_subscribers(cogent, actor, device) VALUES(?1, ?2, ?3)",
            params![cogent, actor, device],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Look up the registered hosting device for a cogent member.
    pub fn presence_member_device(&self, cogent: &str, coglet: &str) -> Result<Option<String>> {
        self.db
            .query_row(
                "SELECT device FROM presence_members WHERE cogent=?1 AND coglet=?2",
                params![cogent, coglet],
                |r| r.get(0),
            )
            .optional()
            .map_err(Error::Storage)
    }

    /// Execute `presence.get` under explicit authenticated actor/ticket scope.
    pub fn presence_get(&self, params: &Value, actor: &str, ticket: Option<&str>) -> Result<Value> {
        if !valid("presence-get-params", params) {
            return Err(Error::Invalid);
        }
        let cogent = params["cogent"].as_str().ok_or(Error::Invalid)?;
        let tx = self.db.unchecked_transaction()?;
        let state = load_state(&tx, cogent)?;
        if !has_grant(&tx, cogent, actor, ticket, "presence.get")? {
            return Err(Error::Denied);
        }
        Ok(state.as_value())
    }
}
