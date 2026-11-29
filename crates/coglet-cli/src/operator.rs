//! ADR-0018 trusted-local client, not a new router wire method.
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use serde_json::{Value, json};
use std::{path::Path, time::Duration};

const MAX_FRAME: usize = 1_048_576;

/// All caller-selected identity is explicit so a lost response can be retried
/// with the SAME operation ID and intent. Never automatically allocate a retry.
pub fn request(op: &str, id: &str, timeout_ms: u64, params: Value) -> Result<Value> {
    ensure!(
        ["deploy", "push", "status", "stop"].contains(&op),
        "unsupported operator operation"
    );
    super::checked("correlation-id", &json!(id))?;
    ensure!(
        (1..=300000).contains(&timeout_ms),
        "timeout-ms must be 1..300000"
    );
    super::checked("node-id", &params["device"])?;
    super::checked("coglet-id", &params["target"])?;
    let fields: &[&str] = if op == "deploy" || op == "push" {
        ensure!(
            params["source_tree"].as_str().is_some_and(
                |s| s.len() == 64 && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
            ),
            "source_tree must be a 64-hex ADR-0035 code tree hash"
        );
        for name in ["build_profile", "delegation_id"] {
            ensure!(
                params[name].as_str().is_some_and(|s| !s.is_empty()
                    && s.len() <= 64
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')),
                "invalid provisioning reference {name}"
            );
        }
        &[
            "device",
            "target",
            "source_tree",
            "build_profile",
            "delegation_id",
        ]
    } else {
        &["device", "target"]
    };
    closed(&params, fields)?;
    Ok(
        json!({"version":"local-1","operation_id":id,"op":op,"timeout_ms":timeout_ms,"params":params}),
    )
}

const MAX_LOCAL2_BYTES: usize = 65_536;

/// ADR-0047 `local-2` observation request: exactly `manage.read` or
/// `manage.tail_log`; selectors only, never an actor, ticket, key or endpoint.
/// `observation` is the hub read params object, or `{from_offset}` for tail.
pub fn attach_request(
    op: &str,
    id: &str,
    timeout_ms: u64,
    device: &str,
    target: &str,
    observation: Value,
) -> Result<Value> {
    super::checked("correlation-id", &json!(id))?;
    ensure!(
        (1..=300000).contains(&timeout_ms),
        "timeout-ms must be 1..300000"
    );
    super::checked("node-id", &json!(device))?;
    super::checked("coglet-id", &json!(target))?;
    let params = match op {
        "manage.read" => {
            super::checked("hub-read-params", &observation)?;
            ensure!(
                observation["limit"]
                    .as_u64()
                    .is_some_and(|l| l as usize <= MAX_LOCAL2_BYTES),
                "attach read limit exceeds the 65536-byte local profile"
            );
            json!({"device":device,"target":target,"read":observation})
        }
        "manage.tail_log" => {
            closed(&observation, &["from_offset"])?;
            ensure!(
                observation["from_offset"].is_u64(),
                "from_offset must be a uint64"
            );
            json!({"device":device,"target":target,"tail":observation})
        }
        _ => anyhow::bail!("unsupported attach operation"),
    };
    Ok(
        json!({"version":"local-2","operation_id":id,"op":op,"timeout_ms":timeout_ms,"params":params}),
    )
}

fn lower_hex(s: &str) -> bool {
    s.len().is_multiple_of(2) && s.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'))
}

/// Validate a `local-2` response: closed union binding result shape to `op`,
/// original receipt/error rules, bounded bytes and cursor consistency. Nothing
/// is returned to the caller unless every check passes (cursor advance safe).
fn response2(value: Value, request: &Value) -> Result<Value> {
    for name in ["version", "operation_id", "op"] {
        ensure!(
            value[name] == request[name],
            "operator response {name} mismatch"
        );
    }
    if value["receipt"].is_null() {
        super::checked("error", &value["error"])?;
        ensure!(value["result"].is_null(), "rejected response has result");
        return Ok(value);
    }
    super::checked("hub-mutation-receipt", &value["receipt"])?;
    ensure!(
        value["receipt"]["operation_id"] == request["operation_id"],
        "receipt operation ID mismatch"
    );
    match value["receipt"]["state"].as_str() {
        Some("applied") => {
            ensure!(value["error"].is_null(), "applied response has error");
            let result = &value["result"];
            if request["op"] == "manage.read" {
                super::checked("hub-read-result", result)?;
                let read = &request["params"]["read"];
                let (offset, next) = (read["offset"].as_u64(), result["next_offset"].as_u64());
                ensure!(
                    result["text"]
                        .as_str()
                        .is_some_and(|t| t.len() <= MAX_LOCAL2_BYTES
                            && t.len() as u64 <= read["limit"].as_u64().unwrap_or(0)),
                    "read result exceeds requested or local bound"
                );
                ensure!(
                    matches!((offset, next), (Some(o), Some(n)) if n >= o),
                    "read cursor moved backwards"
                );
            } else {
                closed(result, &["hex", "next_offset"])?;
                let hex = result["hex"].as_str().context("tail hex")?;
                ensure!(
                    lower_hex(hex) && hex.len() / 2 <= MAX_LOCAL2_BYTES,
                    "tail result is not bounded lowercase hex"
                );
                let from = request["params"]["tail"]["from_offset"]
                    .as_u64()
                    .context("tail cursor")?;
                let expected = from
                    .checked_add((hex.len() / 2) as u64)
                    .context("tail cursor overflow")?;
                ensure!(
                    result["next_offset"].as_u64() == Some(expected),
                    "tail cursor inconsistent with byte count"
                );
            }
        }
        Some("failed") => {
            super::checked("error", &value["error"])?;
            ensure!(
                value["error"] == value["receipt"]["error"] && value["result"].is_null(),
                "failed response must carry the receipt error and no result"
            );
        }
        Some("queued" | "cancelled") => ensure!(
            value["error"].is_null() && value["result"].is_null(),
            "non-terminal response has result or error"
        ),
        _ => anyhow::bail!("unknown receipt state"),
    }
    Ok(value)
}

fn closed(value: &Value, fields: &[&str]) -> Result<()> {
    ensure!(
        value
            .as_object()
            .is_some_and(|m| m.len() == fields.len() && fields.iter().all(|k| m.contains_key(*k))),
        "invalid closed operator object"
    );
    Ok(())
}

/// Validate all framing/shape/identity before interpreting an observation.
fn response(bytes: &[u8], request: &Value) -> Result<Value> {
    let mut decoder = serde_json::Deserializer::from_slice(bytes);
    let value = Strict::deserialize(&mut decoder)?.0;
    decoder.end()?;
    closed(
        &value,
        &[
            "version",
            "operation_id",
            "op",
            "receipt",
            "result",
            "error",
        ],
    )?;
    if request["version"] == "local-2" {
        return response2(value, request);
    }
    for name in ["version", "operation_id", "op"] {
        ensure!(
            value[name] == request[name],
            "operator response {name} mismatch"
        );
    }
    if value["receipt"].is_null() {
        super::checked("error", &value["error"])?;
        ensure!(value["result"].is_null(), "rejected response has result");
    } else {
        ensure!(value["error"].is_null(), "receipt response has outer error");
        super::checked("hub-mutation-receipt", &value["receipt"])?;
        ensure!(
            value["receipt"]["operation_id"] == request["operation_id"],
            "receipt operation ID mismatch"
        );
        if value["receipt"]["state"] == "applied" && request["op"] == "status" {
            super::checked("hub-status", &value["result"])?;
        } else {
            ensure!(value["result"].is_null(), "unexpected operator result");
        }
    }
    Ok(value)
}

/// Exit success is reserved for a confirmed complete operation. Queued is a
/// durable admission, NOT deployment success; failed/cancelled are also nonzero.
pub fn applied(value: &Value) -> bool {
    value["receipt"]["state"] == "applied"
}

#[cfg(unix)]
pub async fn call(socket: &Path, request: &Value) -> Result<Value> {
    use std::os::unix::fs::{FileTypeExt, MetadataExt};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::UnixStream,
    };
    // Only the owning service identity can use this interface (no root exception).
    // SAFETY: geteuid has no arguments or pointers.
    let uid = unsafe { libc::geteuid() };
    let root = socket
        .parent()
        .filter(|p| !p.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let dir = std::fs::symlink_metadata(root)?;
    ensure!(
        dir.is_dir() && dir.uid() == uid && dir.mode() & 0o777 == 0o700,
        "operator state directory must be service-owned mode 0700, not a symlink"
    );
    let meta = std::fs::symlink_metadata(socket)?;
    ensure!(
        meta.file_type().is_socket() && meta.uid() == uid && meta.mode() & 0o777 == 0o600,
        "operator socket must be service-owned mode 0600, not a symlink"
    );
    let bytes = serde_json::to_vec(request)?;
    ensure!(
        !bytes.is_empty() && bytes.len() <= MAX_FRAME,
        "operator request exceeds frame bound"
    );
    let timeout = request["timeout_ms"].as_u64().context("operator timeout")?;
    let exchange = async {
        let mut stream = UnixStream::connect(socket).await?;
        ensure!(
            stream.peer_cred()?.uid() == uid,
            "operator server UID mismatch"
        );
        let current = std::fs::symlink_metadata(socket)?;
        ensure!(
            current.dev() == meta.dev() && current.ino() == meta.ino(),
            "operator socket changed during connect"
        );
        stream.write_u32(bytes.len() as u32).await?;
        stream.write_all(&bytes).await?;
        let len = stream.read_u32().await? as usize;
        ensure!(
            (1..=MAX_FRAME).contains(&len),
            "invalid operator response frame length"
        );
        let mut bytes = vec![0; len];
        stream.read_exact(&mut bytes).await?;
        response(&bytes, request)
    };
    tokio::time::timeout(Duration::from_millis(timeout + 1000), exchange).await
        .context("operator response deadline; outcome unknown: retry identical intent and operation ID")?
        .context("operator exchange failed; if admitted, outcome unknown: retry identical intent and operation ID")
}

#[cfg(not(unix))]
pub async fn call(_socket: &Path, _request: &Value) -> Result<Value> {
    anyhow::bail!(
        "operator control requires a local Unix socket; run coglet on the router host, directly or over SSH"
    )
}

// Reject duplicate keys at EVERY depth, not merely in the envelope. JSON Value
// alone keeps only the last key, which could turn an ambiguous receipt to success.
struct Strict(Value);
impl<'de> Deserialize<'de> for Strict {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> std::result::Result<Self, D::Error> {
        struct Visitor;
        impl<'de> serde::de::Visitor<'de> for Visitor {
            type Value = Strict;
            fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                f.write_str("JSON with unique keys")
            }
            fn visit_unit<E: serde::de::Error>(self) -> std::result::Result<Strict, E> {
                Ok(Strict(Value::Null))
            }
            fn visit_bool<E: serde::de::Error>(self, v: bool) -> std::result::Result<Strict, E> {
                Ok(Strict(json!(v)))
            }
            fn visit_i64<E: serde::de::Error>(self, v: i64) -> std::result::Result<Strict, E> {
                Ok(Strict(json!(v)))
            }
            fn visit_u64<E: serde::de::Error>(self, v: u64) -> std::result::Result<Strict, E> {
                Ok(Strict(json!(v)))
            }
            fn visit_f64<E: serde::de::Error>(self, v: f64) -> std::result::Result<Strict, E> {
                Ok(Strict(json!(v)))
            }
            fn visit_str<E: serde::de::Error>(self, v: &str) -> std::result::Result<Strict, E> {
                Ok(Strict(json!(v)))
            }
            fn visit_seq<A: serde::de::SeqAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut v = Vec::new();
                while let Some(x) = a.next_element::<Strict>()? {
                    v.push(x.0);
                }
                Ok(Strict(Value::Array(v)))
            }
            fn visit_map<A: serde::de::MapAccess<'de>>(
                self,
                mut a: A,
            ) -> std::result::Result<Strict, A::Error> {
                let mut v = serde_json::Map::new();
                while let Some(k) = a.next_key::<String>()? {
                    if v.contains_key(&k) {
                        return Err(serde::de::Error::custom("duplicate operator JSON key"));
                    }
                    v.insert(k, a.next_value::<Strict>()?.0);
                }
                Ok(Strict(Value::Object(v)))
            }
        }
        d.deserialize_any(Visitor)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn attach_fixture(op: &str, observation: Value) -> Value {
        attach_request(
            op,
            &"11".repeat(16),
            1000,
            &"bb".repeat(32),
            &format!("coglet:{}", "cc".repeat(32)),
            observation,
        )
        .unwrap()
    }
    fn receipt(state: &str) -> Value {
        json!({"operation_id":"11".repeat(16),"state":state,"step":if state=="applied"{json!(1)}else{Value::Null},"error":Value::Null})
    }
    fn reply(req: &Value, result: Value) -> Value {
        json!({"version":"local-2","operation_id":req["operation_id"],"op":req["op"],"receipt":receipt("applied"),"result":result,"error":null})
    }
    fn parse(v: &Value, req: &Value) -> Result<Value> {
        response(&serde_json::to_vec(v).unwrap(), req)
    }

    #[test]
    fn operator_attach_closed_envelope_and_bounds() {
        let read = json!({"path":"/logs/out.jsonl","offset":0,"limit":16});
        let req = attach_fixture("manage.read", read.clone());
        assert_eq!(req["version"], "local-2");
        assert!(req["params"].as_object().unwrap().len() == 3);
        // Only the two observation operations; no control, actor or ticket.
        for op in [
            "manage.patch",
            "manage.write",
            "hub.start",
            "status",
            "manage.step",
        ] {
            assert!(
                attach_request(
                    op,
                    &"11".repeat(16),
                    1000,
                    &"bb".repeat(32),
                    &format!("coglet:{}", "cc".repeat(32)),
                    read.clone()
                )
                .is_err(),
                "{op}"
            );
        }
        let (d, t) = ("bb".repeat(32), format!("coglet:{}", "cc".repeat(32)));
        let id = "11".repeat(16);
        assert!(attach_request("manage.read", &id, 0, &d, &t, read.clone()).is_err());
        assert!(attach_request("manage.read", &id, 300001, &d, &t, read.clone()).is_err());
        assert!(attach_request("manage.read", "short", 1000, &d, &t, read.clone()).is_err());
        assert!(
            attach_request(
                "manage.read",
                &id,
                1000,
                &d,
                &t,
                json!({"path":"/logs/o","offset":0,"limit":65537})
            )
            .is_err()
        );
        assert!(
            attach_request(
                "manage.read",
                &id,
                1000,
                &d,
                &t,
                json!({"path":"/logs/o","offset":0,"limit":1,"actor":"x"})
            )
            .is_err()
        );
        assert!(
            attach_request(
                "manage.tail_log",
                &id,
                1000,
                &d,
                &t,
                json!({"from_offset":-1})
            )
            .is_err()
        );
        assert!(
            attach_request(
                "manage.tail_log",
                &id,
                1000,
                &d,
                &t,
                json!({"from_offset":1,"ticket":"x"})
            )
            .is_err()
        );

        // Read result must be the exact hub-read-result and bounded by the request.
        let ok = json!({"step":1,"snapshot_hash":"a".repeat(64),"text":"hello","next_offset":5,"eof":true});
        assert!(parse(&reply(&req, ok.clone()), &req).is_ok());
        let mut bad = ok.clone();
        bad["text"] = json!("x".repeat(17));
        bad["next_offset"] = json!(17);
        assert!(
            parse(&reply(&req, bad), &req).is_err(),
            "text beyond requested limit"
        );
        // A tail-shaped result labelled as read, and vice versa.
        let tail = attach_fixture("manage.tail_log", json!({"from_offset":10}));
        assert!(parse(&reply(&req, json!({"hex":"00","next_offset":1})), &req).is_err());
        assert!(parse(&reply(&tail, ok), &tail).is_err());

        // Tail: lowercase hex, exact count/cursor consistency, overflow, bound.
        assert!(parse(&reply(&tail, json!({"hex":"6869","next_offset":12})), &tail).is_ok());
        assert!(parse(&reply(&tail, json!({"hex":"","next_offset":10})), &tail).is_ok());
        for bad in [
            json!({"hex":"6869","next_offset":11}),
            json!({"hex":"68AB","next_offset":12}),
            json!({"hex":"686","next_offset":10}),
            json!({"hex":"68","next_offset":11,"extra":1}),
            json!({"hex":"00".repeat(65537),"next_offset":65547}),
        ] {
            assert!(parse(&reply(&tail, bad), &tail).is_err());
        }
        let max = attach_fixture("manage.tail_log", json!({"from_offset":u64::MAX}));
        assert!(parse(&reply(&max, json!({"hex":"00","next_offset":0})), &max).is_err());
        // Wrong version/op/ID, duplicate keys, and trailing bytes.
        for field in ["version", "operation_id", "op"] {
            let mut bad = reply(&tail, json!({"hex":"","next_offset":10}));
            bad[field] = json!("wrong");
            assert!(parse(&bad, &tail).is_err());
        }
        let raw = serde_json::to_string(&reply(&tail, json!({"hex":"","next_offset":10})))
            .unwrap()
            .replace(
                "\"op\":\"manage.tail_log\"",
                "\"op\":\"manage.read\",\"op\":\"manage.tail_log\"",
            );
        assert!(response(raw.as_bytes(), &tail).is_err());
        // Failed receipts carry the receipt error and no result; queued carries neither.
        let err =
            json!({"code":"unavailable","message":"unavailable","retryable":true,"details":{}});
        let mut failed = reply(&tail, Value::Null);
        failed["receipt"] =
            json!({"operation_id":"11".repeat(16),"state":"failed","step":null,"error":err});
        failed["error"] = err.clone();
        assert!(parse(&failed, &tail).is_ok());
        failed["error"] = Value::Null;
        assert!(parse(&failed, &tail).is_err());
        let mut queued = reply(&tail, Value::Null);
        queued["receipt"] = receipt("queued");
        assert!(parse(&queued, &tail).is_ok());
        queued["result"] = json!({"hex":"","next_offset":10});
        assert!(parse(&queued, &tail).is_err());
    }

    #[test]
    fn operator_response_rejects_ambiguous_or_unbound_receipts() {
        let req = json!({"version":"local-1","operation_id":"11".repeat(16),"op":"deploy"});
        let value = json!({"version":"local-1","operation_id":req["operation_id"],"op":"deploy","receipt":{"operation_id":req["operation_id"],"state":"applied","step":1,"error":null},"result":null,"error":null});
        assert!(applied(
            &response(&serde_json::to_vec(&value).unwrap(), &req).unwrap()
        ));
        for field in ["version", "operation_id", "op"] {
            let mut bad = value.clone();
            bad[field] = json!("wrong");
            assert!(response(&serde_json::to_vec(&bad).unwrap(), &req).is_err());
        }
        let raw = serde_json::to_string(&value).unwrap().replace(
            "\"state\":\"applied\"",
            "\"state\":\"failed\",\"state\":\"applied\"",
        );
        assert!(response(raw.as_bytes(), &req).is_err());
        let mut bad = value.clone();
        bad["receipt"]["extra"] = json!(true);
        assert!(response(&serde_json::to_vec(&bad).unwrap(), &req).is_err());
        let mut bad = value.clone();
        bad["receipt"]["operation_id"] = json!("22".repeat(16));
        assert!(response(&serde_json::to_vec(&bad).unwrap(), &req).is_err());
        assert!(response(format!("{value} null").as_bytes(), &req).is_err());
    }
}
