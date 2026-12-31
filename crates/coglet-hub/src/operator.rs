//! Trusted-local administration only; never registered as a hub wire method.
pub mod private;
#[cfg(unix)]
pub mod server;
#[cfg(unix)]
pub mod service;
#[cfg(unix)]
pub mod socket;
use crate::{Error, Result, Store, audit};
use rusqlite::{OptionalExtension, TransactionBehavior, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

/// Populated by OS peer credentials, never from a request's JSON.
#[derive(Clone, Copy, Debug)]
pub struct PeerIdentity {
    pub uid: u32,
    pub gid: Option<u32>,
    pub pid: Option<u32>,
}

/// Validated local intent. Timeout is a wait budget, not part of identity.
#[derive(Clone)]
pub struct Request(Value);
impl Request {
    pub fn parse(bytes: &[u8]) -> Result<Self> {
        let value = envelope(bytes)?;
        if !matches!(value["version"].as_str(), Some("local-1" | "local-2")) {
            return Err(Error::Invalid);
        }
        let op = value["op"].as_str().ok_or(Error::Invalid)?;
        // The two versions have disjoint closed operation catalogs (ADR-0047).
        if value["version"] == "local-2" {
            validate_attach_params(op, &value["params"])?;
        } else {
            validate_params(op, &value["params"])?;
        }
        Ok(Self(value))
    }
    /// ADR-0058 `local-3`, accepted only by the installed Work host socket.
    /// [`Request::parse`], and so the hub daemon, refuses it.
    #[cfg(all(
        unix,
        feature = "installed-work-host",
        feature = "private-ownership-foundation"
    ))]
    pub(crate) fn parse_conversation(bytes: &[u8]) -> Result<Self> {
        let value = envelope(bytes)?;
        let p = &value["params"];
        match value["op"].as_str() {
            _ if value["version"] != "local-3" => return Err(Error::Invalid),
            Some("conversation.send") => {
                closed(p, &["kind", "payload"])?;
                if !matches!(
                    p["kind"].as_str(),
                    Some("messaging.chat_message" | "messaging.chat_send")
                ) || !p["payload"].is_object()
                {
                    return Err(Error::Invalid);
                }
            }
            Some("conversation.reply.get") => {
                closed(p, &["request_id"])?;
                if !valid("correlation-id", &p["request_id"]) {
                    return Err(Error::Invalid);
                }
            }
            _ => return Err(Error::Invalid),
        }
        Ok(Self(value))
    }
    /// True for the ADR-0047 read-only manage observation envelope.
    pub fn is_attach(&self) -> bool {
        self.0["version"] == "local-2"
    }
    pub fn value(&self) -> &Value {
        &self.0
    }
    fn intent(&self) -> Result<Vec<u8>> {
        let mut intent = self.0.clone();
        intent
            .as_object_mut()
            .ok_or(Error::Invalid)?
            .remove("timeout_ms");
        coglet_proto::wire::encode(&intent).map_err(|_| Error::Invalid)
    }
}

/// The closed envelope shared by every local version.
fn envelope(bytes: &[u8]) -> Result<Value> {
    if bytes.is_empty() || bytes.len() > 1_048_576 {
        return Err(Error::Invalid);
    }
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = <StrictValue as serde::Deserialize>::deserialize(&mut decoder)?.0;
    decoder.end()?;
    closed(
        &value,
        &["version", "operation_id", "op", "timeout_ms", "params"],
    )?;
    if !valid("correlation-id", &value["operation_id"])
        || !value["timeout_ms"]
            .as_u64()
            .is_some_and(|n| (1..=300000).contains(&n))
    {
        return Err(Error::Invalid);
    }
    Ok(value)
}

/// ADR-0047 `local-2` params: exactly device, target and `read` xor `tail`.
fn validate_attach_params(op: &str, p: &Value) -> Result<()> {
    let key = match op {
        "manage.read" => "read",
        "manage.tail_log" => "tail",
        _ => return Err(Error::Invalid),
    };
    closed(p, &["device", "target", key])?;
    if !valid("node-id", &p["device"]) || !valid("coglet-id", &p["target"]) {
        return Err(Error::Invalid);
    }
    if key == "read" {
        // Same canonical-path/limit rules as hub.read; 65536-byte local profile.
        if !valid_current("hub-read-params", &p["read"])
            || p["read"]["limit"].as_u64().is_none_or(|l| l > 65536)
        {
            return Err(Error::Invalid);
        }
    } else {
        closed(&p["tail"], &["from_offset"])?;
        if p["tail"]["from_offset"].as_u64().is_none() {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn validate_params(op: &str, p: &Value) -> Result<()> {
    if op == "memory.source.bind" {
        let source: crate::memory_boundary::SourceBinding = serde_json::from_value(p.clone())?;
        return source.validate();
    }
    if matches!(op, "memory.grant.provision" | "memory.grant.revoke") {
        let grant: crate::memory_boundary::AccessGrant = serde_json::from_value(p.clone())?;
        grant.validate()?;
        if op == "memory.grant.revoke" && grant.expires_unix_s != 0 {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    if op == "worker.capability.grant" {
        let cap: crate::mail_routing::HubWorkerCapability = serde_json::from_value(p.clone())?;
        return cap.validate();
    }
    if op == "worker.capability.revoke" {
        closed(p, &["supervisor", "worker"])?;
        if !valid("coglet-id", &p["supervisor"])
            || !valid("coglet-id", &p["worker"])
            || p["supervisor"] == p["worker"]
        {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    if op == "issuance.get" {
        closed(p, &["operation_id"])?;
        return if valid("correlation-id", &p["operation_id"]) {
            Ok(())
        } else {
            Err(Error::Invalid)
        };
    }
    if op == "peer.policy.admit_pair" {
        closed(p, &["policies"])?;
        let policies = p["policies"].as_array().ok_or(Error::Invalid)?;
        if policies.len() != 2 {
            return Err(Error::Invalid);
        }
        for policy in policies {
            validate_params("peer.policy.set", policy)?;
            if policy["role"].is_null() || policy["node_id"].is_null() {
                return Err(Error::Invalid);
            }
        }
        if policies[0]["peer"]
            .as_str()
            .and_then(|s| s.parse::<iroh::EndpointId>().ok())
            == policies[1]["peer"]
                .as_str()
                .and_then(|s| s.parse::<iroh::EndpointId>().ok())
        {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    if op == "device.list" {
        return closed(p, &[]);
    }
    if op == "device.dispatch" {
        closed(p, &["peer", "command", "args"])?;
        if !valid("node-id", &p["peer"])
            || !valid_current("device-command-name", &p["command"])
            || !valid_current("profile-map", &p["args"])
        {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    if op == "coglet.register" {
        let obj = p.as_object().ok_or(Error::Invalid)?;
        let required = [
            "device",
            "coglet",
            "grant_generation",
            "delegation",
            "operations",
            "resources",
            "events",
            "actions",
            "expires_unix_s",
        ];
        if !required.iter().all(|k| obj.contains_key(*k))
            || obj
                .keys()
                .any(|k| !required.contains(&k.as_str()) && k != "approval")
        {
            return Err(Error::Invalid);
        }
        if !valid("node-id", &p["device"])
            || !valid("coglet-id", &p["coglet"])
            || p["grant_generation"].as_u64().is_none_or(|g| g == 0)
            || p["expires_unix_s"].as_u64().is_none()
            || !valid_current("hub-provision-operations", &p["operations"])
            || !valid_current("hub-provision-resources", &p["resources"])
            || !p["events"].is_array()
            || !p["actions"].is_array()
            || !p["delegation"].is_object()
        {
            return Err(Error::Invalid);
        }
        if let Some(approval) = obj.get("approval")
            && !approval.is_null()
            && !valid_current("hub-provision-approval", approval)
        {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    if op == "peer.policy.set" {
        closed(p, &["peer", "role", "node_id", "browser_allowed"])?;
        if !valid("node-id", &p["peer"])
            || (!p["role"].is_null() && !valid_current("device-role", &p["role"]))
            || (!p["node_id"].is_null() && !valid_current("device-node-id", &p["node_id"]))
            || !p["browser_allowed"].is_boolean()
        {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    if op == "peer.allow" {
        closed(p, &["peer", "grants"])?;
        if !valid("node-id", &p["peer"]) {
            return Err(Error::Invalid);
        }
        return validate_grants(&p["grants"], &p["peer"]);
    }
    if matches!(op, "private_row.get" | "private_row.put") {
        let put = op == "private_row.put";
        let fields: &[&str] = if put {
            &["store", "id", "value"]
        } else {
            &["store", "id"]
        };
        closed(p, fields)?;
        let store_ok = matches!(
            p["store"].as_str(),
            Some("mail" | "health" | "location" | "person")
        );
        let id_ok = p["id"]
            .as_str()
            .is_some_and(|s| !s.is_empty() && s.len() <= 512);
        let val_ok = !put || p["value"].as_str().is_some_and(|s| s.len() <= 524_288);
        if !store_ok || !id_ok || !val_ok {
            return Err(Error::Invalid);
        }
        return Ok(());
    }
    let fields: &[&str] = match op {
        "deploy" | "push" => &[
            "device",
            "target",
            "source_tree",
            "build_profile",
            "delegation_id",
        ],
        "stop" | "status" | "coglet.provision" => &["device", "target"],
        "grant.provision" => &["peer", "method", "target", "generation", "expires_unix_s"],
        "grant.revoke" => &["peer", "method", "target", "generation"],
        "peer.revoke" => &["peer"],
        "enrollment.window" => &["duration_ms"],
        "enrollment.invite" => &[
            "window_id",
            "expected_device",
            "secret_sha256",
            "ttl_ms",
            "grants",
        ],
        _ => return Err(Error::Invalid),
    };
    closed(p, fields)?;
    for field in fields {
        let ok = match *field {
            "device" | "peer" | "expected_device" => valid("node-id", &p[field]),
            "target" if op.starts_with("grant.") => valid_current("hub-target", &p[field]),
            "target" => valid("coglet-id", &p[field]),
            "source_tree" => valid_current("hub-hash", &p[field]),
            "window_id" => valid("correlation-id", &p[field]),
            "secret_sha256" => valid_current("hub-hash", &p[field]),
            // `hub.rpc` is grantable but stays outside the `hub-method` schema
            // (and so outside delegations). It never has a target.
            "method" => {
                valid_current("hub-method", &p[field])
                    || p[field] == coglet_proto::rpc::METHOD && p["target"].is_null()
            }
            "generation" | "expires_unix_s" => p[field].as_u64().is_some(),
            "duration_ms" => p[field].as_u64().is_some_and(|n| n <= 300000),
            "ttl_ms" => p[field].as_u64().is_some_and(|n| (1..=300000).contains(&n)),
            "build_profile" | "delegation_id" => p[field].as_str().is_some_and(|s| {
                !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
            }),
            "grants" => validate_grants(&p[field], &p["expected_device"]).is_ok(),
            _ => false,
        };
        if !ok {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

fn validate_grants(value: &Value, expected_peer: &Value) -> Result<()> {
    let grants = value.as_array().ok_or(Error::Invalid)?;
    if grants.len() > 64 {
        return Err(Error::Invalid);
    }
    for (i, grant) in grants.iter().enumerate() {
        validate_params("grant.provision", grant)?;
        if grant["peer"] != *expected_peer || grants[..i].contains(grant) {
            return Err(Error::Invalid);
        }
    }
    Ok(())
}

pub(crate) fn valid(rule: &str, value: &Value) -> bool {
    coglet_proto::wire::encode(value).is_ok_and(|bytes| {
        coglet_types::decode_profile(&bytes).is_ok_and(|v| coglet_types::validate(rule, &v).is_ok())
    })
}
/// Current (filesystem) wire types: status carries `live_tree` + `generation`.
pub(crate) fn valid_current(rule: &str, value: &Value) -> bool {
    coglet_proto::wire::encode(value).is_ok_and(|bytes| coglet_types::decode(rule, &bytes).is_ok())
}
fn closed(value: &Value, keys: &[&str]) -> Result<()> {
    if value
        .as_object()
        .is_some_and(|v| v.len() == keys.len() && keys.iter().all(|k| v.contains_key(*k)))
    {
        Ok(())
    } else {
        Err(Error::Invalid)
    }
}
// serde_json::Value by itself accepts duplicate keys. Deserialize every nested
// object through this visitor before performing contract validation.
struct StrictValue(Value);
impl<'de> serde::Deserialize<'de> for StrictValue {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = StrictValue;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON with unique object keys")
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<StrictValue, E> {
                Ok(StrictValue(Value::Null))
            }
            fn visit_bool<E: serde::de::Error>(
                self,
                v: bool,
            ) -> std::result::Result<StrictValue, E> {
                Ok(StrictValue(json!(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<StrictValue, E> {
                Ok(StrictValue(json!(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<StrictValue, E> {
                Ok(StrictValue(json!(v)))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<StrictValue, E> {
                Ok(StrictValue(json!(v)))
            }
            fn visit_str<E: serde::de::Error>(
                self,
                v: &str,
            ) -> std::result::Result<StrictValue, E> {
                Ok(StrictValue(json!(v)))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<StrictValue, A::Error> {
                let mut items = Vec::new();
                while let Some(v) = a.next_element::<StrictValue>()? {
                    items.push(v.0);
                }
                Ok(StrictValue(Value::Array(items)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<StrictValue, A::Error> {
                let mut object = serde_json::Map::new();
                while let Some(key) = a.next_key::<String>()? {
                    if object.contains_key(&key) {
                        return Err(serde::de::Error::custom("duplicate object key"));
                    }
                    object.insert(key, a.next_value::<StrictValue>()?.0);
                }
                Ok(StrictValue(Value::Object(object)))
            }
        }
        d.deserialize_any(Visitor)
    }
}

pub(crate) fn initialize(db: &rusqlite::Connection) -> Result<()> {
    db.execute_batch("CREATE TABLE IF NOT EXISTS operator_operations(
        uid INTEGER NOT NULL, id TEXT NOT NULL, intent BLOB NOT NULL,
        digest TEXT NOT NULL, response TEXT NOT NULL, PRIMARY KEY(uid,id));
        CREATE TABLE IF NOT EXISTS operator_sequence(singleton INTEGER PRIMARY KEY CHECK(singleton=1), value TEXT NOT NULL);
        INSERT OR IGNORE INTO operator_sequence VALUES(1,'0');")?;
    private::initialize(db)?;
    Ok(())
}
impl Store {
    /// Commit a terminal observation and an optional local configuration effect
    /// together. The callback may write ONLY through this transaction: never
    /// perform I/O or mutate the separately stored shared Authority here.
    pub fn operator_finish<F>(
        &mut self,
        uid: u32,
        request: &Request,
        error: Option<Value>,
        effect: F,
    ) -> Result<Value>
    where
        F: FnOnce(&rusqlite::Transaction<'_>) -> Result<Value>,
    {
        self.operator_terminal(
            uid,
            request,
            if error.is_some() { "failed" } else { "applied" },
            error,
            effect,
        )
    }
    pub(crate) fn operator_terminal<F>(
        &mut self,
        uid: u32,
        request: &Request,
        state: &str,
        error: Option<Value>,
        effect: F,
    ) -> Result<Value>
    where
        F: FnOnce(&rusqlite::Transaction<'_>) -> Result<Value>,
    {
        if !matches!(state, "applied" | "failed" | "cancelled")
            || (state == "failed") != error.is_some()
        {
            return Err(Error::Invalid);
        }
        let id = request.0["operation_id"].as_str().ok_or(Error::Invalid)?;
        let intent = request.intent()?;
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let (old, response): (Vec<u8>, String) = tx.query_row(
            "SELECT intent,response FROM operator_operations WHERE uid=?1 AND id=?2",
            params![uid, id],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?;
        if old != intent {
            return Err(Error::Conflict(0));
        }
        let mut response: Value = serde_json::from_str(&response)?;
        if response["receipt"]["state"] != "queued" {
            return Ok(response);
        }
        if error.as_ref().is_some_and(|e| !valid("error", e)) {
            return Err(Error::Invalid);
        }
        let step = if state == "applied" {
            let old: String = tx.query_row(
                "SELECT value FROM operator_sequence WHERE singleton=1",
                [],
                |r| r.get(0),
            )?;
            let next = crate::number(old)?.checked_add(1).ok_or(Error::Full)?;
            tx.execute(
                "UPDATE operator_sequence SET value=?1 WHERE singleton=1",
                [next.to_string()],
            )?;
            Some(next)
        } else {
            None
        };
        let result = effect(&tx)?;
        let result_valid = if state != "applied" {
            result.is_null()
        } else {
            match request.0["op"].as_str() {
                Some("status") => valid_current("hub-status", &result),
                Some("coglet.provision") => valid_current("hub-mutation-receipt", &result),
                Some("coglet.register") => {
                    result.is_object() && valid("coglet-id", &result["coglet"])
                }
                Some("enrollment.window" | "enrollment.invite") => {
                    result == request.0["operation_id"]
                }
                _ => result.is_null(),
            }
        };
        if !result_valid {
            return Err(Error::Invalid);
        }
        response["receipt"] = json!({"operation_id":id,"state":state,"step":step,"error":error});
        // local-1 terminal errors live only inside the mutation receipt. local-2
        // also mirrors them outside for the finite observation response contract.
        response["error"] = if request.0["version"] == "local-2" {
            error.unwrap_or(Value::Null)
        } else {
            Value::Null
        };
        response["result"] = result;
        audit(
            &tx,
            json!({"method":"operator.finish","uid":uid,"operation_id":id,"op":request.0["op"],"state":response["receipt"]["state"],"step":step}),
        )?;
        tx.execute(
            "UPDATE operator_operations SET response=?1 WHERE uid=?2 AND id=?3",
            params![serde_json::to_string(&response)?, uid, id],
        )?;
        tx.commit()?;
        Ok(response)
    }

    /// Retain admission and OS-authenticated audit in the same FULL/WAL commit.
    /// This low-level method is not an authorization API: the socket driver must
    /// authenticate the peer and check its explicit local actor mapping first.
    pub fn operator_admit(&mut self, peer: PeerIdentity, request: &Request) -> Result<Value> {
        self.operator_admit_actor(peer, request, None)
    }
    pub(crate) fn operator_admit_actor(
        &mut self,
        peer: PeerIdentity,
        request: &Request,
        actor: Option<&str>,
    ) -> Result<Value> {
        let tx = self
            .db
            .transaction_with_behavior(TransactionBehavior::Immediate)?;
        let response = admit_in(&tx, peer, request, actor)?;
        tx.commit()?;
        Ok(response)
    }
}

/// Shared transaction seam: observation admission reserves private quota and
/// immutable authority/deadline pins in this SAME commit, not after ID custody.
fn admit_in(
    tx: &rusqlite::Transaction<'_>,
    peer: PeerIdentity,
    request: &Request,
    actor: Option<&str>,
) -> Result<Value> {
    let intent = request.intent()?;
    let id = request.0["operation_id"].as_str().ok_or(Error::Invalid)?;
    if let Some((old, response)) = tx
        .query_row(
            "SELECT intent,response FROM operator_operations WHERE uid=?1 AND id=?2",
            params![peer.uid, id],
            |r| Ok((r.get::<_, Vec<u8>>(0)?, r.get::<_, String>(1)?)),
        )
        .optional()?
    {
        if let Some(actor) = actor {
            let saved: Option<String>=tx.query_row("SELECT json_extract(progress,'$.actor') FROM operator_sagas WHERE uid=?1 AND id=?2",params![peer.uid,id],|r|r.get(0)).optional()?;
            if saved.as_deref() != Some(actor) {
                return Err(Error::Denied);
            }
        }
        return if old == intent {
            Ok(serde_json::from_str(&response)?)
        } else {
            Err(Error::Conflict(0))
        };
    }
    // Permanent records are never evicted. Reserve enough admin sequence
    // space for every queued operation before admitting another effect.
    let (count, bytes, pending): (u32, u32, u32) = tx.query_row(
            "SELECT count(*),coalesce(sum(length(intent)+length(response)),0),coalesce(sum(CASE WHEN json_extract(response,'$.receipt.state')='queued' THEN 1 ELSE 0 END),0) FROM operator_operations",
            [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?)))?;
    let sequence: String = tx.query_row(
        "SELECT value FROM operator_sequence WHERE singleton=1",
        [],
        |r| r.get(0),
    )?;
    if count >= 4096
        || u64::from(bytes)
            .saturating_add(intent.len() as u64)
            .saturating_add(1024)
            > 64 * 1024 * 1024
        || crate::number(sequence)?
            .checked_add(u64::from(pending))
            .and_then(|v| v.checked_add(1))
            .is_none()
    {
        return Err(Error::Full);
    }
    let digest = hex::encode(Sha256::digest(&intent));
    let response = json!({"version":request.0["version"],"operation_id":id,"op":request.0["op"],
            "receipt":{"operation_id":id,"state":"queued","step":null,"error":null},
            "result":null,"error":null});
    tx.execute(
        "INSERT INTO operator_operations VALUES(?1,?2,?3,?4,?5)",
        params![
            peer.uid,
            id,
            intent,
            digest,
            serde_json::to_string(&response)?
        ],
    )?;
    if let Some(actor) = actor {
        tx.execute(
                "INSERT INTO operator_sagas VALUES(?1,?2,?3)",
                params![
                    peer.uid,
                    id,
                    serde_json::to_string(
                        &json!({"format":"manage.patch/v1","actor":actor,"children":[],"outcomes":[],"attempted":[],"tree":"","generation":0})
                    )?
                ],
            )?;
    }
    audit(
        tx,
        json!({"method":"operator.admit","uid":peer.uid,"gid":peer.gid,"pid":peer.pid,
            "operation_id":id,"op":request.0["op"],"intent_sha256":digest}),
    )?;
    Ok(response)
}
