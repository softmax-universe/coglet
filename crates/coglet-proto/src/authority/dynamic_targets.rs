//! Atomic durable dynamic target provisioning on `Authority` (ADR-0054).
use super::*;
use serde_json::{Value, json};

#[derive(Debug, PartialEq, Eq)]
pub enum ProvisionStoreError {
    Conflict,
    Authority(AuthorityError),
}

impl From<AuthorityError> for ProvisionStoreError {
    fn from(error: AuthorityError) -> Self {
        Self::Authority(error)
    }
}

impl From<rusqlite::Error> for ProvisionStoreError {
    fn from(_: rusqlite::Error) -> Self {
        Self::Authority(AuthorityError::Storage)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DynamicTargetRecord {
    pub target: String,
    pub pin_json: Value,
    pub grants_json: Value,
    pub operation_id: String,
    pub intent: String,
    pub actor: String,
    pub ticket: Option<String>,
}

pub struct DynamicProvisionInput<'a> {
    pub hub: EndpointId,
    pub device: EndpointId,
    pub target: &'a str,
    pub scope: &'a Scope,
    pub provision_grant_generation: u64,
    pub max_targets: usize,
    pub operation_id: &'a str,
    pub intent: &'a str,
    pub delegation: &'a Value,
    pub admitted_methods: &'a [String],
    pub grant_generation: u64,
    pub approval_expires: Option<u64>,
    pub pin_json: &'a Value,
    pub grants_json: &'a Value,
}

pub(super) fn initialize(db: &Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS proto_dynamic_targets(
            hub TEXT NOT NULL,
            target TEXT NOT NULL,
            pin_json TEXT NOT NULL,
            grants_json TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            intent TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            PRIMARY KEY(hub, target)
        );
        CREATE TABLE IF NOT EXISTS proto_provision_receipts(
            peer TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            target TEXT NOT NULL,
            intent TEXT NOT NULL,
            actor TEXT NOT NULL,
            ticket TEXT NOT NULL,
            receipt_json TEXT NOT NULL,
            PRIMARY KEY(peer, operation_id)
        );",
    )?;
    Ok(())
}

impl Authority {
    /// Atomically admit a dynamic target into `proto_dynamic_targets`,
    /// `proto_delegations`, per-target `proto_grants`/`proto_scopes`, and
    /// `proto_provision_receipts` inside one `IMMEDIATE` SQLite transaction.
    pub fn provision_dynamic_target(
        &self,
        input: DynamicProvisionInput<'_>,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> std::result::Result<Value, ProvisionStoreError> {
        let deny = ProvisionStoreError::Authority(AuthorityError::PermissionDenied);
        let invalid = ProvisionStoreError::Authority(AuthorityError::InvalidArgument);
        let now = trusted_clock().ok_or(AuthorityError::PermissionDenied)?;
        if !input.scope.valid()
            || !valid("coglet-id", &json!(input.target))
            || !valid("correlation-id", &json!(input.operation_id))
            || input.max_targets == 0
            || input.grant_generation == 0
            || input.provision_grant_generation == 0
            || input.admitted_methods.is_empty()
        {
            return Err(invalid);
        }
        let ticket_str = input.scope.ticket.as_deref().unwrap_or_default();
        let hub_str = input.hub.to_string();
        let device_str = input.device.to_string();

        let (delegation_gen, verified_methods) = delegation::verified_methods(
            input.hub,
            input.device,
            input.target,
            input.delegation,
            || Some(now),
        )?;
        if delegation_gen == 0
            || verified_methods
                .iter()
                .any(|m| crate::provision::forbidden_delegation_method(m))
        {
            return Err(deny);
        }
        let mut seen_methods = std::collections::BTreeSet::new();
        for method in input.admitted_methods {
            if crate::provision::forbidden_delegation_method(method)
                || !verified_methods.iter().any(|m| m == method)
                || !valid("hub-method", &json!(method))
                || !seen_methods.insert(method.as_str())
            {
                return Err(deny);
            }
        }
        let delegation_expires = input.delegation["statement"]["expires"]
            .as_u64()
            .ok_or(AuthorityError::PermissionDenied)?;
        if now >= delegation_expires {
            return Err(deny);
        }
        let signed_text = serde_json::to_string(input.delegation)
            .map_err(|_| ProvisionStoreError::Authority(AuthorityError::InvalidArgument))?;
        let pin_text = serde_json::to_string(input.pin_json)
            .map_err(|_| ProvisionStoreError::Authority(AuthorityError::InvalidArgument))?;
        let grants_text = serde_json::to_string(input.grants_json)
            .map_err(|_| ProvisionStoreError::Authority(AuthorityError::InvalidArgument))?;

        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;

        // Authorize connection-scoped (hub, "hub.provision", "") peer grant + exact actor/ticket scope
        // BEFORE reading or returning any committed receipt (prevents unauthorized receipt probing).
        let (grant_expiry, scope_expiry) = authorize_provision_in(
            &tx,
            &hub_str,
            input.scope,
            input.provision_grant_generation,
            now,
        )?;

        // Check idempotent retry or operation_id conflict before mutating.
        let existing_receipt: Option<(String, String, String, String, String)> = tx
            .query_row(
                "SELECT target, intent, actor, ticket, receipt_json
                 FROM proto_provision_receipts
                 WHERE peer=?1 AND operation_id=?2",
                params![hub_str, input.operation_id],
                |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?)),
            )
            .optional()?;
        if let Some((t, intent, actor, ticket, receipt_json)) = existing_receipt {
            if t == input.target
                && intent == input.intent
                && actor == input.scope.actor
                && ticket == ticket_str
            {
                let receipt: Value =
                    serde_json::from_str(&receipt_json).map_err(|_| AuthorityError::Storage)?;
                return Ok(receipt);
            }
            return Err(ProvisionStoreError::Conflict);
        }

        // Check cross-ledger operation ID collision with patch/git/cancel ledgers.
        if runtime_boundary::operation_collision(&tx, input.hub, input.operation_id, input.target)
            .map_err(|_| AuthorityError::Storage)?
        {
            return Err(ProvisionStoreError::Conflict);
        }

        // Fresh admission requires any approval proof to be unexpired under the SQL writer.
        if let Some(approval_exp) = input.approval_expires
            && now >= approval_exp
        {
            return Err(deny);
        }

        // Refuse overwriting an existing target, delegation, grant, or scope row.
        let target_exists: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM proto_dynamic_targets WHERE hub=?1 AND target=?2)
                 OR EXISTS(SELECT 1 FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation')
                 OR EXISTS(SELECT 1 FROM proto_grants WHERE peer=?1 AND target=?2)
                 OR EXISTS(SELECT 1 FROM proto_scopes WHERE peer=?1 AND target=?2)",
            params![hub_str, input.target],
            |r| r.get(0),
        )?;
        if target_exists {
            return Err(ProvisionStoreError::Conflict);
        }

        // Enforce local dynamic target quota.
        let count: i64 = tx.query_row(
            "SELECT COUNT(*) FROM proto_dynamic_targets WHERE hub=?1",
            [&hub_str],
            |r| r.get(0),
        )?;
        if usize::try_from(count).unwrap_or(usize::MAX) >= input.max_targets {
            return Err(ProvisionStoreError::Authority(
                AuthorityError::ResourceExhausted,
            ));
        }

        // Bound spawned target grant expiry by both the provision authority window and the delegation.
        let effective_expires = delegation_expires.min(grant_expiry).min(scope_expiry);
        if now >= effective_expires {
            return Err(deny);
        }

        tx.execute(
            "INSERT INTO proto_delegations(hub, coglet, purpose, device, generation, signed, active)
             VALUES(?1, ?2, 'delegation', ?3, ?4, ?5, 1)",
            params![
                hub_str,
                input.target,
                device_str,
                delegation_gen.to_string(),
                signed_text
            ],
        )?;

        let expires_str = effective_expires.to_string();
        let gen_str = input.grant_generation.to_string();
        for method in input.admitted_methods {
            tx.execute(
                "INSERT INTO proto_grants(peer, method, target, expires, generation)
                 VALUES(?1, ?2, ?3, ?4, ?5)",
                params![hub_str, method, input.target, expires_str, gen_str],
            )?;
            tx.execute(
                "INSERT INTO proto_scopes(peer, actor, ticket, method, target, expires, generation)
                 VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
                params![
                    hub_str,
                    input.scope.actor,
                    ticket_str,
                    method,
                    input.target,
                    expires_str,
                    gen_str
                ],
            )?;
        }

        tx.execute(
            "INSERT INTO proto_dynamic_targets(hub, target, pin_json, grants_json, operation_id, intent, actor, ticket)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
            params![
                hub_str,
                input.target,
                pin_text,
                grants_text,
                input.operation_id,
                input.intent,
                input.scope.actor,
                ticket_str
            ],
        )?;

        let receipt = json!({
            "operation_id": input.operation_id,
            "state": "applied",
            "step": 0,
            "error": Value::Null,
        });
        let receipt_text = serde_json::to_string(&receipt).map_err(|_| AuthorityError::Storage)?;
        tx.execute(
            "INSERT INTO proto_provision_receipts(peer, operation_id, target, intent, actor, ticket, receipt_json)
             VALUES(?1, ?2, ?3, ?4, ?5, ?6, ?7)",
            params![
                hub_str,
                input.operation_id,
                input.target,
                input.intent,
                input.scope.actor,
                ticket_str,
                receipt_text
            ],
        )?;

        // Freshly recheck clock immediately before commit (including approval expiry).
        let after = trusted_clock().ok_or(AuthorityError::PermissionDenied)?;
        if after >= effective_expires || input.approval_expires.is_some_and(|exp| after >= exp) {
            return Err(deny);
        }
        tx.commit()?;
        Ok(receipt)
    }

    /// Re-verify active connection-scoped `hub.provision` grant/scope/ticket for
    /// `hub.receipt` disclosure.
    pub fn authorize_provision_receipt(
        &self,
        hub: EndpointId,
        scope: &Scope,
        min_grant_generation: u64,
        trusted_clock: impl Fn() -> Option<u64>,
    ) -> Result<()> {
        let now = trusted_clock().ok_or(AuthorityError::PermissionDenied)?;
        if !scope.valid() || min_grant_generation == 0 {
            return Err(AuthorityError::PermissionDenied);
        }
        let mut state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        authorize_provision_in(&tx, &hub.to_string(), scope, min_grant_generation, now)?;
        Ok(())
    }

    pub fn load_dynamic_targets(&self, hub: EndpointId) -> Result<Vec<DynamicTargetRecord>> {
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let mut stmt = state.db.prepare(
            "SELECT target, pin_json, grants_json, operation_id, intent, actor, ticket
             FROM proto_dynamic_targets
             WHERE hub=?1
             ORDER BY target ASC",
        )?;
        let rows = stmt.query_map([hub.to_string()], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, String>(2)?,
                r.get::<_, String>(3)?,
                r.get::<_, String>(4)?,
                r.get::<_, String>(5)?,
                r.get::<_, String>(6)?,
            ))
        })?;
        let mut out = Vec::new();
        for row in rows {
            let (target, pin_text, grants_text, operation_id, intent, actor, ticket) = row?;
            let pin_json: Value =
                serde_json::from_str(&pin_text).map_err(|_| AuthorityError::Storage)?;
            let grants_json: Value =
                serde_json::from_str(&grants_text).map_err(|_| AuthorityError::Storage)?;
            out.push(DynamicTargetRecord {
                target,
                pin_json,
                grants_json,
                operation_id,
                intent,
                actor,
                ticket: (!ticket.is_empty()).then_some(ticket),
            });
        }
        Ok(out)
    }

    pub fn provision_receipt_for_scope(
        &self,
        hub: EndpointId,
        target: &str,
        operation_id: &str,
        scope: &Scope,
    ) -> Result<Option<Value>> {
        if !scope.valid() || !valid("correlation-id", &json!(operation_id)) {
            return Err(AuthorityError::InvalidArgument);
        }
        let state = self.0.lock().map_err(|_| AuthorityError::Storage)?;
        let ticket_str = scope.ticket.as_deref().unwrap_or_default();
        let row: Option<String> = state
            .db
            .query_row(
                "SELECT receipt_json FROM proto_provision_receipts
                 WHERE peer=?1 AND target=?2 AND operation_id=?3 AND actor=?4 AND ticket=?5",
                params![
                    hub.to_string(),
                    target,
                    operation_id,
                    scope.actor,
                    ticket_str
                ],
                |r| r.get(0),
            )
            .optional()?;
        row.map(|text| serde_json::from_str(&text).map_err(|_| AuthorityError::Storage))
            .transpose()
    }
}

pub(super) fn authorize_provision_in(
    tx: &rusqlite::Transaction<'_>,
    hub_str: &str,
    scope: &Scope,
    min_grant_generation: u64,
    now: u64,
) -> Result<(u64, u64)> {
    let ticket_str = scope.ticket.as_deref().unwrap_or_default();
    let auth_row: Option<(String, String, String, String)> = tx
        .query_row(
            "SELECT g.expires, g.generation, s.expires, s.generation
             FROM proto_scopes s
             JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target
             JOIN proto_peers p ON p.peer=s.peer
             WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3
               AND s.method='hub.provision' AND s.target=''
               AND NOT EXISTS(
                   SELECT 1 FROM proto_ended_tickets e
                   WHERE e.actor=s.actor AND e.ticket=s.ticket
               )",
            params![hub_str, scope.actor, ticket_str],
            |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
        )
        .optional()?;
    let (ge, gg, se, sg) = auth_row.ok_or(AuthorityError::PermissionDenied)?;
    let grant_expiry = ge
        .parse::<u64>()
        .map_err(|_| AuthorityError::PermissionDenied)?;
    let scope_expiry = se
        .parse::<u64>()
        .map_err(|_| AuthorityError::PermissionDenied)?;
    let grant_gen = gg
        .parse::<u64>()
        .map_err(|_| AuthorityError::PermissionDenied)?;
    let scope_gen = sg
        .parse::<u64>()
        .map_err(|_| AuthorityError::PermissionDenied)?;
    if now >= grant_expiry
        || now >= scope_expiry
        || grant_gen < min_grant_generation
        || scope_gen < min_grant_generation
    {
        return Err(AuthorityError::PermissionDenied);
    }
    Ok((grant_expiry, scope_expiry))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::signing;
    use iroh::SecretKey;
    use std::time::Duration;

    fn delegation(
        key: &SecretKey,
        hub: EndpointId,
        device: EndpointId,
        generation: u64,
        expires: u64,
        methods: &[&str],
    ) -> (String, Value) {
        let coglet = format!("coglet:{}", key.public());
        let statement = json!({
            "purpose": "delegation",
            "hub": hub.to_string(),
            "device": device.to_string(),
            "coglet": coglet,
            "generation": generation,
            "expires": expires,
            "methods": methods,
        });
        let sig = key.sign(&signing::preimage("delegation", &statement).unwrap());
        (
            coglet,
            json!({
                "statement": statement,
                "signer": key.public().to_string(),
                "signature": hex::encode(sig.to_bytes()),
            }),
        )
    }

    #[test]
    fn provision_requires_grant_enforces_idempotency_conflict_and_quota() {
        let auth = Authority::open(":memory:").unwrap();
        let hub = SecretKey::from_bytes(&[1; 32]).public();
        let device = SecretKey::from_bytes(&[2; 32]).public();
        let c1_key = SecretKey::from_bytes(&[3; 32]);
        let c2_key = SecretKey::from_bytes(&[4; 32]);
        let actor = format!("hub:{hub}");
        let scope = Scope {
            actor: actor.clone(),
            ticket: None,
        };
        let methods = vec!["hub.status".to_owned(), "manage.patch".to_owned()];
        let (c1, del1) = delegation(
            &c1_key,
            hub,
            device,
            1,
            500,
            &["hub.status", "manage.patch"],
        );
        let (c2, del2) = delegation(
            &c2_key,
            hub,
            device,
            1,
            500,
            &["hub.status", "manage.patch"],
        );

        // Without peer enrollment / hub.provision grant -> permission_denied.
        let err = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c1,
                    scope: &scope,
                    provision_grant_generation: 1,
                    max_targets: 1,
                    operation_id: &"11".repeat(16),
                    intent: &"aa".repeat(32),
                    delegation: &del1,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c1, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap_err();
        assert_eq!(
            err,
            ProvisionStoreError::Authority(AuthorityError::PermissionDenied)
        );

        // Enroll hub with connection-scoped hub.provision grant + matching scope.
        let prov_grant = Grant {
            method: crate::provision::METHOD.into(),
            target: None,
            expires: 400,
            generation: 2,
        };
        auth.open_window(Duration::from_secs(60)).unwrap();
        let inv = auth
            .issue_invite(hub, Duration::from_secs(60), vec![prov_grant.clone()])
            .unwrap();
        auth.enroll(hub, Some(&inv)).unwrap();
        auth.provision_scope(hub, &scope, &prov_grant).unwrap();

        // Provisioning with generation below required minimum -> permission_denied.
        let err = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c1,
                    scope: &scope,
                    provision_grant_generation: 3,
                    max_targets: 1,
                    operation_id: &"11".repeat(16),
                    intent: &"aa".repeat(32),
                    delegation: &del1,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c1, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap_err();
        assert_eq!(
            err,
            ProvisionStoreError::Authority(AuthorityError::PermissionDenied)
        );

        // Succeeds with valid generation; identical retry returns same receipt.
        let r1 = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c1,
                    scope: &scope,
                    provision_grant_generation: 2,
                    max_targets: 1,
                    operation_id: &"11".repeat(16),
                    intent: &"aa".repeat(32),
                    delegation: &del1,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c1, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap();
        assert_eq!(r1["state"], "applied");
        let r1_retry = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c1,
                    scope: &scope,
                    provision_grant_generation: 2,
                    max_targets: 1,
                    operation_id: &"11".repeat(16),
                    intent: &"aa".repeat(32),
                    delegation: &del1,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c1, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap();
        assert_eq!(r1, r1_retry);

        // Same operation_id with differing intent -> Conflict.
        let err = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c1,
                    scope: &scope,
                    provision_grant_generation: 2,
                    max_targets: 1,
                    operation_id: &"11".repeat(16),
                    intent: &"bb".repeat(32),
                    delegation: &del1,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c1, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap_err();
        assert_eq!(err, ProvisionStoreError::Conflict);

        // Second target exceeds max_targets=1 -> ResourceExhausted.
        let err = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c2,
                    scope: &scope,
                    provision_grant_generation: 2,
                    max_targets: 1,
                    operation_id: &"22".repeat(16),
                    intent: &"cc".repeat(32),
                    delegation: &del2,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c2, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap_err();
        assert_eq!(
            err,
            ProvisionStoreError::Authority(AuthorityError::ResourceExhausted)
        );
        assert_eq!(auth.load_dynamic_targets(hub).unwrap().len(), 1);

        // Revoking hub.provision denies BOTH idempotent retry AND receipt authorization.
        {
            let mut st = auth.0.lock().unwrap();
            let tx = st.db.transaction().unwrap();
            Authority::revoke_grant_in(&tx, hub, crate::provision::METHOD, None, 3).unwrap();
            tx.commit().unwrap();
        }
        let retry_revoked = auth
            .provision_dynamic_target(
                DynamicProvisionInput {
                    hub,
                    device,
                    target: &c1,
                    scope: &scope,
                    provision_grant_generation: 2,
                    max_targets: 1,
                    operation_id: &"11".repeat(16),
                    intent: &"aa".repeat(32),
                    delegation: &del1,
                    admitted_methods: &methods,
                    grant_generation: 1,
                    approval_expires: None,
                    pin_json: &json!({"grant_generation": 1}),
                    grants_json: &json!({"coglet": c1, "operations": [], "resources": []}),
                },
                || Some(100),
            )
            .unwrap_err();
        assert_eq!(
            retry_revoked,
            ProvisionStoreError::Authority(AuthorityError::PermissionDenied)
        );
        assert_eq!(
            auth.authorize_provision_receipt(hub, &scope, 2, || Some(100))
                .unwrap_err(),
            AuthorityError::PermissionDenied
        );

        // `hub.provision` is globally forbidden inside any delegation statement.
        let (_, bad_del) = delegation(&c2_key, hub, device, 1, 500, &["hub.provision"]);
        assert!(
            signing::delegation_methods(&bad_del, &c2_key.public().to_string(), Some(100)).is_err()
        );
    }
}
