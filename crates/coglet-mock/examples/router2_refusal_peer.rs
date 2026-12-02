//! Router 2.0 removed-method and obsolete-version refusal peer.
//!
//! The device side writes harness frames RAW on a fresh QUIC stream of an
//! authenticated connection to either real router backend (production Kernel
//! wrapper or MockHub). No Session client validation, method canonicalization or
//! reply synthesis sits between the harness and the router, so removed names
//! and obsolete version offers reach the router's real listener/Session/Kernel.
//! Only canonical typed replies, or the exact QUIC reset code 1, qualify.
//!
//! After every refusal an independent read-only SQLite dump of EVERY kernel.db
//! table must equal the baseline captured before the first refused request. Only
//! the explicit positive controls (2.0 enrollment / hub.health) may change it,
//! and then the exact expected durable state is checked.
use coglet_mock::hub::Result;
use coglet_proto::{
    authority::Grant,
    transport::{ALPN, Role, Session},
    wire,
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use rusqlite::{Connection, OpenFlags, types::ValueRef};
use serde_json::{Value, json};
use std::{collections::BTreeMap, path::Path, time::Duration};
use tokio::io::AsyncWriteExt;

#[allow(dead_code)]
#[path = "support/router2_oracle.rs"]
mod oracle;

#[allow(dead_code)]
#[path = "support/router2_backend.rs"]
mod backend;
use backend::Backend;

const VERSION_CASES: &[&str] = &[
    "refusal-version-obsolete-not-consumed",
    "refusal-version-obsolete-then-2-0-control",
    "refusal-version-reenroll-obsolete",
];

fn supported(case: &str) -> bool {
    VERSION_CASES.contains(&case)
        || (case.starts_with("refusal-removed-") && case.contains("-git-"))
}

fn pre_enrolled(case: &str) -> bool {
    case != "refusal-version-obsolete-not-consumed"
        && case != "refusal-version-obsolete-then-2-0-control"
        && !case.contains("-before-enroll-")
}

type Dump = BTreeMap<String, Vec<String>>;

/// Every table, every row, rendered exactly. Read-only: never migrates/repairs.
fn dump(path: &Path) -> Result<Dump> {
    let mut connection = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    // One read transaction: all tables belong to the same committed snapshot.
    let db = connection.transaction()?;
    let tables = db
        .prepare("SELECT name FROM sqlite_master WHERE type='table' AND name NOT LIKE 'sqlite_%' ORDER BY name")?
        .query_map([], |r| r.get::<_, String>(0))?
        .collect::<rusqlite::Result<Vec<_>>>()?;
    let mut out = Dump::new();
    for table in tables {
        let mut statement = db.prepare(&format!("SELECT * FROM \"{table}\""))?;
        let columns = statement.column_count();
        let mut rows = statement
            .query_map([], |r| {
                let mut cells = Vec::new();
                for i in 0..columns {
                    cells.push(match r.get_ref(i)? {
                        ValueRef::Null => "N".to_owned(),
                        ValueRef::Integer(v) => format!("I{v}"),
                        ValueRef::Real(v) => format!("R{:016x}", v.to_bits()),
                        ValueRef::Text(v) => format!("T{}", hex::encode(v)),
                        ValueRef::Blob(v) => format!("B{}", hex::encode(v)),
                    });
                }
                // Length-delimited JSON rather than a join delimiter: arbitrary
                // SQLite TEXT (including invalid UTF-8) cannot alias another row.
                Ok(serde_json::to_string(&cells).expect("strings serialize"))
            })?
            .collect::<rusqlite::Result<Vec<_>>>()?;
        rows.sort();
        out.insert(table, rows);
    }
    Ok(out)
}

async fn snapshot(path: &Path) -> Result<Dump> {
    let path = path.to_owned();
    tokio::task::spawn_blocking(move || dump(&path)).await?
}

fn identical(before: &Dump, after: &Dump) -> Result<()> {
    if before.is_empty() {
        return Err("empty durable baseline".into());
    }
    let changed: Vec<String> = before
        .keys()
        .chain(after.keys())
        .filter(|t| before.get(*t) != after.get(*t))
        .map(|t| format!("{t}: {:?} -> {:?}", before.get(t), after.get(t)))
        .collect();
    if !changed.is_empty() {
        return Err(format!(
            "refused request changed durable router state: {}",
            changed.join("; ")
        )
        .into());
    }
    Ok(())
}

/// Positive controls must not launder unrelated durable effects into a new baseline.
fn allowed_changes(before: &Dump, after: &Dump, method: &str) -> Result<()> {
    if method == "hub.enroll" {
        let old = before.get("proto_invites").ok_or("missing invites")?;
        if old.len() != 1 {
            return Err("expected one independently provisioned invite".into());
        }
        let mut cells: Vec<String> = serde_json::from_str(&old[0])?;
        if cells.len() != 4 || !matches!(cells[3].as_str(), "I0" | "I1") {
            return Err("invalid invite baseline".into());
        }
        // Schema: hash,peer,grants,used. ONLY used may change 0->1 on initial
        // enrollment; re-enrollment (already I1) must preserve the entire row.
        cells[3] = "I1".into();
        if after.get("proto_invites") != Some(&vec![serde_json::to_string(&cells)?]) {
            return Err("enrollment changed stored invite identity/grants".into());
        }
    }
    let allowed: &[&str] = match method {
        "hub.enroll" => &["proto_peers", "proto_invites", "proto_grants", "audit"],
        "hub.health" => &["health"],
        _ => return Err("unexpected control".into()),
    };
    let mut before = before.clone();
    let mut after = after.clone();
    for table in allowed {
        before.remove(*table);
        after.remove(*table);
    }
    identical(&before, &after)
}

/// Exact append-only audit provenance, not just row counts or self-observed data.
fn check_enrollment_audit(
    before: &Dump,
    after: &Dump,
    peer: &str,
    operation: &Value,
) -> Result<()> {
    let old = before.get("audit").ok_or("missing audit table")?;
    let new = after.get("audit").ok_or("missing audit table")?;
    let mut expected = old.clone();
    for (offset, outcome) in ["attempt", "enrolled"].into_iter().enumerate() {
        let record =
            json!({"method":"hub.enroll","peer":peer,"operation_id":operation,"outcome":outcome});
        let cells = vec![
            format!("I{}", old.len() + offset + 1),
            format!("T{}", hex::encode(serde_json::to_vec(&record)?)),
        ];
        expected.push(serde_json::to_string(&cells)?);
    }
    expected.sort();
    if &expected != new {
        return Err(format!(
            "enrollment original-ID/audit provenance differs: expected {expected:?}, actual {new:?}"
        )
        .into());
    }
    Ok(())
}

fn check_terminal(request: &Value, reply: &Value, expected: &Value) -> Result<()> {
    if reply["correlation_id"] != request["correlation_id"] {
        return Err("terminal correlation differs from original request".into());
    }
    if let Some(code) = expected["error.code"].as_str() {
        let want = json!({"correlation_id":request["correlation_id"],"type":"error",
            "error":{"code":code,"message":code,"retryable":false}});
        if reply != &want {
            return Err("noncanonical/disclosing refusal".into());
        }
    }
    Ok(())
}

/// Exact reset code 1, with no preceding reply bytes and no clean FIN.
fn require_reset_one(
    result: std::result::Result<Option<usize>, iroh::endpoint::ReadError>,
) -> Result<()> {
    if matches!(result, Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner() == 1) {
        Ok(())
    } else {
        Err(format!("removed/invalid request must reset exactly code 1: {result:?}").into())
    }
}

async fn enroll_fixture(
    connection: &iroh::endpoint::Connection,
    device: iroh::EndpointId,
    token: &str,
) -> Result<Session> {
    let session = Session::new(connection.clone(), device, Role::Device)?;
    let reply = session
        .request(
            json!({"method":"hub.enroll","target":null,"timeout_ms":2000,
            "correlation_id":"ff".repeat(16),
            "params":{"offer":{"versions":["2.0"]},"invite":token}}),
        )
        .await?;
    if reply["type"] != "reply" || reply["result"]["selection"]["version"] != "2.0" {
        return Err("fixture 2.0 enrollment failed".into());
    }
    Ok(session)
}

#[tokio::main]
async fn main() -> Result<()> {
    let case = std::env::var("COGLET_CONFORMANCE_CASE")?;
    if !supported(&case) {
        return Err("unsupported refusal fixture".into());
    }
    let fixture: Value =
        serde_json::from_slice(&std::fs::read(format!("conformance/hub2/{case}.json"))?)?;
    let steps = fixture["steps"].as_array().ok_or("bad steps")?;
    let router = Backend::start().await?;
    let device = Endpoint::builder(presets::Minimal)
        .secret_key(SecretKey::from_bytes(&[3; 32]))
        .bind()
        .await?;
    let grants = vec![Grant {
        method: "hub.health".into(),
        target: None,
        expires: u64::MAX,
        generation: 0,
    }];
    router.kernel().open_window(Duration::from_secs(60)).await?;
    let token = "11".repeat(32);
    router
        .kernel()
        .test_invite(
            device.id(),
            token.clone(),
            Duration::from_secs(60),
            grants.clone(),
        )
        .await?;
    // The harness-sent enrollment cases begin unenrolled; the others begin
    // from an actually enrolled, negotiated 2.0 session.
    let db = router.state_path().join("kernel.db");
    let provisioned = snapshot(&db).await?;
    let pre_enrolled = pre_enrolled(&case);
    let raw = device.connect(router.addr(), ALPN).await?;
    // Keep the Session alive for the fixture enrollment only; every operation
    // under test is written raw on a separate stream of the same connection.
    let _session = if pre_enrolled {
        Some(enroll_fixture(&raw, device.id(), &token).await?)
    } else {
        None
    };
    let mut baseline = snapshot(&db).await?;
    if pre_enrolled {
        allowed_changes(&provisioned, &baseline, "hub.enroll")?;
        check_enrollment_audit(
            &provisioned,
            &baseline,
            &device.id().to_string(),
            &json!("ff".repeat(16)),
        )?;
    }
    let mut enrolled_now = pre_enrolled;
    eprintln!("COGLET_ROUTER_READY");

    let mut input = tokio::io::stdin();
    let mut output = tokio::io::stdout();
    let mut active: Option<(
        iroh::endpoint::SendStream,
        iroh::endpoint::RecvStream,
        Value,
    )> = None;
    let mut control_health: Option<Value> = None;
    for (index, step) in steps.iter().enumerate() {
        if step.get("send").is_some() {
            let frame = wire::read_frame(&mut input).await?;
            if active.is_some() {
                return Err("fixture opened overlapping operation".into());
            }
            let (mut send, recv) = raw.open_bi().await?;
            let method = frame["method"].as_str().unwrap_or_default().to_owned();
            if method == "hub.health" && frame["params"].get("uptime_ms").is_some() {
                control_health = Some(frame["params"].clone());
            }
            // No validation, canonicalization or version filtering here.
            wire::write_frame(&mut send, &frame).await?;
            send.finish()?;
            active = Some((send, recv, frame));
        } else if step.get("match").is_some() {
            let (_, mut recv, request) = active.take().ok_or("read without request")?;
            let method = request["method"].as_str().ok_or("missing method")?;
            let reply =
                tokio::time::timeout(Duration::from_secs(5), wire::read_frame(&mut recv)).await??;
            let eof = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0])).await??;
            if eof.is_some() {
                return Err("unexpected trailing router bytes".into());
            }
            let after = snapshot(&db).await?;
            check_terminal(&request, &reply, &step["match"])?;
            let success = reply["type"] == "reply";
            if success {
                // Only explicit 2.0 positive controls may change durable state.
                match method {
                    "hub.enroll" => {
                        if reply["result"]["selection"]["version"] != "2.0" {
                            return Err("control must select exactly 2.0".into());
                        }
                        if !enrolled_now {
                            let (path, peer, grants) =
                                (db.clone(), device.id().to_string(), grants.clone());
                            tokio::task::spawn_blocking(move || {
                                oracle::enrollment(&path, &peer, &peer, true, &grants)
                            })
                            .await??;
                            enrolled_now = true;
                        }
                        check_enrollment_audit(
                            &baseline,
                            &after,
                            &device.id().to_string(),
                            &request["correlation_id"],
                        )?;
                    }
                    "hub.health" => {
                        let (path, peer, params) =
                            (db.clone(), device.id().to_string(), control_health.clone());
                        tokio::task::spawn_blocking(move || {
                            oracle::health(&path, &peer, params.as_ref())
                        })
                        .await??;
                    }
                    _ => return Err("unexpected successful operation".into()),
                }
                allowed_changes(&baseline, &after, method)?;
                baseline = after;
            } else {
                // Refusal: no allowlist/invite/grant/health/event/audit effect.
                identical(&baseline, &after)?;
                if !enrolled_now {
                    let (path, peer, grants) =
                        (db.clone(), device.id().to_string(), grants.clone());
                    tokio::task::spawn_blocking(move || {
                        oracle::enrollment(&path, &peer, &peer, false, &grants)
                    })
                    .await??;
                }
            }
            wire::write_frame(&mut output, &reply).await?;
            output.flush().await?;
        } else if step.get("expect_close").is_some() {
            let (_, mut recv, _) = active.take().ok_or("reset without request")?;
            let mut head = [0u8; 4];
            let result = tokio::time::timeout(Duration::from_secs(5), recv.read(&mut head)).await?;
            if matches!(result, Ok(Some(_))) {
                let mut rest = vec![0u8; 512];
                let n = tokio::time::timeout(Duration::from_secs(2), recv.read(&mut rest))
                    .await
                    .ok()
                    .and_then(|r| r.ok().flatten())
                    .unwrap_or(0);
                return Err(format!(
                    "router answered a removed request instead of resetting: {}{}",
                    hex::encode(head),
                    hex::encode(&rest[..n])
                )
                .into());
            }
            require_reset_one(result)?;
            let after = snapshot(&db).await?;
            identical(&baseline, &after)?;
            if !enrolled_now {
                let (path, peer, grants) = (db.clone(), device.id().to_string(), grants.clone());
                tokio::task::spawn_blocking(move || {
                    oracle::enrollment(&path, &peer, &peer, false, &grants)
                })
                .await??;
            }
            if index + 1 != steps.len() {
                // The harness treats expect_close as peer EOF, so it ends the case.
                return Err("closure must be the final fixture step".into());
            }
            // Same connection, fresh stream: the refusal must not poison it, and
            // the positive 2.0 control must still be admitted by the real router.
            let control = if enrolled_now {
                json!({"method":"hub.health","target":null,"timeout_ms":2000,
                    "correlation_id":"c0".repeat(16),
                    "params":{"device":"ed4928c628d1c2c6eae90338905995612959273a5c63f93636c14614ac8737d1",
                        "uptime_ms":1,"queue_depth":0,"available_bytes":1048576,"coglets":[]}})
            } else {
                json!({"method":"hub.enroll","target":null,"timeout_ms":2000,
                    "correlation_id":"c1".repeat(16),
                    "params":{"offer":{"versions":["2.0"]},"invite":token}})
            };
            let before_control = snapshot(&db).await?;
            let (mut send, mut recv) = raw.open_bi().await?;
            wire::write_frame(&mut send, &control).await?;
            send.finish()?;
            let reply =
                tokio::time::timeout(Duration::from_secs(5), wire::read_frame(&mut recv)).await??;
            if reply["type"] != "reply" || reply["correlation_id"] != control["correlation_id"] {
                return Err("positive control after removed method was not admitted".into());
            }
            if tokio::time::timeout(Duration::from_secs(5), recv.read(&mut [0]))
                .await??
                .is_some()
            {
                return Err("trailing positive-control bytes".into());
            }
            allowed_changes(
                &before_control,
                &snapshot(&db).await?,
                control["method"].as_str().ok_or("control method")?,
            )?;
            if enrolled_now {
                let (path, peer, params) = (
                    db.clone(),
                    device.id().to_string(),
                    control["params"].clone(),
                );
                tokio::task::spawn_blocking(move || oracle::health(&path, &peer, Some(&params)))
                    .await??;
            } else {
                check_enrollment_audit(
                    &before_control,
                    &snapshot(&db).await?,
                    &device.id().to_string(),
                    &control["correlation_id"],
                )?;
                if reply["result"]["selection"]["version"] != "2.0" {
                    return Err("post-refusal enrollment must select 2.0".into());
                }
                enrolled_now = true;
            }
        } else {
            return Err("unsupported refusal schedule step".into());
        }
    }
    if active.is_some() {
        return Err("unterminated refusal operation".into());
    }
    // Authority reopened independently of the router: the exact end state again.
    let (path, peer, grants) = (db.clone(), device.id().to_string(), grants.clone());
    let enrolled_final = enrolled_now;
    tokio::task::spawn_blocking(move || {
        oracle::enrollment(&path, &peer, &peer, enrolled_final, &grants)
    })
    .await??;
    drop(raw);
    device.close().await;
    router.close().await?;
    Ok(())
}

#[cfg(test)]
mod controls {
    use super::*;
    #[test]
    fn only_exact_reset_one_qualifies() {
        require_reset_one(Err(iroh::endpoint::ReadError::Reset(1u32.into()))).unwrap();
        for code in [0u32, 2, 100] {
            assert!(require_reset_one(Err(iroh::endpoint::ReadError::Reset(code.into()))).is_err());
        }
        assert!(require_reset_one(Ok(None)).is_err());
        assert!(require_reset_one(Ok(Some(1))).is_err());
    }
    #[test]
    fn bounded_refusal_and_control_oracles_reject_mutants() {
        let request = json!({"correlation_id":"01".repeat(16)});
        let expected = json!({"error.code":"unsupported_version"});
        let good = json!({"type":"error","correlation_id":request["correlation_id"],
            "error":{"code":"unsupported_version","message":"unsupported_version","retryable":false}});
        check_terminal(&request, &good, &expected).unwrap();
        for (field, value) in [
            ("message", json!("private payload")),
            ("retryable", json!(true)),
            ("details", json!({"secret":"private payload"})),
            ("code", json!("permission_denied")),
        ] {
            let mut bad = good.clone();
            bad["error"][field] = value;
            assert!(check_terminal(&request, &bad, &expected).is_err());
        }
        let mut bad = good;
        bad["correlation_id"] = json!("ff".repeat(16));
        assert!(check_terminal(&request, &bad, &expected).is_err());
        let before = Dump::from([
            ("health".into(), vec![]),
            ("audit".into(), vec![]),
            ("events".into(), vec![]),
        ]);
        let mut after = before.clone();
        after.get_mut("health").unwrap().push("control".into());
        allowed_changes(&before, &after, "hub.health").unwrap();
        after.get_mut("events").unwrap().push("leaked".into());
        assert!(allowed_changes(&before, &after, "hub.health").is_err());
    }

    #[test]
    fn enrollment_control_preserves_invite_grants_and_original_audit() {
        let row = |used: &str, grants: &str| {
            serde_json::to_string(&vec!["Thash", "Tpeer", grants, used]).unwrap()
        };
        let before = Dump::from([
            ("proto_invites".into(), vec![row("I0", "Tgrants")]),
            ("events".into(), vec![]),
        ]);
        let mut after = before.clone();
        after.insert("proto_invites".into(), vec![row("I1", "Tgrants")]);
        allowed_changes(&before, &after, "hub.enroll").unwrap();
        allowed_changes(&after, &after, "hub.enroll").unwrap();
        let mut corrupt = after.clone();
        corrupt.insert("proto_invites".into(), vec![row("I1", "Tcorrupt")]);
        assert!(allowed_changes(&before, &corrupt, "hub.enroll").is_err());
        assert!(allowed_changes(&after, &corrupt, "hub.enroll").is_err());
        let before = Dump::from([("audit".into(), vec![])]);
        let records: Vec<String> = ["attempt", "enrolled"].iter().enumerate().map(|(n, outcome)| {
            let record = json!({"method":"hub.enroll","peer":"peer","operation_id":"original","outcome":outcome});
            serde_json::to_string(&vec![format!("I{}", n+1), format!("T{}", hex::encode(serde_json::to_vec(&record).unwrap()))]).unwrap()
        }).collect();
        let after = Dump::from([("audit".into(), records)]);
        check_enrollment_audit(&before, &after, "peer", &json!("original")).unwrap();
        assert!(check_enrollment_audit(&before, &after, "peer", &json!("foreign")).is_err());
        assert!(check_enrollment_audit(&before, &before, "peer", &json!("original")).is_err());
    }

    #[test]
    fn dump_keeps_exact_text_bytes_and_unambiguous_cell_boundaries() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch("CREATE TABLE a(x TEXT, y TEXT); INSERT INTO a VALUES('a', 'b');")
            .unwrap();
        let base = dump(&path).unwrap();
        db.execute("UPDATE a SET x=?1, y=?2", ["a\u{1f}Tb", "c"])
            .unwrap();
        let delimiter = dump(&path).unwrap();
        assert!(identical(&base, &delimiter).is_err());
        db.execute("UPDATE a SET x=?1, y=?2", ["a", "b\u{1f}Tc"])
            .unwrap();
        assert!(identical(&delimiter, &dump(&path).unwrap()).is_err());
        db.execute_batch("UPDATE a SET x=CAST(x'80' AS TEXT)")
            .unwrap();
        let invalid = dump(&path).unwrap();
        db.execute_batch("UPDATE a SET x=CAST(x'81' AS TEXT)")
            .unwrap();
        assert!(identical(&invalid, &dump(&path).unwrap()).is_err());
    }

    #[test]
    fn dump_observer_detects_any_row_change_and_never_repairs() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let db = Connection::open(&path).unwrap();
        db.execute_batch(
            "CREATE TABLE a(x TEXT); INSERT INTO a VALUES('1'); CREATE TABLE b(y BLOB);",
        )
        .unwrap();
        let base = dump(&path).unwrap();
        identical(&base, &dump(&path).unwrap()).unwrap();
        db.execute("INSERT INTO b VALUES(x'00')", []).unwrap();
        assert!(identical(&base, &dump(&path).unwrap()).is_err());
        db.execute("DELETE FROM b", []).unwrap();
        db.execute("UPDATE a SET x='2'", []).unwrap();
        assert!(identical(&base, &dump(&path).unwrap()).is_err());
        assert!(dump(&dir.path().join("missing.db")).is_err());
        assert!(identical(&Dump::new(), &Dump::new()).is_err());
    }
}
