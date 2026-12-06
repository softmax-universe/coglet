//! Fixture-only evidence for successful local-2 observations.
use super::{Error, NOW, handler_trace};
use coglet_proto::{
    transport::{ManageError, ManageStream, OperationHandler, ReplyPublication, RequestContext},
    wire,
};
use rusqlite::{Connection, OpenFlags, params};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    future::Future,
    path::Path,
    pin::Pin,
    sync::{Arc, Mutex},
};

#[derive(Clone, Default)]
pub struct Requests(Arc<Mutex<Vec<Value>>>);

impl Requests {
    pub fn snapshot(&self) -> Vec<Value> {
        self.0.lock().unwrap().clone()
    }

    fn record(&self, ctx: &RequestContext, request: &Value) {
        if matches!(
            request["method"].as_str(),
            Some("manage.read" | "manage.tail_log")
        ) {
            self.0.lock().unwrap().push(json!({
                "peer": ctx.peer.to_string(), "local": ctx.local.to_string(), "request": request,
            }));
        }
    }
}

pub struct Observed {
    pub inner: handler_trace::Observed,
    pub requests: Requests,
}

impl OperationHandler for Observed {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.requests.record(&ctx, &request);
        self.inner.handle(ctx, request)
    }

    fn handle_manage<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
        stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        self.requests.record(&ctx, &request);
        self.inner.handle_manage(ctx, request, stream)
    }

    fn publication(
        &self,
        ctx: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        self.inner.publication(ctx, request, reply)
    }
}

pub fn verify(
    db_path: &Path,
    request: &Value,
    reply: &Value,
    neutral_match: &Value,
    invoked: &[Value],
    actor: &str,
    expected_native: &Value,
) -> Result<(), Error> {
    let uid = 1000u32;
    let id = request["operation_id"].as_str().ok_or("observation ID")?;
    let op = request["op"].as_str().ok_or("observation op")?;
    let params = &request["params"];
    let device = params["device"].as_str().ok_or("observation device")?;
    let target = params["target"].as_str().ok_or("observation target")?;
    let timeout = request["timeout_ms"]
        .as_u64()
        .ok_or("observation timeout")?;
    let child_hash = Sha256::digest(format!("local-2/observation/{uid}/{id}"));
    let child = hex::encode(&child_hash[..16]);
    let (argument, timeout_bound) = match op {
        "manage.read" => ("read", (timeout + 100).min(300_000)),
        "manage.tail_log" => ("tail", timeout - (timeout / 4).clamp(1, 1000)),
        _ => return Err("unexpected positive observation method".into()),
    };
    let [call] = invoked else {
        return Err(format!(
            "{op}: expected one receiver invocation, got {}",
            invoked.len()
        )
        .into());
    };
    // Dispatch uses the remaining budget. Only the numeric timeout varies with
    // elapsed time. Compare the whole authenticated request and bound that field.
    let downstream_timeout = &call["request"]["timeout_ms"];
    if !downstream_timeout
        .as_u64()
        .is_some_and(|ms| (1..=timeout_bound).contains(&ms))
        || *call
            != json!({
                "peer": actor.strip_prefix("hub:").ok_or("hub actor")?, "local": device,
                "request": {"correlation_id": child, "method": op, "target": target,
                    "context": {"actor": actor}, "params": params[argument],
                    "timeout_ms": downstream_timeout},
            })
    {
        return Err(format!("{op}: unexpected authenticated receiver invocation {call}").into());
    }

    // The neutral assertions independently pin the result, including tail bytes.
    let mut expected_result = Value::Object(
        neutral_match
            .as_object()
            .ok_or("observation match")?
            .iter()
            .filter_map(|(key, value)| {
                key.strip_prefix("result.")
                    .map(|key| (key.to_owned(), value.clone()))
            })
            .collect(),
    );
    if op == "manage.read" {
        expected_result["snapshot_hash"] = json!(
            expected_native["snapshot_hash"]
                .as_str()
                .ok_or("expected native snapshot hash")?
        );
    }
    let db = Connection::open_with_flags(db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    let (intent, digest, response, admission, private_state, reserved, payload, policy_digest):
        (Vec<u8>, String, String, String, String, i64, String, String) = db.query_row(
        "SELECT o.intent,o.digest,o.response,a.admission,p.state,p.reserved,p.payload,m.digest
         FROM operator_operations o
         JOIN operator_observations a ON a.uid=o.uid AND a.id=o.id
         JOIN operator_private p ON p.uid=o.uid AND p.id=o.id
         JOIN operator_observation_policy m ON m.uid=p.uid AND m.device=p.device AND m.target=p.target
         WHERE o.uid=?1 AND o.id=?2 AND p.device=?3 AND p.target=?4",
        params![uid, id, device, target],
        |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?, r.get(4)?, r.get(5)?, r.get(6)?, r.get(7)?)),
    )?;
    let expected_intent = wire::encode(&json!({
        "version": "local-2", "operation_id": id, "op": op, "params": params,
    }))?;
    if intent != expected_intent || digest != hex::encode(Sha256::digest(&expected_intent)) {
        return Err(format!("{op}: wrong durable observation intent").into());
    }

    let admission: Value = serde_json::from_str(&admission)?;
    let expected_policy_digest = hex::encode(Sha256::digest(serde_json::to_vec(&json!({
        "uid": uid, "actor": actor, "mapping": {
            "device": device, "target": target, "read_paths": ["/data/count"], "tail": true,
            "max_expires_unix_s": NOW + 1000,
        },
    }))?));
    let epoch = admission["basis"]["monotonic_epoch"]
        .as_str()
        .ok_or("observation epoch")?;
    let admitted = admission["admitted_ms"]
        .as_u64()
        .ok_or("observation admission time")?;
    let deadline = admitted
        .checked_add(timeout)
        .ok_or("observation deadline overflow")?;
    if policy_digest != expected_policy_digest
        || epoch.len() != 32
        || hex::decode(epoch).is_err()
        || admission
            != json!({
                "basis": {"actor": actor, "grant_generation": expected_native["grant_generation"],
                    "delegation_generation": expected_native["delegation_generation"], "policy_sha256": expected_policy_digest,
                    "monotonic_epoch": epoch},
                "first_timeout_ms": timeout, "admitted_ms": admitted, "deadline_ms": deadline,
                "child_id": child,
            })
    {
        return Err(format!("{op}: wrong durable observation admission scope").into());
    }

    let response: Value = serde_json::from_str(&response)?;
    let step = response["receipt"]["step"]
        .as_u64()
        .filter(|step| *step > 0)
        .ok_or("missing applied observation receipt sequence")?;
    if response
        != json!({
            "version": "local-2", "operation_id": id, "op": op,
            "receipt": {"operation_id": id, "state": "applied", "step": step, "error": null},
            "result": null, "error": null,
        })
        || private_state != "committed"
        || reserved != i64::try_from(payload.len())?
        || serde_json::from_str::<Value>(&payload)? != expected_result
    {
        return Err(format!("{op}: wrong terminal receipt or committed private result").into());
    }
    let mut disclosed = response;
    disclosed["result"] = expected_result;
    if *reply != disclosed {
        return Err(format!("{op}: local reply differs from retained result and receipt").into());
    }
    Ok(())
}
