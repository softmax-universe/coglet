//! Local configuration execution holds State → boundary → Authority through
//! commit. Network polling uses the same State → boundary order and freshly
//! intersects exact grant generations, so a committed revoke fences future polls.
use super::*;
use crate::operator::{
    PeerIdentity, Request,
    service::{Provisioning, common_error, dynamic::DynamicEnrollment},
};
use coglet_proto::authority::{LocalConfiguration, LocalInvite};
use rusqlite::Transaction;

mod provision;
pub(crate) mod paired;
pub use provision::SpawnPolicy;

impl Kernel {
    /// Explicit trusted-local rotation for an already registered target. Only
    /// the signed delegation changes; ownership, grants and event/action policy
    /// remain immutable. No remote signature automatically invokes this API.
    pub async fn rotate_registration_delegation(
        &self,
        expected: Registration,
        replacement: Registration,
    ) -> Result<()> {
        self.work(move |s| {
            let mut policy = replacement.clone();
            policy.delegation = expected.delegation.clone();
            if policy != expected { return Err(Error::Denied); }
            let device = replacement.device.parse().map_err(|_| Error::Invalid)?;
            s.authority.configure_local(|_| -> Result<()> {
                let tx = s.store.db.transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)?;
                let text: String = tx.query_row("SELECT config FROM registry WHERE target=?1", [&replacement.coglet], |r|r.get(0)).optional()?.ok_or(Error::Denied)?;
                let current: Registration = serde_json::from_str(&text)?;
                if current == replacement {
                    // An exact retry cannot resurrect a revoked or superseded proof.
                    Authority::authorize_publication_in(&tx,s.hub,device,&replacement.coglet,&replacement.delegation,|| (s.clock)())?;
                    return Ok(());
                }
                if current != expected { return Err(Error::Conflict(0)); }
                Authority::rotate_delegation_in(&tx,s.hub,device,&replacement.coglet,&expected.delegation,&replacement.delegation,replacement.grant_generation,device,|| (s.clock)())?;
                if tx.execute("UPDATE registry SET config=?2 WHERE target=?1",params![replacement.coglet,serde_json::to_string(&replacement)?])? != 1 { return Err(Error::Denied); }
                audit(&tx,json!({"method":"operator.rotate_registration_delegation","target":replacement.coglet,"peer":replacement.device,"generation":replacement.delegation["statement"]["generation"],"outcome":"registered"}))?;
                tx.commit()?;
                Ok(())
            })
        }).await
    }
}

fn grant(p: &Value) -> Result<Grant> {
    Ok(Grant {
        method: p["method"].as_str().ok_or(Error::Invalid)?.into(),
        target: p["target"].as_str().map(str::to_owned),
        generation: p["generation"].as_u64().ok_or(Error::Invalid)?,
        expires: p["expires_unix_s"].as_u64().ok_or(Error::Invalid)?,
    })
}
fn node(p: &Value, field: &str) -> Result<EndpointId> {
    p[field]
        .as_str()
        .ok_or(Error::Invalid)?
        .parse()
        .map_err(|_| Error::Invalid)
}
fn apply_configuration(
    tx: &Transaction<'_>,
    live: &mut LocalConfiguration,
    request: &Request,
    now: Option<u64>,
) -> Result<Value> {
    let r = request.value();
    let p = &r["params"];
    match r["op"].as_str() {
        Some("peer.policy.admit_pair") => paired::admit_in(tx, p),
        Some("memory.source.bind") => {
            crate::memory_boundary::bind_in(tx, &serde_json::from_value(p.clone())?)?;
            Ok(Value::Null)
        }
        Some("memory.grant.provision" | "memory.grant.revoke") => {
            crate::memory_boundary::grant_in(
                tx,
                &serde_json::from_value(p.clone())?,
                r["op"] == "memory.grant.revoke",
                now,
            )?;
            Ok(Value::Null)
        }
        Some("worker.capability.grant") => {
            let cap: crate::mail_routing::HubWorkerCapability = serde_json::from_value(p.clone())?;
            crate::mail_routing::grant_worker_capability_in(tx, &cap)?;
            Ok(Value::Null)
        }
        Some("worker.capability.revoke") => {
            let sup = p["supervisor"].as_str().ok_or(Error::Invalid)?;
            let wrk = p["worker"].as_str().ok_or(Error::Invalid)?;
            let removed = crate::mail_routing::revoke_worker_capability_in(tx, sup, wrk)?;
            Ok(json!({ "removed": removed }))
        }
        Some("grant.provision") => {
            let peer = node(p, "peer")?;
            let g = grant(p)?;
            let old: Option<(String, String)> = tx.query_row(
                "SELECT expires,generation FROM proto_grants WHERE peer=?1 AND method=?2 AND target=?3",
                params![peer.to_string(), g.method, g.target.as_deref().unwrap_or_default()],
                |r| Ok((r.get(0)?, r.get(1)?)),
            ).optional()?;
            Authority::configure_grant_in(tx, peer, &g, now)?;
            if old.is_some_and(|(e, generation)| {
                e != g.expires.to_string() || generation != g.generation.to_string()
            }) {
                crate::operator::private::attach_purge_authority_in(
                    tx,
                    &peer.to_string(),
                    g.target.as_deref(),
                    Some(&g.method),
                )?;
            }
            if let (Some((table, _)), true) =
                (super::connection_grant(&g.method), g.target.is_none())
            {
                tx.execute(
                    &format!("INSERT INTO {table}(peer,generation) VALUES(?1,?2) ON CONFLICT(peer) DO UPDATE SET generation=excluded.generation"),
                    params![peer.to_string(), g.generation.to_string()],
                )?;
            }
            Ok(Value::Null)
        }
        Some("grant.revoke") => {
            let method = p["method"].as_str().ok_or(Error::Invalid)?;
            let target = p["target"].as_str();
            Authority::revoke_grant_in(
                tx,
                node(p, "peer")?,
                method,
                target,
                p["generation"].as_u64().ok_or(Error::Invalid)?,
            )?;
            if let (Some((table, _)), None) = (super::connection_grant(method), target) {
                tx.execute(
                    &format!("DELETE FROM {table} WHERE peer=?1"),
                    [node(p, "peer")?.to_string()],
                )?;
            }
            if method == "hub.events"
                && let Some(coglet) = target
            {
                crate::mail_routing::revoke_all_for_coglet_in(tx, coglet)?;
            }
            crate::operator::private::attach_purge_authority_in(
                tx,
                &node(p, "peer")?.to_string(),
                target,
                Some(method),
            )?;
            Ok(Value::Null)
        }
        Some("enrollment.window") => {
            live.window_in(
                tx,
                r["operation_id"].as_str().ok_or(Error::Invalid)?,
                p["duration_ms"].as_u64().ok_or(Error::Invalid)?,
            )?;
            Ok(r["operation_id"].clone())
        }
        Some("enrollment.invite") => {
            let peer = node(p, "expected_device")?;
            // Revocation blocks re-enrollment until `peer.allow` lifts it.
            let revoked: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM revoked_peers WHERE peer=?1)",
                [peer.to_string()],
                |r| r.get(0),
            )?;
            if revoked {
                return Err(Error::Denied);
            }
            let grants = p["grants"]
                .as_array()
                .ok_or(Error::Invalid)?
                .iter()
                .map(grant)
                .collect::<Result<Vec<_>>>()?;
            live.invite_in(
                tx,
                LocalInvite {
                    window_id: p["window_id"].as_str().ok_or(Error::Invalid)?,
                    peer,
                    hash: p["secret_sha256"].as_str().ok_or(Error::Invalid)?,
                    ttl_ms: p["ttl_ms"].as_u64().ok_or(Error::Invalid)?,
                    grants: &grants,
                },
                now,
            )?;
            for g in &grants {
                if let (Some((table, _)), true) =
                    (super::connection_grant(&g.method), g.target.is_none())
                {
                    // Two pending invites must not give the same runtime
                    // incompatible expected generations. Preserve the legacy
                    // trusted-local provisioning invariant in this transaction.
                    let old: Option<String> = tx
                        .query_row(
                            &format!("SELECT generation FROM {table} WHERE peer=?1"),
                            [peer.to_string()],
                            |r| r.get(0),
                        )
                        .optional()?;
                    if old.is_some_and(|v| v != g.generation.to_string()) {
                        return Err(Error::Conflict(0));
                    }
                    tx.execute(
                        &format!("INSERT OR IGNORE INTO {table}(peer,generation) VALUES(?1,?2)"),
                        params![peer.to_string(), g.generation.to_string()],
                    )?;
                }
            }
            Ok(r["operation_id"].clone())
        }
        _ => Err(Error::Denied),
    }
}
impl Kernel {
    pub(crate) async fn operator_configuration(
        &self,
        peer: PeerIdentity,
        request: Request,
        provisioning: Provisioning,
        dynamic: DynamicEnrollment,
    ) -> Result<Value> {
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            if !provisioning.permits_with_dynamic(peer, &request, &dynamic) {
                return Err(Error::Denied);
            }
            let admitted = s.store.operator_admit(peer, &request)?;
            if admitted["receipt"]["state"] != "queued" {
                return Ok(admitted);
            }
            let result = s.authority.configure_local(|live| {
                s.store.operator_finish(peer.uid, &request, None, |tx| {
                    let result = apply_configuration(tx, live, &request, (s.clock)())?;
                    audit(
                        tx,
                        json!({"method":"operator.configuration","actor":provisioning.actor,
                        "uid":peer.uid,"operation_id":request.value()["operation_id"]}),
                    )?;
                    Ok(result)
                })
            });
            let result = match result {
                Err(
                    error @ (Error::Conflict(_)
                    | Error::Denied
                    | Error::Invalid
                    | Error::Authority(
                        AuthorityError::PermissionDenied
                        | AuthorityError::Unauthenticated
                        | AuthorityError::InvalidArgument,
                    )),
                ) => {
                    // The effect transaction has rolled back. A semantic failure
                    // gets its own durable receipt, never partial configuration.
                    s.store
                        .operator_finish(peer.uid, &request, Some(common_error(&error)), |_| {
                            Ok(Value::Null)
                        })
                }
                other => other,
            };
            match result {
                Ok(response) => {
                    changed.send_modify(|v| *v = v.wrapping_add(1));
                    Ok(response)
                }
                // Admission already committed, including when failure receipt
                // auditing failed. Do not mislabel this as preadmission rejection.
                // Identical retry resumes the retained queued configuration.
                Err(Error::Storage(_) | Error::Authority(AuthorityError::Storage)) => Ok(admitted),
                other => other,
            }
        })
        .await
    }
}
