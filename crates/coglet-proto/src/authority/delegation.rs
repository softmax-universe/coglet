//! Delegation is a distinct authority layer, not an enrollment-grant generation.
use super::*;
use serde_json::Value;

pub(super) fn verified(
    hub: EndpointId,
    device: EndpointId,
    coglet: &str,
    signed: &Value,
    trusted_clock: impl Fn() -> Option<u64>,
) -> Result<u64> {
    Ok(verified_methods(hub, device, coglet, signed, trusted_clock)?.0)
}

pub(super) fn verified_methods(
    hub: EndpointId,
    device: EndpointId,
    coglet: &str,
    signed: &Value,
    trusted_clock: impl Fn() -> Option<u64>,
) -> Result<(u64, Vec<String>)> {
    let deny = AuthorityError::PermissionDenied;
    let now = trusted_clock().ok_or(AuthorityError::PermissionDenied)?;
    if !valid("coglet-id", &serde_json::json!(coglet)) {
        return Err(deny);
    }
    let methods = crate::signing::delegation_methods(signed, &coglet[7..], Some(now))
        .map_err(|_| AuthorityError::PermissionDenied)?;
    let statement = &signed["statement"];
    if statement["hub"] != hub.to_string()
        || statement["device"] != device.to_string()
        || statement["coglet"] != coglet
        || !statement["expires"]
            .as_u64()
            .is_some_and(|expiry| now < expiry)
    {
        return Err(deny);
    }
    Ok((statement["generation"].as_u64().ok_or(deny)?, methods))
}

impl Authority {
    /// Local operator approval only, never call merely because a remote install
    /// supplied a valid signature. Requires an existing (possibly revoked)
    /// binding and a strictly greater uint64 generation. No overflow/wraparound.
    pub fn replace_delegation(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        signed: &Value,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        let generation = verified(hub, device, coglet, signed, &trusted_clock)?;
        let serialized =
            serde_json::to_string(signed).map_err(|_| AuthorityError::InvalidArgument)?;
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let old: Option<String> = tx.query_row(
            "SELECT generation FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation'",
            params![hub.to_string(),coglet], |r| r.get(0),
        ).optional()?;
        let old: u64 = old
            .ok_or(AuthorityError::PermissionDenied)?
            .parse()
            .map_err(|_| AuthorityError::Storage)?;
        if generation <= old {
            return Err(AuthorityError::PermissionDenied);
        }
        tx.execute("UPDATE proto_delegations SET device=?3,generation=?4,signed=?5,active=1 WHERE hub=?1 AND coglet=?2 AND purpose='delegation'", params![hub.to_string(),coglet,device.to_string(),generation.to_string(),serialized])?;
        verified(hub, device, coglet, signed, &trusted_clock)?;
        tx.commit()?;
        Ok(())
    }

    /// Trusted-local retained-registration rotation in the caller's sole-Store
    /// IMMEDIATE transaction. Exact active predecessor, device, grant generation
    /// and finite expiry are preserved; this installs no enrollment or grants.
    #[allow(clippy::too_many_arguments)]
    pub fn rotate_delegation_in(
        tx: &rusqlite::Transaction<'_>,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        expected: &Value,
        signed: &Value,
        grant_generation: u64,
        grant_peer: EndpointId,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        let (generation, methods) = verified_methods(hub, device, coglet, signed, &trusted_clock)?;
        let old: Option<(String, bool)> = tx.query_row(
            "SELECT signed,active FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND device=?3",
            params![hub.to_string(), coglet, device.to_string()], |r| Ok((r.get(0)?, r.get(1)?)),
        ).optional()?;
        let (old, active) = old.ok_or(AuthorityError::PermissionDenied)?;
        let old: Value = serde_json::from_str(&old).map_err(|_| AuthorityError::Storage)?;
        if !active
            || old != *expected
            || !old["statement"]["generation"]
                .as_u64()
                .is_some_and(|n| generation > n)
            || !old["statement"]["expires"]
                .as_u64()
                .zip(signed["statement"]["expires"].as_u64())
                .is_some_and(|(old, new)| new <= old)
        {
            return Err(AuthorityError::PermissionDenied);
        }
        let mut allowed = crate::signing::delegation_methods(expected, &coglet[7..], None)
            .map_err(|_| AuthorityError::PermissionDenied)?;
        allowed.push("hub.receipt".into());
        allowed.sort();
        allowed.dedup();
        let mut selected = methods.clone();
        selected.sort();
        if selected != allowed
            || expected["statement"]["methods"]
                .as_array()
                .is_some_and(|m| m.iter().any(|m| m == "hub.receipt"))
        {
            return Err(AuthorityError::PermissionDenied);
        }
        let now = trusted_clock().ok_or(AuthorityError::PermissionDenied)?;
        let enrolled: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
            [grant_peer.to_string()],
            |r| r.get(0),
        )?;
        if !enrolled {
            return Err(AuthorityError::Unauthenticated);
        }
        for method in methods {
            let grant: Option<(String, String)> = tx.query_row(
                "SELECT generation,expires FROM proto_grants WHERE peer=?1 AND method=?2 AND target=?3",
                params![grant_peer.to_string(), method, coglet], |r| Ok((r.get(0)?,r.get(1)?)),
            ).optional()?;
            let (generation, expires) = grant.ok_or(AuthorityError::PermissionDenied)?;
            if generation
                .parse::<u64>()
                .map_err(|_| AuthorityError::Storage)?
                != grant_generation
                || expires
                    .parse::<u64>()
                    .map_err(|_| AuthorityError::Storage)?
                    < signed["statement"]["expires"]
                        .as_u64()
                        .ok_or(AuthorityError::PermissionDenied)?
                || now
                    >= expires
                        .parse::<u64>()
                        .map_err(|_| AuthorityError::Storage)?
            {
                return Err(AuthorityError::PermissionDenied);
            }
        }
        let changed = tx.execute("UPDATE proto_delegations SET generation=?3,signed=?4 WHERE hub=?1 AND coglet=?2 AND purpose='delegation'", params![hub.to_string(), coglet, generation.to_string(), serde_json::to_string(signed).map_err(|_| AuthorityError::InvalidArgument)?])?;
        if changed != 1 {
            return Err(AuthorityError::Storage);
        }
        verified(hub, device, coglet, signed, trusted_clock)?;
        Ok(())
    }

    /// Retain generation and statement as a durable tombstone. A signature alone
    /// cannot restore it; only an operator-approved strictly higher generation.
    pub fn revoke_delegation(&self, hub: EndpointId, coglet: &str) -> Result<()> {
        if !valid("coglet-id", &serde_json::json!(coglet)) {
            return Err(AuthorityError::InvalidArgument);
        }
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let changed = state.db.execute("UPDATE proto_delegations SET active=0 WHERE hub=?1 AND coglet=?2 AND purpose='delegation'", params![hub.to_string(),coglet])?;
        if changed == 0 {
            return Err(AuthorityError::PermissionDenied);
        }
        Ok(())
    }

    /// Admit an initial binding or retry the identical active statement. This
    /// never replaces a binding, even with a valid higher-generation signature.
    /// Caller authenticates device, pins hub, and intersects enrollment/policy.
    pub fn accept_delegation(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        signed: &Value,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        let generation = verified(hub, device, coglet, signed, &trusted_clock)?;
        let serialized =
            serde_json::to_string(signed).map_err(|_| AuthorityError::InvalidArgument)?;
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let current: Option<(String, bool)> = tx.query_row(
            "SELECT signed,active FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation'",
            params![hub.to_string(), coglet], |r| Ok((r.get(0)?,r.get(1)?)),
        ).optional()?;
        if let Some((old, active)) = current {
            if !active || old != serialized {
                return Err(AuthorityError::PermissionDenied);
            }
        } else {
            tx.execute("INSERT INTO proto_delegations(hub,coglet,purpose,device,generation,signed,active) VALUES(?1,?2,'delegation',?3,?4,?5,1)", params![hub.to_string(),coglet,device.to_string(),generation.to_string(),serialized])?;
        }
        verified(hub, device, coglet, signed, &trusted_clock)?;
        tx.commit()?;
        Ok(())
    }

    /// Check the exact current signed delegation using the caller's publication
    /// transaction, requiring the current `manage.patch` method (filesystem Patch
    /// publication; Git push no longer exists). The IMMEDIATE writer fence stays held through signing
    /// and artifact/audit retention. No Authority mutex or second connection is
    /// acquired: this avoids SQL-writer/Authority-lock inversion. A separate
    /// runtime ref CAS and fresh dispatch authority are still required.
    pub fn authorize_publication_in(
        tx: &rusqlite::Transaction<'_>,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        expected: &Value,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        let serialized: Option<String> = tx.query_row(
            "SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3",
            params![hub.to_string(), coglet, device.to_string()], |r| r.get(0),
        ).optional()?;
        let current: Value =
            serde_json::from_str(&serialized.ok_or(AuthorityError::PermissionDenied)?)
                .map_err(|_| AuthorityError::Storage)?;
        if &current != expected {
            return Err(AuthorityError::PermissionDenied);
        }
        verified(hub, device, coglet, &current, trusted_clock)?;
        if !current["statement"]["methods"]
            .as_array()
            .is_some_and(|methods| methods.iter().any(|m| m.as_str() == Some("manage.patch")))
        {
            return Err(AuthorityError::PermissionDenied);
        }
        Ok(())
    }

    /// Recheck current binding on admission and each disclosure/chunk/effect.
    /// This check is NOT a lease or an atomic application boundary. Intersect it
    /// with peer grants, exact actor/ticket, policy and path/ref/surface limits.
    pub fn authorize_delegation(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        method: &str,
        trusted_clock: impl Fn() -> Option<u64>,
        generation: u64,
    ) -> Result<()> {
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let serialized: Option<String> = state.db.query_row(
            "SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3",
            params![hub.to_string(), coglet, device.to_string()], |r| r.get(0),
        ).optional()?;
        let signed: Value =
            serde_json::from_str(&serialized.ok_or(AuthorityError::PermissionDenied)?)
                .map_err(|_| AuthorityError::Storage)?;
        let now = trusted_clock();
        let (current_generation, methods) = verified_methods(hub, device, coglet, &signed, || now)?;
        let method = crate::manage_names::canonical_method(method, now)
            .map_err(|_| AuthorityError::PermissionDenied)?;
        if current_generation != generation || !methods.iter().any(|m| m == method) {
            return Err(AuthorityError::PermissionDenied);
        }
        Ok(())
    }
}
