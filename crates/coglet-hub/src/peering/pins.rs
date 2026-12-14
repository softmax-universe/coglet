//! Peering pins operations in the owning Store.
use super::*;

impl Store {
    /// Provision a durable bilateral link pin (local administrator action only).
    /// Installs NO grants.
    pub fn peering_pin_link(&mut self, pin: &PeerLinkPin) -> Result<()> {
        if !valid_common("correlation-id", &json!(pin.household))
            || !valid_common("hub-id", &json!(pin.local_router))
            || !valid_common("hub-id", &json!(pin.remote_router))
            || !valid_common("hub-id", &json!(pin.attending))
            || pin.local_router == pin.remote_router
            || (pin.attending != pin.local_router && pin.attending != pin.remote_router)
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO peering_links(household, local_router, remote_router, attending, active)
             VALUES(?1, ?2, ?3, ?4, 1)
             ON CONFLICT(household, local_router, remote_router) DO UPDATE SET
               attending=excluded.attending, active=1",
            params![
                pin.household,
                pin.local_router,
                pin.remote_router,
                pin.attending
            ],
        )?;
        audit(
            &tx,
            json!({"method":"operator.peering.pin_link","household":pin.household,"remote":pin.remote_router,"attending":pin.attending,"outcome":"pinned"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Revoke a bilateral link pin, immediately fencing route admission and
    /// enrollment for that peer.
    pub fn peering_revoke_link(
        &mut self,
        household: &str,
        local_router: &str,
        remote_router: &str,
    ) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE peering_links SET active=0 WHERE household=?1 AND local_router=?2 AND remote_router=?3",
            params![household, local_router, remote_router],
        )?;
        audit(
            &tx,
            json!({"method":"operator.peering.revoke_link","household":household,"remote":remote_router,"outcome":"revoked"}),
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Verify a peer's `peer.enroll` request against durable bilateral link pins.
    /// Installs NO grants.
    pub fn peering_verify_enroll(
        &self,
        transport_peer_hub: &str,
        local_router_hub: &str,
        request: &Value,
    ) -> Result<Value> {
        validate_peering("peer-enroll", request).map_err(|_| Error::Invalid)?;
        let corr = request["correlation_id"].as_str().ok_or(Error::Invalid)?;
        let household = request["household"].as_str().ok_or(Error::Invalid)?;
        let sender = request["sender"].as_str().ok_or(Error::Invalid)?;
        let receiver = request["receiver"].as_str().ok_or(Error::Invalid)?;
        let attending = request["attending"].as_str().ok_or(Error::Invalid)?;
        if sender != transport_peer_hub || receiver != local_router_hub || sender == receiver {
            return Err(Error::Unauthenticated);
        }
        let supports_01 = request["offer"]["versions"]
            .as_array()
            .is_some_and(|v| v.iter().any(|x| x == PEERING_VERSION));
        if !supports_01 {
            return Err(Error::UnsupportedVersion);
        }
        let pinned_attending: Option<String> = self
            .db
            .query_row(
                "SELECT attending FROM peering_links
                 WHERE household=?1 AND local_router=?2 AND remote_router=?3 AND active=1",
                params![household, local_router_hub, transport_peer_hub],
                |r| r.get(0),
            )
            .optional()?;
        if pinned_attending.as_deref() != Some(attending) {
            return Err(Error::Unauthenticated);
        }
        Ok(peer_enrolled(corr))
    }

    /// Provision an exact 1-hop route pin (no wildcards, no onward forwarding).
    pub fn peering_pin_route(&mut self, route: &PeerRoutePin) -> Result<()> {
        if !valid_common("correlation-id", &json!(route.household))
            || !valid_common("hub-id", &json!(route.sender))
            || !valid_common("hub-id", &json!(route.receiver))
            || !valid_common("coglet-id", &json!(route.origin))
            || !valid_common("coglet-id", &json!(route.target))
            || !valid_common("capability-name", &json!(route.capability))
            || route.sender == route.receiver
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO peering_routes(household, sender, receiver, origin, target, capability, active)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, 1)
             ON CONFLICT(household, sender, receiver, origin, target, capability)
             DO UPDATE SET active=1",
            params![
                route.household,
                route.sender,
                route.receiver,
                route.origin,
                route.target,
                route.capability,
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Provision an exact origin attestation binding pinned on the receiver.
    pub fn peering_pin_origin_binding(&mut self, binding: &OriginBinding) -> Result<()> {
        if !valid_common("hub-id", &json!(binding.sender))
            || !valid_common("coglet-id", &json!(binding.origin))
            || !valid_common("node-id", &json!(binding.actor))
            || binding
                .ticket
                .as_ref()
                .is_some_and(|t| !valid_common("correlation-id", &json!(t)))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO peering_origin_bindings(sender, origin, actor, ticket, active)
             VALUES(?1, ?2, ?3, ?4, 1)
             ON CONFLICT(sender, origin, actor, ticket) DO UPDATE SET active=1",
            params![
                binding.sender,
                binding.origin,
                binding.actor,
                binding.ticket.as_deref().unwrap_or(""),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Revoke an origin binding (e.g., ticket ended or actor revoked).
    pub fn peering_revoke_origin_binding(&mut self, binding: &OriginBinding) -> Result<()> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "UPDATE peering_origin_bindings SET active=0
             WHERE sender=?1 AND origin=?2 AND actor=?3 AND ticket=?4",
            params![
                binding.sender,
                binding.origin,
                binding.actor,
                binding.ticket.as_deref().unwrap_or(""),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Grant or revoke a capability in ONE specific authority layer, bound to
    /// the current local kill generation (cannot widen any other layer).
    pub fn peering_set_layer_grant(
        &mut self,
        layer: AuthorityLayer,
        capability: &str,
        granted: bool,
    ) -> Result<()> {
        if !valid_common("capability-name", &json!(capability)) {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (killed, kill_gen) = kill_state_in(&tx)?;
        if killed && granted {
            return Err(Error::Denied);
        }
        tx.execute(
            "INSERT INTO peering_policy_layers(layer, capability, kill_generation, active)
             VALUES(?1, ?2, ?3, ?4)
             ON CONFLICT(layer, capability) DO UPDATE SET
               kill_generation=excluded.kill_generation,
               active=excluded.active",
            params![
                layer.as_str(),
                capability,
                kill_gen.to_string(),
                i64::from(granted),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }

    /// Provision retained receiver-side provenance classification for a route.
    pub fn peering_set_private_classification(
        &mut self,
        route: &PeerRoutePin,
        classification: &PrivateClassification,
    ) -> Result<()> {
        let rkey = route_key(
            &route.household,
            &route.sender,
            &route.receiver,
            &route.origin,
            &route.target,
            &route.capability,
        );
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        match classification {
            PrivateClassification::Public => {
                tx.execute(
                    "INSERT INTO peering_private_records(route_key, classification, source, owner, epoch, active)
                     VALUES(?1, 'public', NULL, NULL, NULL, 1)
                     ON CONFLICT(route_key) DO UPDATE SET
                       classification='public', source=NULL, owner=NULL, epoch=NULL, active=1",
                    [rkey],
                )?;
            }
            PrivateClassification::Private {
                source,
                owner,
                epoch,
                active,
            } => {
                if !valid_common("source-id", &json!(source))
                    || !valid_common("coglet-id", &json!(owner))
                {
                    return Err(Error::Invalid);
                }
                tx.execute(
                    "INSERT INTO peering_private_records(route_key, classification, source, owner, epoch, active)
                     VALUES(?1, 'private', ?2, ?3, ?4, ?5)
                     ON CONFLICT(route_key) DO UPDATE SET
                       classification='private', source=excluded.source, owner=excluded.owner,
                       epoch=excluded.epoch, active=excluded.active",
                    params![rkey, source, owner, epoch.to_string(), i64::from(*active)],
                )?;
            }
            PrivateClassification::MixedOrUnclassifiable => {
                tx.execute(
                    "INSERT INTO peering_private_records(route_key, classification, source, owner, epoch, active)
                     VALUES(?1, 'mixed', NULL, NULL, NULL, 0)
                     ON CONFLICT(route_key) DO UPDATE SET
                       classification='mixed', source=NULL, owner=NULL, epoch=NULL, active=0",
                    [rkey],
                )?;
            }
        }
        tx.commit()?;
        Ok(())
    }

    /// Provision or revoke a trusted-local actor-to-owner ADR-0038 binding.
    pub fn peering_set_actor_owner_binding(
        &mut self,
        binding: &ActorOwnerBinding,
        active: bool,
    ) -> Result<()> {
        if !valid_common("node-id", &json!(binding.actor))
            || !valid_common("coglet-id", &json!(binding.owner))
            || !valid_common("source-id", &json!(binding.source))
        {
            return Err(Error::Invalid);
        }
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        tx.execute(
            "INSERT INTO peering_actor_owners(actor, owner, source, epoch, active)
             VALUES(?1, ?2, ?3, ?4, ?5)
             ON CONFLICT(actor, owner, source, epoch) DO UPDATE SET active=excluded.active",
            params![
                binding.actor,
                binding.owner,
                binding.source,
                binding.epoch.to_string(),
                i64::from(active),
            ],
        )?;
        tx.commit()?;
        Ok(())
    }
}
