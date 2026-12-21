//! Live `coglet.register` and Router 2.3 `coglet.provision` operator execution (ADR-0054).
use super::*;
use coglet_proto::transport::Session;
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};

/// Opt-in router-local policy bounding live dynamic coglet registration and
/// provisioning over `operator.sock`. Absent by default (fail-closed).
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SpawnPolicy {
    /// Device node IDs eligible for dynamic coglet spawning.
    pub devices: Vec<String>,
    /// Maximum number of dynamically spawned coglets tracked on this hub (1..=64).
    pub max_targets: usize,
    /// Upper bound (Unix seconds) on grant/delegation expiry for spawned coglets.
    pub max_expires_unix_s: u64,
    /// Exact hub methods permitted inside a spawned coglet's delegation/grants.
    pub allowed_methods: Vec<String>,
    /// Auto-admitted non-private operation grants (no approval proof required).
    #[serde(default)]
    pub allowed_operations: Vec<String>,
    /// Auto-admitted exclusive resource grants (no approval proof required).
    #[serde(default)]
    pub allowed_resources: Vec<String>,
    /// Optional 64-hex Ed25519 public key whose signed approval proof may admit
    /// requests outside the auto-admit lists (or when `require_approval` is true).
    #[serde(default)]
    pub approval_signer: Option<String>,
    /// Additional operations permitted ONLY with a valid `approval_signer` proof.
    #[serde(default)]
    pub approved_operations: Vec<String>,
    /// Additional resources permitted ONLY with a valid `approval_signer` proof.
    #[serde(default)]
    pub approved_resources: Vec<String>,
    /// If true, every dynamic spawn requires a valid `approval_signer` proof.
    #[serde(default)]
    pub require_approval: bool,
}

fn private_kind(kind: &str) -> bool {
    [
        "speech.",
        "mail.",
        "health.",
        "location.",
        "person.",
        "media.",
        "people.",
        "messaging.",
    ]
    .iter()
    .any(|prefix| kind.starts_with(prefix))
}

fn valid_cap(name: &str) -> bool {
    coglet_proto::wire::encode(&json!(name)).is_ok_and(|bytes| {
        coglet_types::decode_profile(&bytes)
            .is_ok_and(|v| coglet_types::validate("capability-name", &v).is_ok())
    })
}

fn valid_method(name: &str) -> bool {
    coglet_proto::wire::encode(&json!(name))
        .is_ok_and(|bytes| coglet_types::decode("hub-method", &bytes).is_ok())
}

fn check_cap_list(list: &[String], max: usize, forbid_private: bool) -> Result<()> {
    if list.len() > max {
        return Err(Error::Invalid);
    }
    let mut seen = BTreeSet::new();
    for item in list {
        if !valid_cap(item) || (forbid_private && private_kind(item)) || !seen.insert(item.as_str())
        {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

impl SpawnPolicy {
    pub fn validate(&self) -> Result<()> {
        if self.devices.is_empty()
            || self.devices.len() > 64
            || self.max_targets == 0
            || self.max_targets > 64
            || self.allowed_methods.is_empty()
            || self.allowed_methods.len() > 17
        {
            return Err(Error::Invalid);
        }
        let mut seen_devices = BTreeSet::new();
        for d in &self.devices {
            if d.parse::<EndpointId>().is_err() || !seen_devices.insert(d.as_str()) {
                return Err(Error::Invalid);
            }
        }
        let mut seen_methods = BTreeSet::new();
        for m in &self.allowed_methods {
            if !valid_method(m)
                || coglet_proto::provision::forbidden_delegation_method(m)
                || !seen_methods.insert(m.as_str())
            {
                return Err(Error::Invalid);
            }
        }
        check_cap_list(&self.allowed_operations, 64, true)?;
        check_cap_list(&self.allowed_resources, 32, false)?;
        check_cap_list(&self.approved_operations, 64, false)?;
        check_cap_list(&self.approved_resources, 32, false)?;
        if let Some(signer) = &self.approval_signer {
            if !coglet_proto::provision::valid_approval_signer(signer) {
                return Err(Error::Invalid);
            }
        } else if self.require_approval
            || !self.approved_operations.is_empty()
            || !self.approved_resources.is_empty()
        {
            return Err(Error::Invalid);
        }
        Ok(())
    }

    fn auto_admits(&self, operations: &[String], resources: &[String]) -> bool {
        !self.require_approval
            && operations
                .iter()
                .all(|op| !private_kind(op) && self.allowed_operations.iter().any(|a| a == op))
            && resources
                .iter()
                .all(|res| self.allowed_resources.iter().any(|a| a == res))
    }

    fn approved_ceiling_covers(&self, operations: &[String], resources: &[String]) -> bool {
        operations.iter().all(|op| {
            self.allowed_operations.iter().any(|a| a == op)
                || self.approved_operations.iter().any(|a| a == op)
        }) && resources.iter().all(|res| {
            self.allowed_resources.iter().any(|a| a == res)
                || self.approved_resources.iter().any(|a| a == res)
        })
    }
}

fn ensure_table(tx: &Transaction<'_>) -> Result<()> {
    ensure_table_conn(tx)
}

fn ensure_table_conn(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch(
        "CREATE TABLE IF NOT EXISTS dynamic_spawns_v1(
            target TEXT PRIMARY KEY NOT NULL,
            device TEXT NOT NULL,
            grant_generation TEXT NOT NULL,
            operations_json TEXT NOT NULL,
            resources_json TEXT NOT NULL,
            approval_json TEXT,
            provisioned INTEGER NOT NULL DEFAULT 0
        ) WITHOUT ROWID;",
    )?;
    Ok(())
}

fn parse_caps(value: &Value, max: usize) -> Result<Vec<String>> {
    let arr = value.as_array().ok_or(Error::Invalid)?;
    if arr.len() > max {
        return Err(Error::Invalid);
    }
    let mut seen = BTreeSet::new();
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or(Error::Invalid)?;
        if !valid_cap(s) || !seen.insert(s) {
            return Err(Error::Invalid);
        }
        out.push(s.to_owned());
    }
    Ok(out)
}

fn provision_correlation_id(uid: u32, op_id: &str) -> String {
    let bytes = Sha256::digest(format!("local-1/provision/{uid}/{op_id}"));
    hex::encode(&bytes[..16])
}

fn receipt_poll_correlation_id(uid: u32, op_id: &str) -> String {
    let bytes = Sha256::digest(format!("local-1/provision-poll/{uid}/{op_id}"));
    hex::encode(&bytes[..16])
}

impl Kernel {
    /// Live `coglet.register` over `operator.sock`: validates against `SpawnPolicy`,
    /// registers the coglet in `registry` + `proto_delegations`, installs bounded
    /// per-target `proto_grants` for `device`, and persists dynamic spawn metadata
    /// in one atomic transaction without stopping `coglet-hub`.
    pub(crate) async fn operator_register_coglet(
        &self,
        peer: PeerIdentity,
        request: Request,
        provisioning: Provisioning,
        policy: SpawnPolicy,
    ) -> Result<Value> {
        let boundary = self.boundary.clone();
        let changed = self.changed.clone();
        self.work(move |s| {
            let _fence = boundary.lock().map_err(|_| Error::Denied)?;
            if peer.uid != provisioning.uid
                || !provisioning
                    .operations
                    .iter()
                    .any(|op| op == "coglet.register")
            {
                return Err(Error::Denied);
            }
            let admitted = s.store.operator_admit(peer, &request)?;
            if admitted["receipt"]["state"] != "queued" {
                return Ok(admitted);
            }
            let result = s.authority.configure_local(|_| {
                s.store.operator_finish(peer.uid, &request, None, |tx| {
                    let out = apply_register_in(tx, s.hub, (s.clock)(), &request, &policy)?;
                    audit(
                        tx,
                        json!({
                            "method": "operator.coglet.register",
                            "actor": provisioning.actor,
                            "uid": peer.uid,
                            "operation_id": request.value()["operation_id"],
                            "target": out["coglet"],
                            "device": out["device"],
                        }),
                    )?;
                    Ok(out)
                })
            });
            let result = match result {
                Err(
                    error @ (Error::Conflict(_)
                    | Error::Denied
                    | Error::Invalid
                    | Error::Full
                    | Error::Authority(
                        AuthorityError::PermissionDenied
                        | AuthorityError::Unauthenticated
                        | AuthorityError::ResourceExhausted
                        | AuthorityError::InvalidArgument,
                    )),
                ) => {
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
                Err(Error::Storage(_) | Error::Authority(AuthorityError::Storage)) => Ok(admitted),
                other => other,
            }
        })
        .await
    }

    /// Pending queued `coglet.provision` requests for `Service::run`.
    pub(crate) async fn provision_pending(&self, uid: u32) -> Result<Vec<Request>> {
        self.work(move |s| {
            let mut q = s.store.db.prepare(
                "SELECT intent FROM operator_operations
                 WHERE uid=?1 AND json_extract(response,'$.receipt.state')='queued'",
            )?;
            let rows = q.query_map([uid], |r| r.get::<_, Vec<u8>>(0))?;
            let mut pending = Vec::new();
            for row in rows {
                let mut v = coglet_proto::wire::decode(&row?).map_err(|_| Error::Invalid)?;
                if v["op"] == "coglet.provision" {
                    v["timeout_ms"] = json!(1);
                    pending.push(Request::parse(&serde_json::to_vec(&v)?)?);
                }
            }
            Ok(pending)
        })
        .await
    }

    /// One bounded live dispatch pass for a queued `coglet.provision` request.
    /// Sends Router 2.3 `hub.provision` over the device's authenticated `Session`
    /// and reconciles via original-ID `hub.receipt` on retry.
    pub(crate) async fn provision_pass(
        &self,
        peer: PeerIdentity,
        request: Request,
        provisioning: Provisioning,
        policy: SpawnPolicy,
        sessions: BTreeMap<String, Session>,
    ) -> Result<Value> {
        let req_clone = request.clone();
        let prov_clone = provisioning.clone();
        let pol_clone = policy.clone();
        let prepared = self
            .work(move |s| {
                if peer.uid != prov_clone.uid
                    || !prov_clone
                        .operations
                        .iter()
                        .any(|op| op == "coglet.provision")
                {
                    return Err(Error::Denied);
                }
                let response =
                    s.store
                        .operator_admit_actor(peer, &req_clone, Some(&prov_clone.actor))?;
                if response["receipt"]["state"] != "queued" {
                    return Ok((response, None));
                }
                let p = &req_clone.value()["params"];
                let device_str = p["device"].as_str().ok_or(Error::Invalid)?.to_owned();
                let target = p["target"].as_str().ok_or(Error::Invalid)?.to_owned();
                if !pol_clone.devices.iter().any(|d| d == &device_str) {
                    return Err(Error::Denied);
                }
                let _: EndpointId = device_str.parse().map_err(|_| Error::Invalid)?;
                // Verify target was registered via `coglet.register` for this device
                // before polling or dispatching (fresh expiry checks run after receipt poll).
                ensure_table_conn(&s.store.db)?;
                let spawn_dev: Option<String> = s
                    .store
                    .db
                    .query_row(
                        "SELECT device FROM dynamic_spawns_v1 WHERE target=?1",
                        [&target],
                        |r| r.get(0),
                    )
                    .optional()?;
                if spawn_dev.as_deref() != Some(device_str.as_str()) {
                    return Err(Error::Denied);
                }
                let op_id = req_clone.value()["operation_id"]
                    .as_str()
                    .ok_or(Error::Invalid)?;
                let corr_id = provision_correlation_id(peer.uid, op_id);
                let poll_id = receipt_poll_correlation_id(peer.uid, op_id);
                let poll_req = json!({
                    "method": "hub.receipt",
                    "target": target,
                    "correlation_id": poll_id,
                    "timeout_ms": 10000,
                    "context": {"actor": prov_clone.actor},
                    "params": {"operation_id": corr_id},
                });
                Ok((response, Some((device_str, target, corr_id, poll_req))))
            })
            .await?;

        let (response, Some((device_str, target, corr_id, poll_req))) = prepared else {
            return Ok(prepared.0);
        };
        let Some(session) = sessions.get(&device_str) else {
            return Ok(response);
        };
        if session.selected_version().is_none() {
            return Ok(response);
        }
        // Fail closed cleanly if the connected device did not negotiate Router 2.3.
        if session.selected_version() != Some(coglet_proto::provision::VERSION) {
            return self
                .finish_provision_error(peer.uid, request, Error::UnsupportedVersion)
                .await;
        }

        // 1. Reconcile any previously dispatched uncertain child by original ID
        // BEFORE applying fresh-admission expiry/policy checks so an already-
        // committed device mutation with a lost reply is never reported failed.
        match session.request(poll_req).await {
            Ok(v) if v["type"] == "reply" => {
                // Bind receipt identity to the exact original child operation_id.
                if v["result"]["operation_id"].as_str() != Some(corr_id.as_str()) {
                    return Ok(response);
                }
                match v["result"]["state"].as_str() {
                    Some("applied") => {
                        return self
                            .commit_provision_applied(
                                peer.uid,
                                request,
                                provisioning.actor,
                                device_str,
                                target,
                                v["result"].clone(),
                            )
                            .await;
                    }
                    Some("failed" | "cancelled") => {
                        let err_val = v["result"]["error"].clone();
                        let err_val = if err_val.is_object() {
                            err_val
                        } else {
                            json!({"code":"permission_denied","message":"provision failed","retryable":false,"details":{}})
                        };
                        return self
                            .work(move |s| {
                                s.store.operator_finish(
                                    peer.uid,
                                    &request,
                                    Some(err_val.clone()),
                                    |_| Ok(Value::Null),
                                )
                            })
                            .await;
                    }
                    _ => return Ok(response),
                }
            }
            Ok(v) if v["type"] == "error" => {
                // Only `not_found` (pin exists, op absent) or `permission_denied`
                // (target not yet provisioned on device) prove absence; transient
                // errors keep the operation queued for retry.
                let code = v["error"]["code"].as_str().unwrap_or("unavailable");
                if !matches!(code, "not_found" | "permission_denied") {
                    return Ok(response);
                }
            }
            _ => return Ok(response),
        }

        // 2. Fresh-admission dispatch fence: recheck current authority, peer
        // revocation fence, grants, delegation, and approval expiry right BEFORE
        // sending a fresh `hub.provision` mutation.
        let req_clone = request.clone();
        let prov_clone = provisioning.clone();
        let pol_clone = policy.clone();
        let dev_clone = device_str.clone();
        let target_clone = target.clone();
        let corr_clone = corr_id.clone();
        let boundary = self.boundary.clone();
        let wire_req = self
            .work(move |s| {
                let op_id = req_clone.value()["operation_id"]
                    .as_str()
                    .ok_or(Error::Invalid)?;
                // Re-read operator_operations state so concurrent completion wins.
                let stored: Option<String> = s
                    .store
                    .db
                    .query_row(
                        "SELECT response FROM operator_operations WHERE uid=?1 AND id=?2",
                        params![peer.uid, op_id],
                        |r| r.get(0),
                    )
                    .optional()?;
                if let Some(text) = stored {
                    let existing: Value = serde_json::from_str(&text)?;
                    if existing["receipt"]["state"] != "queued" {
                        return Ok(Err(existing));
                    }
                }
                let device: EndpointId = dev_clone.parse().map_err(|_| Error::Invalid)?;
                let fence = boundary.lock().map_err(|_| Error::Denied)?;
                if fence.revoked.contains(&device) {
                    return Err(Error::Denied);
                }
                drop(fence);
                let now = (s.clock)().ok_or(Error::Denied)?;
                let auth: Option<String> = s
                    .store
                    .db
                    .query_row(
                        "SELECT g.expires FROM proto_grants g
                         JOIN proto_peers p ON p.peer=g.peer
                         WHERE g.peer=?1 AND g.method='hub.provision' AND g.target=''",
                        [&dev_clone],
                        |r| r.get(0),
                    )
                    .optional()?;
                let grant_exp = auth
                    .and_then(|e| e.parse::<u64>().ok())
                    .ok_or(Error::Denied)?;
                if now >= grant_exp {
                    return Err(Error::Denied);
                }
                let reg_text: String = s
                    .store
                    .db
                    .query_row(
                        "SELECT config FROM registry WHERE target=?1",
                        [&target_clone],
                        |r| r.get(0),
                    )
                    .optional()?
                    .ok_or(Error::Denied)?;
                let reg: Registration = serde_json::from_str(&reg_text)?;
                if reg.device != dev_clone || reg.coglet != target_clone {
                    return Err(Error::Denied);
                }
                ensure_table_conn(&s.store.db)?;
                let spawn_row: Option<(String, String, String, Option<String>)> = s
                    .store
                    .db
                    .query_row(
                        "SELECT device, operations_json, resources_json, approval_json
                         FROM dynamic_spawns_v1 WHERE target=?1",
                        [&target_clone],
                        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)),
                    )
                    .optional()?;
                let (spawn_dev, ops_json, res_json, approval_json) =
                    spawn_row.ok_or(Error::Denied)?;
                if spawn_dev != dev_clone {
                    return Err(Error::Denied);
                }
                let operations_val: Value = serde_json::from_str(&ops_json)?;
                let resources_val: Value = serde_json::from_str(&res_json)?;
                let operations = parse_caps(&operations_val, 64)?;
                let resources = parse_caps(&resources_val, 32)?;
                let signer_suffix = target_clone.strip_prefix("coglet:").ok_or(Error::Invalid)?;
                let methods = coglet_proto::signing::delegation_methods(
                    &reg.delegation,
                    signer_suffix,
                    Some(now),
                )
                .map_err(|_| Error::Denied)?;
                let delegation_gen = reg.delegation["statement"]["generation"]
                    .as_u64()
                    .ok_or(Error::Denied)?;
                let delegation_exp = reg.delegation["statement"]["expires"]
                    .as_u64()
                    .ok_or(Error::Denied)?;
                if now >= delegation_exp
                    || delegation_exp > pol_clone.max_expires_unix_s
                    || methods.iter().any(|m| {
                        coglet_proto::provision::forbidden_delegation_method(m)
                            || !pol_clone.allowed_methods.iter().any(|a| a == m)
                    })
                {
                    return Err(Error::Denied);
                }
                let approval_val = approval_json
                    .as_deref()
                    .map(serde_json::from_str::<Value>)
                    .transpose()?;
                if !pol_clone.auto_admits(&operations, &resources) {
                    if !pol_clone.approved_ceiling_covers(&operations, &resources) {
                        return Err(Error::Denied);
                    }
                    let signer = pol_clone.approval_signer.as_deref().ok_or(Error::Denied)?;
                    let approval = approval_val.as_ref().ok_or(Error::Denied)?;
                    coglet_proto::provision::verify_approval(
                        approval,
                        signer,
                        &s.hub.to_string(),
                        &dev_clone,
                        &target_clone,
                        reg.grant_generation,
                        delegation_gen,
                        &operations,
                        &resources,
                        Some(now),
                    )
                    .map_err(|_| Error::Denied)?;
                }
                let mut params_obj = json!({
                    "delegation": reg.delegation,
                    "grant_generation": reg.grant_generation,
                    "operations": operations_val,
                    "resources": resources_val,
                });
                if let Some(approval) = approval_val {
                    params_obj["approval"] = approval;
                }
                Ok(Ok(json!({
                    "method": coglet_proto::provision::METHOD,
                    "target": target_clone,
                    "correlation_id": corr_clone,
                    "timeout_ms": 10000,
                    "context": {"actor": prov_clone.actor},
                    "params": params_obj,
                })))
            })
            .await?;

        let wire_req = match wire_req {
            Ok(req) => req,
            Err(existing) => return Ok(existing),
        };
        let reply = match session.request(wire_req).await {
            Ok(v) => v,
            Err(_) => return Ok(response),
        };
        if reply["type"] == "reply"
            && reply["result"]["state"] == "applied"
            && reply["result"]["operation_id"].as_str() == Some(corr_id.as_str())
        {
            return self
                .commit_provision_applied(
                    peer.uid,
                    request,
                    provisioning.actor,
                    device_str,
                    target,
                    reply["result"].clone(),
                )
                .await;
        }
        if reply["type"] == "error" {
            let code = reply["error"]["code"].as_str().unwrap_or("unavailable");
            let retryable = reply["error"]["retryable"].as_bool().unwrap_or(false);
            // Keep enrollment-race `unauthenticated` and retryable backpressure
            // (`resource_exhausted` with `retryable: true`) queued for retry.
            let terminal = matches!(
                code,
                "permission_denied" | "conflict" | "invalid_argument" | "unsupported_version"
            ) || (code == "resource_exhausted" && !retryable);
            if terminal {
                let err_val = reply["error"].clone();
                let req = request.clone();
                return self
                    .work(move |s| {
                        s.store
                            .operator_finish(peer.uid, &req, Some(err_val.clone()), |_| {
                                Ok(Value::Null)
                            })
                    })
                    .await;
            }
        }
        Ok(response)
    }

    async fn commit_provision_applied(
        &self,
        uid: u32,
        request: Request,
        actor: String,
        device_str: String,
        target: String,
        receipt: Value,
    ) -> Result<Value> {
        self.work(move |s| {
            s.store.operator_finish(uid, &request, None, |tx| {
                ensure_table(tx)?;
                tx.execute(
                    "UPDATE dynamic_spawns_v1 SET provisioned=1 WHERE target=?1",
                    [&target],
                )?;
                audit(
                    tx,
                    json!({
                        "method": "operator.coglet.provision",
                        "actor": actor,
                        "uid": uid,
                        "operation_id": request.value()["operation_id"],
                        "target": target,
                        "device": device_str,
                        "outcome": "applied",
                    }),
                )?;
                Ok(receipt.clone())
            })
        })
        .await
    }

    pub(crate) async fn finish_provision_error(
        &self,
        uid: u32,
        request: Request,
        error: Error,
    ) -> Result<Value> {
        // Storage / transient capacity errors never permanently fail a queued op.
        if matches!(
            error,
            Error::Storage(_) | Error::Authority(AuthorityError::Storage) | Error::Full
        ) {
            return self
                .work(move |s| {
                    let id = request.value()["operation_id"]
                        .as_str()
                        .ok_or(Error::Invalid)?;
                    let text: String = s.store.db.query_row(
                        "SELECT response FROM operator_operations WHERE uid=?1 AND id=?2",
                        params![uid, id],
                        |r| r.get(0),
                    )?;
                    Ok(serde_json::from_str(&text)?)
                })
                .await;
        }
        let code = match error {
            Error::UnsupportedVersion => {
                json!({"code":"unsupported_version","message":"unsupported_version","retryable":false,"details":{}})
            }
            other => common_error(&other),
        };
        self.work(move |s| {
            s.store
                .operator_finish(uid, &request, Some(code.clone()), |_| Ok(Value::Null))
        })
        .await
    }
}

fn apply_register_in(
    tx: &Transaction<'_>,
    hub: EndpointId,
    now: Option<u64>,
    request: &Request,
    policy: &SpawnPolicy,
) -> Result<Value> {
    ensure_table(tx)?;
    let now = now.ok_or(Error::Denied)?;
    let p = &request.value()["params"];
    let device_str = p["device"].as_str().ok_or(Error::Invalid)?;
    let coglet = p["coglet"].as_str().ok_or(Error::Invalid)?;
    let grant_generation = p["grant_generation"].as_u64().ok_or(Error::Invalid)?;
    let expires_unix_s = p["expires_unix_s"].as_u64().ok_or(Error::Invalid)?;
    let delegation = &p["delegation"];
    let operations = parse_caps(&p["operations"], 64)?;
    let resources = parse_caps(&p["resources"], 32)?;
    let events: Vec<EventGrant> = serde_json::from_value(p["events"].clone())?;
    let actions: Vec<ActionGrant> = serde_json::from_value(p["actions"].clone())?;

    if events.len() > 256
        || actions.len() > 256
        || events.iter().any(|g| {
            !valid("surface-id", &json!(g.source))
                || !valid("capability-name", &json!(g.kind))
                || g.kind.starts_with("runtime.")
        })
        || actions.iter().any(|g| {
            !valid("source-id", &json!(g.actor))
                || !valid("capability-name", &json!(g.capability))
                || g.ticket
                    .as_ref()
                    .is_some_and(|t| !valid("correlation-id", &json!(t)))
        })
    {
        return Err(Error::Invalid);
    }
    // Every event kind and action capability must also be covered by the
    // request's SpawnPolicy-checked `operations` set (prevents smuggling
    // unapproved or private `speech.*`/`mail.*` grants via events/actions).
    if events
        .iter()
        .any(|g| !operations.iter().any(|op| op == &g.kind))
        || actions
            .iter()
            .any(|g| !operations.iter().any(|op| op == &g.capability))
    {
        return Err(Error::Denied);
    }
    if grant_generation == 0
        || now >= expires_unix_s
        || expires_unix_s > policy.max_expires_unix_s
        || !policy.devices.iter().any(|d| d == device_str)
    {
        return Err(Error::Denied);
    }
    let device: EndpointId = device_str.parse().map_err(|_| Error::Invalid)?;
    let signer_suffix = coglet.strip_prefix("coglet:").ok_or(Error::Invalid)?;
    let methods = coglet_proto::signing::delegation_methods(delegation, signer_suffix, Some(now))
        .map_err(|_| Error::Denied)?;
    let statement = &delegation["statement"];
    let delegation_gen = statement["generation"].as_u64().ok_or(Error::Denied)?;
    let delegation_exp = statement["expires"].as_u64().ok_or(Error::Denied)?;
    let mut seen_methods = BTreeSet::new();
    if delegation_gen == 0
        || statement["hub"] != hub.to_string()
        || statement["device"] != device_str
        || statement["coglet"] != coglet
        || now >= delegation_exp
        || methods.is_empty()
        || methods.iter().any(|m| {
            coglet_proto::provision::forbidden_delegation_method(m)
                || !policy.allowed_methods.iter().any(|a| a == m)
                || !seen_methods.insert(m.as_str())
        })
    {
        return Err(Error::Denied);
    }

    // Validate auto-admit ceiling vs approval proof.
    let approval_json = if policy.auto_admits(&operations, &resources) {
        p.get("approval")
            .filter(|v| !v.is_null())
            .map(serde_json::to_string)
            .transpose()?
    } else {
        if !policy.approved_ceiling_covers(&operations, &resources) {
            return Err(Error::Denied);
        }
        let signer = policy.approval_signer.as_deref().ok_or(Error::Denied)?;
        let approval = p.get("approval").ok_or(Error::Denied)?;
        coglet_proto::provision::verify_approval(
            approval,
            signer,
            &hub.to_string(),
            device_str,
            coglet,
            grant_generation,
            delegation_gen,
            &operations,
            &resources,
            Some(now),
        )
        .map_err(|_| Error::Denied)?;
        Some(serde_json::to_string(approval)?)
    };

    let registration = Registration {
        coglet: coglet.to_owned(),
        device: device_str.to_owned(),
        grant_generation,
        delegation: delegation.clone(),
        events,
        actions,
    };

    // Device must already be enrolled.
    let enrolled: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_peers WHERE peer=?1)",
        [device_str],
        |r| r.get(0),
    )?;
    if !enrolled {
        return Err(Error::Authority(AuthorityError::Unauthenticated));
    }

    // Reject collision with existing registry/provisioning target.
    let existing: Option<String> = tx
        .query_row(
            "SELECT config FROM registry WHERE target=?1
             UNION ALL SELECT config FROM provisioning WHERE target=?1 LIMIT 1",
            [coglet],
            |r| r.get(0),
        )
        .optional()?;
    if existing.is_some() {
        return Err(Error::Conflict(0));
    }

    // Enforce dynamic spawn quota on the hub.
    let count: i64 = tx.query_row("SELECT COUNT(*) FROM dynamic_spawns_v1", [], |r| r.get(0))?;
    if usize::try_from(count).unwrap_or(usize::MAX) >= policy.max_targets {
        return Err(Error::Full);
    }

    #[cfg(feature = "private-ownership-foundation")]
    Store::private_registration_guard_in(tx, &registration)?;

    // Speech source exclusivity matches Kernel::register.
    {
        let mut q =
            tx.prepare("SELECT config FROM registry UNION ALL SELECT config FROM provisioning")?;
        for row in q.query_map([], |r| r.get::<_, String>(0))? {
            let other: Registration = serde_json::from_str(&row?)?;
            if other.coglet != registration.coglet
                && other.events.iter().any(|g| {
                    g.kind.starts_with("speech.")
                        && registration
                            .events
                            .iter()
                            .any(|w| w.kind.starts_with("speech.") && w.source == g.source)
                })
            {
                return Err(Error::Denied);
            }
        }
    }

    // Install delegation in proto_delegations.
    let delegation_exists: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM proto_delegations WHERE hub=?1 AND coglet=?2 AND purpose='delegation')",
        params![hub.to_string(), coglet],
        |r| r.get(0),
    )?;
    if delegation_exists {
        return Err(Error::Conflict(0));
    }
    tx.execute(
        "INSERT INTO proto_delegations(hub, coglet, purpose, device, generation, signed, active)
         VALUES(?1, ?2, 'delegation', ?3, ?4, ?5, 1)",
        params![
            hub.to_string(),
            coglet,
            device_str,
            delegation_gen.to_string(),
            serde_json::to_string(delegation)?
        ],
    )?;

    // Install exact per-target grants for device on the hub.
    let effective_expires = expires_unix_s.min(delegation_exp);
    for method in &methods {
        let g = Grant {
            method: method.clone(),
            target: Some(coglet.to_owned()),
            expires: effective_expires,
            generation: grant_generation,
        };
        Authority::configure_grant_in(tx, device, &g, Some(now))?;
    }

    tx.execute(
        "INSERT INTO registry VALUES(?1, ?2)",
        params![coglet, serde_json::to_string(&registration)?],
    )?;
    #[cfg(feature = "private-ownership-foundation")]
    Store::private_registration_admit(tx, &registration)?;
    tx.execute(
        "INSERT INTO dynamic_spawns_v1(target, device, grant_generation, operations_json, resources_json, approval_json, provisioned)
         VALUES(?1, ?2, ?3, ?4, ?5, ?6, 0)",
        params![
            coglet,
            device_str,
            grant_generation.to_string(),
            serde_json::to_string(&operations)?,
            serde_json::to_string(&resources)?,
            approval_json,
        ],
    )?;

    Ok(json!({
        "coglet": coglet,
        "device": device_str,
        "grant_generation": grant_generation,
        "methods": methods,
    }))
}
