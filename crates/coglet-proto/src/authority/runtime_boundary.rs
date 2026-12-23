//! Serialize runtime application with authority revocation, including other DB connections.
use super::*;
use serde_json::Value;

#[cfg(test)]
mod receipt_tests;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod window_tests;

/// Checked authority bounds borrowed from the caller's writer transaction.
///
/// This is not an independently transferable authorization or a private-audience
/// grant. Retain the transaction's writer fence through the effect, do not mutate
/// its authority rows after admission, and call `check_at` with freshly sampled
/// trusted time immediately before each effect. This gate performs no SQL and
/// acquires no locks. The transaction borrow prevents safe commit/rollback while
/// the window is still in use.
///
/// ```compile_fail,E0505
/// use coglet_proto::authority::{Authority, Grant, Scope};
/// fn commit_before_effect(
///     tx: rusqlite::Transaction<'_>, hub: iroh::EndpointId,
///     device: iroh::EndpointId, coglet: &str, scope: &Scope, grant: &Grant,
/// ) {
///     let window = Authority::authorize_runtime_window_in(
///         &tx, hub, device, coglet, scope, grant, 13, Some(50),
///     ).unwrap();
///     tx.commit().unwrap(); // cannot consume a still-borrowed transaction
///     window.check_at(Some(51)).unwrap();
/// }
/// ```
#[must_use]
pub struct RuntimeAuthorizationWindow<'tx, 'db> {
    not_before: u64,
    expires: u64,
    transaction: std::marker::PhantomData<&'tx rusqlite::Transaction<'db>>,
}

impl RuntimeAuthorizationWindow<'_, '_> {
    pub fn expires_at(&self) -> u64 {
        self.expires
    }
    /// Fail closed on missing time, rollback, or the exclusive expiry boundary.
    pub fn check_at(&self, now: Option<u64>) -> Result<()> {
        match now {
            Some(now) if self.not_before <= now && now < self.expires => Ok(()),
            _ => Err(AuthorityError::PermissionDenied),
        }
    }
}

#[test]
fn filesystem_only_boundary_collision_fences_present_ledgers_and_storage_errors() {
    let db = Connection::open_in_memory().unwrap();
    let hub = iroh::SecretKey::from_bytes(&[2; 32]).public();
    let id = "02".repeat(16);
    let target = format!("coglet:{hub}");
    assert!(!operation_collision(&db, hub, &id, &target).unwrap());
    for table in [
        "proto_patch_operations",
        "proto_git_operations",
        "proto_patch_cancellations",
        "proto_provision_receipts",
    ] {
        db.execute_batch(&format!(
            "CREATE TABLE {table}(peer TEXT,operation_id TEXT,target TEXT)"
        ))
        .unwrap();
        assert!(!operation_collision(&db, hub, &id, &target).unwrap());
        db.execute(
            &format!("INSERT INTO {table} VALUES(?1,?2,?3)"),
            params![hub.to_string(), id, target],
        )
        .unwrap();
        assert!(operation_collision(&db, hub, &id, &target).unwrap());
        assert!(!operation_collision(&db, hub, &"03".repeat(16), &target).unwrap());
        db.execute(&format!("DELETE FROM {table}"), []).unwrap();
    }
    db.execute_batch(
        "DROP TABLE proto_git_operations; CREATE TABLE proto_git_operations(broken TEXT)",
    )
    .unwrap();
    assert!(operation_collision(&db, hub, &id, &target).is_err());
}

// New filesystem-only peers need not create the retired Git ledger. Preserve
// collision fencing for every ledger actually present in the SAME transaction;
// missing optional tables are distinct from storage/schema/query failures.
pub(super) fn operation_collision(
    db: &Connection,
    hub: EndpointId,
    id: &str,
    target: &str,
) -> std::result::Result<bool, String> {
    for table in [
        "proto_patch_operations",
        "proto_git_operations",
        "proto_patch_cancellations",
        "proto_provision_receipts",
    ] {
        let exists: bool = db
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM sqlite_master WHERE type='table' AND name=?1)",
                [table],
                |r| r.get(0),
            )
            .map_err(|_| "authority storage unavailable")?;
        if !exists {
            continue;
        }
        let found: bool = db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE peer=?1 AND operation_id=?2 AND target=?3)"),params![hub.to_string(),id,target],|r|r.get(0)).map_err(|_| "authority storage unavailable")?;
        if found {
            return Ok(true);
        }
    }
    Ok(false)
}

impl Authority {
    /// Intersect enrollment, exact actor scope and current signed delegation in
    /// the caller's existing sole-Store IMMEDIATE transaction. This does not
    /// authenticate an administrator or authorize a private audience. The caller
    /// must retain the writer fence through its effect and resample trusted time
    /// immediately before publication. No Authority mutex is acquired, avoiding
    /// inversion with an independently waiting Authority writer.
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_runtime_in(
        tx: &rusqlite::Transaction<'_>,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        now: Option<u64>,
    ) -> Result<()> {
        Self::authorize_runtime_window_in(
            tx,
            hub,
            device,
            coglet,
            scope,
            grant,
            delegation_generation,
            now,
        )
        .map(|_| ())
    }

    /// As `authorize_runtime_in`, retaining the checked database expiry bounds
    /// for SQL-free immediate-before-effect checks in this same transaction.
    /// The passed grant selects the method, target and generation; its expiry
    /// is not authority. Current grant/scope rows and signed bytes set the bound.
    #[allow(clippy::too_many_arguments)]
    pub fn authorize_runtime_window_in<'tx, 'db>(
        tx: &'tx rusqlite::Transaction<'db>,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        now: Option<u64>,
    ) -> Result<RuntimeAuthorizationWindow<'tx, 'db>> {
        let deny = AuthorityError::PermissionDenied;
        let now = now.ok_or(AuthorityError::PermissionDenied)?;
        if tx.is_autocommit()
            || grant.target.as_deref() != Some(coglet)
            || !scope.valid()
            || !valid("hub-method", &serde_json::json!(grant.method))
        {
            return Err(deny);
        }
        // Acquire the SQLite writer fence BEFORE the first authority read. A
        // Deferred transaction is not a lease: after an earlier read, upgrading
        // a stale WAL snapshot fails instead of authorizing revoked state. This
        // zero-row write changes no enrollment data but reserves the writer.
        tx.execute("UPDATE proto_peers SET peer=peer WHERE 0", [])?;
        let row: Option<(String, String, String, String)> = tx.query_row(
            "SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?4 AND s.target=?5 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",
            params![hub.to_string(),scope.actor,scope.ticket.as_deref().unwrap_or_default(),grant.method,coglet],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional()?;
        let (ge, gg, se, sg) = row.ok_or(AuthorityError::PermissionDenied)?;
        let grant_expiry = ge
            .parse::<u64>()
            .map_err(|_| AuthorityError::PermissionDenied)?;
        let scope_expiry = se
            .parse::<u64>()
            .map_err(|_| AuthorityError::PermissionDenied)?;
        if now >= grant_expiry
            || now >= scope_expiry
            || gg.parse::<u64>() != Ok(grant.generation)
            || sg.parse::<u64>() != Ok(grant.generation)
        {
            return Err(deny);
        }
        let raw: Option<String> = tx.query_row(
            "SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3",
            params![hub.to_string(),coglet,device.to_string()], |r| r.get(0),
        ).optional()?;
        let signed: Value = serde_json::from_str(&raw.ok_or(AuthorityError::PermissionDenied)?)
            .map_err(|_| AuthorityError::Storage)?;
        let (current_generation, methods) =
            delegation::verified_methods(hub, device, coglet, &signed, || Some(now))?;
        if current_generation != delegation_generation
            || !signed["statement"]["methods"]
                .as_array()
                .is_some_and(|methods| methods.iter().any(|m| m == &grant.method))
        {
            return Err(deny);
        }
        let delegation_expiry = signed["statement"]["expires"]
            .as_u64()
            .ok_or(AuthorityError::PermissionDenied)?;
        // Verification accepts dated aliases in signed bytes. Even when the
        // requested method is canonical, any such alias bounds this proof.
        let alias_expiry = if signed["statement"]["methods"]
            .as_array()
            .is_some_and(|raw| {
                raw.iter()
                    .zip(&methods)
                    .any(|(raw, method)| raw.as_str() != Some(method))
            }) {
            crate::manage_names::ALIAS_CUTOFF_UNIX_SECONDS
        } else {
            u64::MAX
        };
        let window = RuntimeAuthorizationWindow {
            not_before: now,
            expires: grant_expiry
                .min(scope_expiry)
                .min(delegation_expiry)
                .min(alias_expiry),
            transaction: std::marker::PhantomData,
        };
        window.check_at(Some(now))?;
        Ok(window)
    }

    /// Local runtime application guard. The callback must not call Authority or
    /// accepted-ref APIs (the same write lock is held). It receives the current
    /// operator-provisioned delegation, not a proof chosen by the remote caller.
    /// The callback owns its durable runtime receipt; no SQL mutation is implied.
    /// It also receives a `recheck` gate that samples trusted time again and
    /// fails closed unless that time is still inside the originally verified
    /// grant, scope and signed delegation windows. Call it immediately before
    /// each externally visible effect, after any wait for another lock or
    /// expensive work: the SQL guard stays held while the callback runs.
    #[allow(clippy::too_many_arguments)]
    pub fn runtime_boundary<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        expected_ref: Option<&Value>,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        self.runtime_boundary_operation(
            hub,
            device,
            coglet,
            scope,
            grant,
            delegation_generation,
            expected_ref,
            None,
            clock,
            apply,
        )
    }

    /// As runtime_boundary, additionally fences lifecycle IDs against the Git
    /// ledger under the same SQL write guard as the caller's WAL effect.
    #[allow(clippy::too_many_arguments)]
    pub fn runtime_boundary_operation<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        expected_ref: Option<&Value>,
        operation_id: Option<&str>,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        self.runtime_boundary_obligation(
            hub,
            device,
            coglet,
            scope,
            grant,
            delegation_generation,
            expected_ref,
            operation_id,
            None,
            clock,
            apply,
        )
    }

    /// As the ordinary runtime guard, with an additional exact stop obligation
    /// checked in the SAME SQL snapshot and immediate-before-effect time gate.
    #[allow(clippy::too_many_arguments)]
    pub fn runtime_boundary_obligation<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        expected_ref: Option<&Value>,
        operation_id: Option<&str>,
        obligation: Option<(&Scope, &Grant, &str)>,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        self.boundary_core(
            hub,
            device,
            coglet,
            scope,
            grant,
            delegation_generation,
            expected_ref,
            None,
            operation_id,
            obligation,
            None,
            None,
            clock,
            |proof, recheck, _| apply(proof, recheck),
        )
    }

    /// Receipt publication requires BOTH its lookup grant and the original
    /// operation's grant in one durable writer snapshot. Neither a previously
    /// sampled lookup nor nested Authority calls can provide that guarantee.
    #[allow(clippy::too_many_arguments)]
    pub fn runtime_boundary_receipt<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        original: &Grant,
        receipt: &Grant,
        delegation_generation: u64,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        if receipt.method != "hub.receipt" {
            return Err("permission_denied".into());
        }
        // Historical code-push receipts do not acquire a new delegation for a
        // removed method. Require the current receipt delegation plus the exact
        // retained push grant/scope; this is lookup, never push admission.
        let retired_push = crate::retired_method::RetiredMethod::parse(&original.method)
            == Some(crate::retired_method::RetiredMethod::CodePush);
        let (primary, additional) = if retired_push {
            (receipt, original)
        } else {
            (original, receipt)
        };
        self.boundary_core(
            hub,
            device,
            coglet,
            scope,
            primary,
            delegation_generation,
            None,
            None,
            None,
            None,
            Some(additional),
            None,
            clock,
            |proof, recheck, _| apply(proof, recheck),
        )
    }

    /// A `hub.provision` receipt has no per-target grant for its original
    /// method: that authority is connection-scoped. Publication requires it, at
    /// `min_provision_generation` or later, and the target's `hub.receipt` grant
    /// in one durable writer snapshot.
    #[allow(clippy::too_many_arguments)]
    pub fn runtime_boundary_provision_receipt<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        receipt: &Grant,
        min_provision_generation: u64,
        delegation_generation: u64,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        if receipt.method != "hub.receipt" || min_provision_generation == 0 {
            return Err("permission_denied".into());
        }
        self.boundary_core(
            hub,
            device,
            coglet,
            scope,
            receipt,
            delegation_generation,
            None,
            None,
            None,
            None,
            None,
            Some(min_provision_generation),
            clock,
            |proof, recheck, _| apply(proof, recheck),
        )
    }

    /// Initial `hub.install` consumption of a staged manage.patch. Under the SQL
    /// writer it re-derives the EXACT original patch operation (request, signed
    /// bytes, pins, scope, digest) from retained custody, requires its applied
    /// terminal receipt and `initial` to be the staged tree, then samples current
    /// install grant/scope/delegation. `PatchStore::staged` is not an authority.
    #[allow(clippy::too_many_arguments)]
    pub fn runtime_boundary_install_patch<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        initial_tree: &str,
        operation_id: &str,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
            &patches::InstallPatch,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        if grant.method != "hub.install" || !valid("hub-hash", &serde_json::json!(initial_tree)) {
            return Err("permission_denied".into());
        }
        self.boundary_core(
            hub,
            device,
            coglet,
            scope,
            grant,
            delegation_generation,
            None,
            Some(initial_tree),
            Some(operation_id),
            None,
            None,
            None,
            clock,
            |proof, recheck, patch| apply(proof, recheck, patch.as_ref().expect("requested")),
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn boundary_core<T>(
        &self,
        hub: EndpointId,
        device: EndpointId,
        coglet: &str,
        scope: &Scope,
        grant: &Grant,
        delegation_generation: u64,
        expected_ref: Option<&Value>,
        expected_tree: Option<&str>,
        operation_id: Option<&str>,
        obligation: Option<(&Scope, &Grant, &str)>,
        receipt_grant: Option<&Grant>,
        provision_generation: Option<u64>,
        clock: impl Fn() -> Option<u64>,
        apply: impl FnOnce(
            &Value,
            &dyn Fn() -> std::result::Result<u64, String>,
            Option<patches::InstallPatch>,
        ) -> std::result::Result<T, String>,
    ) -> std::result::Result<T, String> {
        let denied = || "permission_denied".to_owned();
        if grant.target.as_deref() != Some(coglet)
            || !scope.valid()
            || !valid("coglet-id", &serde_json::json!(coglet))
        {
            return Err(denied());
        }
        let _order = self.lock_runtime_order()?;
        let mut state = self.0.lock().map_err(|_| "authority storage unavailable")?;
        let tx = state
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|_| "authority storage unavailable")?;
        let now = clock().ok_or_else(denied)?;
        let method = grant_method(&grant.method, Some(now)).map_err(|_| denied())?;
        let row: Option<(String,String,String,String)> = tx.query_row(
            "SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?4 AND s.target=?5 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",
            params![hub.to_string(),scope.actor,scope.ticket.as_deref().unwrap_or_default(),method,coglet],
            |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
        ).optional().map_err(|_| "authority storage unavailable")?;
        let (grant_expiry, scope_expiry) = row
            .as_ref()
            .and_then(|(ge, _, se, _)| Some((ge.parse::<u64>().ok()?, se.parse::<u64>().ok()?)))
            .ok_or_else(denied)?;
        if !row.is_some_and(|(ge, gg, se, sg)| {
            ge.parse::<u64>().is_ok_and(|e| now < e)
                && se.parse::<u64>().is_ok_and(|e| now < e)
                && gg.parse::<u64>() == Ok(grant.generation)
                && sg.parse::<u64>() == Ok(grant.generation)
        }) {
            return Err(denied());
        }
        let raw: Option<String> = tx.query_row(
            "SELECT signed FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation' AND active=1 AND device=?3",
            params![hub.to_string(),coglet,device.to_string()], |r| r.get(0),
        ).optional().map_err(|_| "authority storage unavailable")?;
        let signed: Value = serde_json::from_str(&raw.ok_or_else(denied)?)
            .map_err(|_| "authority storage unavailable")?;
        let (current_generation, methods) =
            delegation::verified_methods(hub, device, coglet, &signed, || Some(now))
                .map_err(|_| denied())?;
        if current_generation != delegation_generation || !methods.iter().any(|m| m == method) {
            return Err(denied());
        }
        let mut receipt_expiry = u64::MAX;
        if let Some(receipt) = receipt_grant {
            let retained_push = crate::retired_method::RetiredMethod::parse(&receipt.method)
                == Some(crate::retired_method::RetiredMethod::CodePush);
            if (receipt.method != "hub.receipt" && !retained_push)
                || receipt.target.as_deref() != Some(coglet)
                || (!retained_push && !methods.iter().any(|m| m == "hub.receipt"))
            {
                return Err(denied());
            }
            let row: Option<(String, String, String, String)> = tx.query_row(
                "SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method=?5 AND s.target=?4 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",
                params![hub.to_string(),scope.actor,scope.ticket.as_deref().unwrap_or_default(),coglet,receipt.method],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
            ).optional().map_err(|_| "authority storage unavailable")?;
            let (ge, gg, se, sg) = row.ok_or_else(denied)?;
            let ge = ge.parse::<u64>().map_err(|_| denied())?;
            let se = se.parse::<u64>().map_err(|_| denied())?;
            if now >= ge
                || now >= se
                || gg.parse::<u64>() != Ok(receipt.generation)
                || sg.parse::<u64>() != Ok(receipt.generation)
            {
                return Err(denied());
            }
            receipt_expiry = ge.min(se);
        }
        let mut provision_expiry = u64::MAX;
        if let Some(minimum) = provision_generation {
            let (grant, scoped) = dynamic_targets::authorize_provision_in(
                &tx,
                &hub.to_string(),
                scope,
                minimum,
                now,
            )
            .map_err(|e| match e {
                AuthorityError::Storage => "authority storage unavailable".to_owned(),
                _ => denied(),
            })?;
            provision_expiry = grant.min(scoped);
        }
        if let Some(expected) = expected_ref {
            let current: Option<String> = tx.query_row(
                "SELECT signed FROM proto_accepted_refs WHERE hub=?1 AND coglet=?2 AND ref='refs/heads/hub' AND mode='authoritative'",
                params![hub.to_string(),coglet], |r| r.get(0),
            ).optional().map_err(|_| "authority storage unavailable")?;
            let current: Value = serde_json::from_str(&current.ok_or_else(denied)?)
                .map_err(|_| "authority storage unavailable")?;
            if &current != expected {
                return Err(denied());
            }
        }
        let installed = match expected_tree {
            Some(tree) => Some(
                patches::install_patch(&tx, hub, device, coglet, tree).map_err(|e| match e {
                    patches::StoreError::Storage => "authority storage unavailable".to_owned(),
                    _ => denied(),
                })?,
            ),
            None => None,
        };
        if let Some(id) = operation_id {
            let collision = operation_collision(&tx, hub, id, coglet)?;
            if collision {
                return Err("conflict".into());
            }
        }
        let mut obligation_expiry = u64::MAX;
        if let Some((stop_scope, stop_grant, id)) = obligation {
            if stop_grant.method != "hub.stop"
                || stop_grant.target.as_deref() != Some(coglet)
                || !stop_scope.valid()
                || !valid("correlation-id", &serde_json::json!(id))
                || !signed["statement"]["methods"]
                    .as_array()
                    .is_some_and(|m| m.iter().any(|v| v == "hub.stop"))
            {
                return Err(denied());
            }
            let row: Option<(String,String,String,String)> = tx.query_row(
                "SELECT g.expires,g.generation,s.expires,s.generation FROM proto_scopes s JOIN proto_grants g ON g.peer=s.peer AND g.method=s.method AND g.target=s.target JOIN proto_peers p ON p.peer=s.peer WHERE s.peer=?1 AND s.actor=?2 AND s.ticket=?3 AND s.method='hub.stop' AND s.target=?4 AND NOT EXISTS(SELECT 1 FROM proto_ended_tickets e WHERE e.actor=s.actor AND e.ticket=s.ticket)",
                params![hub.to_string(),stop_scope.actor,stop_scope.ticket.as_deref().unwrap_or_default(),coglet],
                |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?)),
            ).optional().map_err(|_| "authority storage unavailable")?;
            let (ge, gg, se, sg) = row.ok_or_else(denied)?;
            let ge = ge.parse::<u64>().map_err(|_| denied())?;
            let se = se.parse::<u64>().map_err(|_| denied())?;
            if now >= ge
                || now >= se
                || gg.parse::<u64>() != Ok(stop_grant.generation)
                || sg.parse::<u64>() != Ok(stop_grant.generation)
            {
                return Err(denied());
            }
            obligation_expiry = ge.min(se);
            let collision = operation_collision(&tx, hub, id, coglet)?;
            if collision {
                return Err("conflict".into());
            }
        }
        let alias_expiry = if method != grant.method
            || signed["statement"]["methods"]
                .as_array()
                .is_some_and(|raw| {
                    raw.iter()
                        .zip(&methods)
                        .any(|(raw, method)| raw.as_str() != Some(method))
                }) {
            crate::manage_names::ALIAS_CUTOFF_UNIX_SECONDS
        } else {
            u64::MAX
        };
        let delegation_expiry = signed["statement"]["expires"].as_u64();
        let recheck = || -> std::result::Result<u64, String> {
            let fresh = clock().ok_or_else(denied)?;
            if fresh < now
                || fresh >= grant_expiry
                || fresh >= scope_expiry
                || fresh >= receipt_expiry
                || fresh >= provision_expiry
                || fresh >= obligation_expiry
                || fresh >= alias_expiry
                || !delegation_expiry.is_some_and(|e| fresh < e)
            {
                return Err(denied());
            }
            Ok(fresh)
        };
        // Re-sample trusted time after signature work, immediately before apply.
        recheck()?;
        let result = apply(&signed, &recheck, installed);
        drop(tx); // rollback read-only transaction releases the cross-connection guard
        result
    }
}
