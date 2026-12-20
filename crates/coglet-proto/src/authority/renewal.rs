//! Trusted-local expiry renewal, deliberately separate from operator replacement.
use super::*;
use serde_json::Value;

/// Exact persisted scope predecessor. Expiry/generation are independent of the
/// peer grant; renewal advances each generation by exactly one.
pub struct RetainedScope {
    pub scope: Scope,
    pub expires: u64,
    pub generation: u64,
}

/// Exact peer-grant predecessor and the existing actor/ticket intersections to
/// renew. No missing row is provisioned, and omitted scopes remain unchanged.
pub struct RetainedGrant {
    pub grant: Grant,
    pub scopes: Vec<RetainedScope>,
}

impl Authority {
    /// Renew an exact retained receiver in the caller's Store transaction.
    ///
    /// TRUSTED LOCAL ONLY: this is renewal intent from the local owner, not a
    /// wire admission API. A valid remote signature is never renewal consent.
    /// Caller holds its dispatch fence and an IMMEDIATE transaction, and commits
    /// receiver configuration/receipt/audit with these rows. The savepoint rolls
    /// back ALL renewal writes even if the caller catches an error and commits.
    ///
    /// `expected` must equal the retained signed delegation (expired is OK).
    /// `signed` uses the existing signing API and differs only in expiry and an
    /// exactly-next generation. All methods must have exact enrolled-peer grant
    /// predecessors and at least one exact scope predecessor. Zero expiry is a
    /// tombstone, never an expired grant. Ended tickets and inactive bindings
    /// cannot be renewed. Other policy/path/ref limits remain independent.
    #[allow(clippy::too_many_arguments)]
    pub fn renew_retained_receiver_in(
        tx: &mut rusqlite::Transaction<'_>,
        hub: EndpointId,
        device: EndpointId,
        peer: EndpointId,
        coglet: &str,
        expected: &Value,
        signed: &Value,
        grants: &[RetainedGrant],
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        let savepoint = tx.savepoint()?;
        let deny = AuthorityError::PermissionDenied;
        let (generation, mut methods) =
            delegation::verified_methods(hub, device, coglet, signed, &trusted_clock)?;
        let expiry = signed["statement"]["expires"]
            .as_u64()
            .ok_or(AuthorityError::PermissionDenied)?;
        let previous_generation = expected["statement"]["generation"]
            .as_u64()
            .ok_or(AuthorityError::PermissionDenied)?;
        let previous_expiry = expected["statement"]["expires"]
            .as_u64()
            .ok_or(AuthorityError::PermissionDenied)?;
        let old_methods = crate::signing::delegation_methods(expected, &coglet[7..], None)
            .map_err(|_| AuthorityError::PermissionDenied)?;
        let mut comparison = signed.clone();
        comparison["statement"]["generation"] = expected["statement"]["generation"].clone();
        comparison["statement"]["expires"] = expected["statement"]["expires"].clone();
        if generation
            != previous_generation
                .checked_add(1)
                .ok_or(AuthorityError::PermissionDenied)?
            || previous_expiry == 0
            || expiry <= previous_expiry
            || comparison["statement"] != expected["statement"]
            || signed["signer"] != expected["signer"]
            || methods != old_methods
        {
            return Err(deny);
        }
        let binding: Option<(String, String, bool)> = savepoint.query_row(
            "SELECT signed,generation,active FROM proto_delegations WHERE hub=?1 AND device=?2 AND coglet=?3 AND purpose='delegation'",
            params![hub.to_string(), device.to_string(), coglet],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)),
        ).optional()?;
        let (old, stored_generation, active) = binding.ok_or(AuthorityError::PermissionDenied)?;
        if !active
            || serde_json::from_str::<Value>(&old).map_err(|_| AuthorityError::Storage)?
                != *expected
            || stored_generation
                .parse::<u64>()
                .map_err(|_| AuthorityError::Storage)?
                != previous_generation
        {
            return Err(deny);
        }
        let enrolled: bool = savepoint.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
            [peer.to_string()],
            |r| r.get(0),
        )?;
        if !enrolled {
            return Err(AuthorityError::Unauthenticated);
        }
        // Receiver grants belong to the pinned sending hub, not an arbitrary
        // enrolled peer supplied alongside an otherwise valid delegation.
        if peer != hub {
            return Err(deny);
        }
        methods.sort();
        let mut selected: Vec<_> = grants.iter().map(|g| g.grant.method.clone()).collect();
        selected.sort();
        if methods != selected || grants.iter().any(|g| g.scopes.is_empty()) {
            return Err(deny);
        }
        for retained in grants {
            let g = &retained.grant;
            // Canonical spelling only: no alias or target widening on renewal.
            if grant_method(&g.method, None)? != g.method
                || g.target.as_deref() != Some(coglet)
                || g.expires == 0
                || expiry <= g.expires
            {
                return Err(deny);
            }
            let next = g
                .generation
                .checked_add(1)
                .ok_or(AuthorityError::PermissionDenied)?;
            let changed = savepoint.execute(
                "UPDATE proto_grants SET expires=?1,generation=?2 WHERE peer=?3 AND method=?4 AND target=?5 AND expires=?6 AND generation=?7",
                params![expiry.to_string(),next.to_string(),peer.to_string(),g.method,coglet,g.expires.to_string(),g.generation.to_string()],
            )?;
            if changed != 1 {
                return Err(deny);
            }
            for s in &retained.scopes {
                if !s.scope.valid() || s.expires == 0 || expiry <= s.expires {
                    return Err(deny);
                }
                let next = s
                    .generation
                    .checked_add(1)
                    .ok_or(AuthorityError::PermissionDenied)?;
                let changed = savepoint.execute(
                    "UPDATE proto_scopes SET expires=?1,generation=?2 WHERE peer=?3 AND method=?4 AND target=?5 AND actor=?6 AND ticket=?7 AND expires=?8 AND generation=?9 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets WHERE actor=?6 AND ticket=?7)",
                    params![expiry.to_string(),next.to_string(),peer.to_string(),g.method,coglet,s.scope.actor,s.scope.ticket.as_deref().unwrap_or_default(),s.expires.to_string(),s.generation.to_string()],
                )?;
                if changed != 1 {
                    return Err(deny);
                }
            }
        }
        savepoint.execute(
            "UPDATE proto_delegations SET generation=?1,signed=?2 WHERE hub=?3 AND coglet=?4 AND purpose='delegation'",
            params![generation.to_string(),serde_json::to_string(signed).map_err(|_| AuthorityError::InvalidArgument)?,hub.to_string(),coglet],
        )?;
        delegation::verified(hub, device, coglet, signed, trusted_clock)?;
        savepoint.commit()?;
        Ok(())
    }
}
