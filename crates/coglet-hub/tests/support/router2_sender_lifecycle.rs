//! Production local-1 lifecycle sender, distinct from protected R3 publication.
//! The integer-WAT profile is DEV-only. No raw Session lifecycle request is
//! issued by this oracle: all device callbacks must be exact saga children.
use super::*;
use coglet_hub::Store;
use coglet_proto::manage_patch::Patch;
#[allow(dead_code)]
#[path = "../../../coglet-mock/examples/support/router2_sql_snapshot.rs"]
mod sql_snapshot;

// Local saga admission legitimately retains a failed receipt/audit. Missing
// exact sender grants must nevertheless stop BEFORE build or any device I/O.
async fn sender_grant_isolation<'a>(
    router: &Backend,
    observed: &LoseAck,
    root: &Path,
    uid: u32,
    controls: impl IntoIterator<Item = (&'a str, &'a Value)>,
    first_id: u8,
) {
    let path = router.state_path().join("kernel.db");
    let authority = rusqlite::Connection::open(&path).unwrap();
    let receiver = root.join("device.db");
    let mut saved = Vec::new();
    let original_callbacks = observed.callbacks.lock().unwrap().clone();
    for (index, (method, base)) in controls.into_iter().enumerate() {
        let mut request = base.clone();
        request["operation_id"] = json!(hex::encode([first_id + index as u8; 16]));
        request["timeout_ms"] = json!(3000);
        let device = request["params"]["device"].as_str().unwrap();
        let target = request["params"]["target"].as_str().unwrap();
        let row: Vec<rusqlite::types::Value> = authority
            .prepare("SELECT * FROM proto_grants WHERE peer=?1 AND method=?2 AND target=?3")
            .unwrap()
            .query_row(rusqlite::params![device, method, target], |r| {
                (0..r.as_ref().column_count()).map(|c| r.get(c)).collect()
            })
            .unwrap();
        assert_eq!(
            authority
                .execute(
                    "DELETE FROM proto_grants WHERE peer=?1 AND method=?2 AND target=?3",
                    rusqlite::params![device, method, target]
                )
                .unwrap(),
            1
        );
        let before = sql_snapshot::dump(&path).unwrap();
        let receiver_before = sql_snapshot::dump(&receiver).unwrap();
        let wal = root
            .join("wal")
            .join(hash(target.as_bytes()))
            .join("state.wal");
        let wal_bytes = || match std::fs::read(&wal) {
            Ok(bytes) => Some(bytes),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
            Err(e) => panic!("read original WAL: {e}"),
        };
        let wal_before = wal_bytes();
        assert_eq!(wal_before.is_some(), request["op"] == "status");
        let reply =
            tokio::time::timeout(Duration::from_secs(5), call(router.state_path(), &request))
                .await
                .unwrap();
        assert_eq!(reply["receipt"]["state"], "failed", "{method}: {reply}");
        assert_eq!(reply["receipt"]["error"]["code"], "permission_denied");
        assert_eq!(reply["receipt"]["operation_id"], request["operation_id"]);
        assert!(reply["result"].is_null() && reply["error"].is_null());
        assert_eq!(*observed.callbacks.lock().unwrap(), original_callbacks);
        assert_eq!(sql_snapshot::dump(&receiver).unwrap(), receiver_before);
        assert_eq!(wal_bytes(), wal_before, "{method}: original WAL changed");
        let mut after = sql_snapshot::dump(&path).unwrap();
        let mut unchanged = before;
        // Validate the exact allowed local custody below, instead of pretending
        // a failed saga leaves its router database entirely unchanged.
        for table in ["operator_operations", "operator_sagas", "audit"] {
            let actual = after.remove(table).unwrap();
            let original = unchanged.remove(table).unwrap();
            let added = if table == "audit" { 2 } else { 1 };
            assert_eq!(actual.len(), original.len() + added);
            assert!(
                original.iter().all(|row| actual.contains(row)),
                "historical {table} changed"
            );
        }
        assert_eq!(after, unchanged, "{method}: unrelated router state changed");
        let p = progress(&authority, uid, &request);
        assert_eq!(p["children"], json!([]));
        assert_eq!(p["attempted"], json!([]));
        assert_eq!(p["outcomes"], json!([]));
        let audits: Vec<String> = authority.prepare("SELECT record FROM audit WHERE json_extract(record,'$.operation_id')=?1 ORDER BY id").unwrap()
            .query_map([request["operation_id"].as_str().unwrap()], |r| r.get(0)).unwrap().map(Result::unwrap).collect();
        assert_eq!(audits.len(), 2);
        for (record, expected) in audits.iter().zip(["operator.admit", "operator.finish"]) {
            let record: Value = serde_json::from_str(record).unwrap();
            assert_eq!(record["method"], expected);
            assert_eq!(record["uid"], uid);
            assert_eq!(record["op"], request["op"]);
        }
        let placeholders = vec!["?"; row.len()].join(",");
        authority
            .execute(
                &format!("INSERT INTO proto_grants VALUES({placeholders})"),
                rusqlite::params_from_iter(row),
            )
            .unwrap();
        saved.push((request, reply));
    }
    // Original failed IDs stay immutable after full grants are restored and
    // cannot become a new deployment merely because authority healed.
    let before = sql_snapshot::dump(&path).unwrap();
    for (request, reply) in saved {
        assert_eq!(call(router.state_path(), &request).await, reply);
    }
    assert_eq!(sql_snapshot::dump(&path).unwrap(), before);
    assert_eq!(*observed.callbacks.lock().unwrap(), original_callbacks);
}
// Read the original frames without production recovery (which may repair tails).
mod wal {
    use super::*;
    use coglet_types_current as types;
    pub struct Frame {
        pub state: Value,
        pub journal: Value,
        pub log_stream: Option<String>,
    }
    pub fn read_frames(mut raw: &[u8]) -> Result<Vec<Frame>, Box<dyn std::error::Error>> {
        let mut previous = Value::Null;
        let mut result = Vec::new();
        while !raw.is_empty() {
            if raw.len() < 4 {
                return Err("partial WAL header".into());
            }
            let n = u32::from_be_bytes(raw[..4].try_into()?) as usize;
            raw = &raw[4..];
            if n == 0 || n > raw.len() {
                return Err("partial WAL frame".into());
            }
            let types::Value::Map(mut entries) = types::decode_profile(&raw[..n])? else {
                return Err("WAL map".into());
            };
            raw = &raw[n..];
            let at = entries
                .iter()
                .position(|(k, _)| k.as_text() == Some("hash"))
                .ok_or("checksum missing")?;
            let checksum = entries.remove(at).1;
            let digest = hash(&types::encode_profile(&types::Value::Map(entries.clone()))?);
            if checksum.as_text() != Some(digest.as_str()) {
                return Err("WAL checksum".into());
            }
            let frame: Value = types::Value::Map(entries).deserialized()?;
            if frame["previous"] != previous || frame.get("db_record").is_some() {
                return Err("WAL chain or unexpected database frame".into());
            }
            previous = json!(digest);
            result.push(Frame {
                state: frame["state"].clone(),
                journal: frame["journal"].clone(),
                log_stream: frame
                    .get("log_stream")
                    .map(|v| v.as_str().ok_or("log stream text").map(str::to_owned))
                    .transpose()?,
            });
        }
        if result.is_empty() {
            return Err("empty original WAL".into());
        }
        Ok(result)
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn reference_sender_lifecycle_deploy_stop_status() {
    run_fixture(
        "wave2a::reference_sender_lifecycle_deploy_stop_status",
        "reference",
    )
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn mock_sender_lifecycle_deploy_stop_status() {
    run_fixture("wave2a::mock_sender_lifecycle_deploy_stop_status", "mock").await;
}
fn schedule() -> Vec<Value> {
    let case: Value = serde_json::from_str(include_str!(
        "../../../../conformance/hub2/sender-lifecycle-deploy-stop-status.json"
    ))
    .unwrap();
    case["steps"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|s| s.get("send").cloned())
        .collect()
}
fn read_only(path: impl AsRef<Path>) -> rusqlite::Connection {
    rusqlite::Connection::open_with_flags(path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY).unwrap()
}
fn progress(db: &rusqlite::Connection, uid: u32, request: &Value) -> Value {
    let text: String = db
        .query_row(
            "SELECT progress FROM operator_sagas WHERE uid=?1 AND id=?2",
            rusqlite::params![uid, request["operation_id"].as_str().unwrap()],
            |r| r.get(0),
        )
        .unwrap();
    serde_json::from_str(&text).unwrap()
}
fn child(uid: u32, id: &Value, suffix: &str, target: &Value, method: &str, params: Value) -> Value {
    let hash = Sha256::digest(format!(
        "local-1/saga/{uid}/{}/{suffix}",
        id.as_str().unwrap()
    ));
    json!({"correlation_id":hex::encode(&hash[..16]),"method":method,"target":target,
        "timeout_ms":10000,"context":{"actor":format!("hub:{}",SecretKey::from_bytes(&[2;32]).public())},"params":params})
}

pub async fn exercise(
    router: &Backend,
    handler: &DeviceHandler,
    observed: &LoseAck,
    root: &Path,
    uid: u32,
    deploy: &Value,
    external: bool,
) {
    let requests = schedule();
    assert_eq!(requests.len(), 4);
    assert_eq!(
        requests[0], *deploy,
        "independently generated neutral source/identity pins"
    );
    let deploy_controls = METHODS
        .iter()
        .map(|&method| (method, &requests[if method == "hub.stop" { 2 } else { 0 }]));
    sender_grant_isolation(router, observed, root, uid, deploy_controls, 0xc0).await;
    let replies: Vec<Value> = if external {
        std::fs::write(
            root.join("operator-ready.pending"),
            router
                .state_path()
                .join("operator.sock")
                .as_os_str()
                .as_encoded_bytes(),
        )
        .unwrap();
        std::fs::rename(
            root.join("operator-ready.pending"),
            root.join("operator-ready"),
        )
        .unwrap();
        tokio::time::timeout(Duration::from_secs(140), async {
            while !root.join("operator-eof").exists() {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        })
        .await
        .unwrap();
        let transcript: Value =
            serde_json::from_slice(&std::fs::read(root.join("operator-transcript.json")).unwrap())
                .unwrap();
        let rows = transcript.as_array().unwrap();
        assert_eq!(rows.len(), requests.len());
        for (row, request) in rows.iter().zip(&requests) {
            assert_eq!(
                row["request"], *request,
                "bridge cannot rewrite local-1 requests"
            );
        }
        rows.iter().map(|r| r["reply"].clone()).collect()
    } else {
        let mut replies = Vec::new();
        for request in &requests {
            replies.push(
                tokio::time::timeout(Duration::from_secs(35), call(router.state_path(), request))
                    .await
                    .unwrap(),
            );
        }
        replies
    };
    for (request, reply) in requests.iter().zip(&replies) {
        for field in ["version", "op", "operation_id"] {
            assert_eq!(reply[field], request[field]);
        }
        assert_eq!(reply["receipt"]["operation_id"], request["operation_id"]);
        assert_eq!(reply["receipt"]["state"], "applied", "{reply}");
        assert!(reply["error"].is_null());
    }
    assert_eq!(replies[1]["result"]["state"], "running");
    assert_eq!(replies[3]["result"]["state"], "stopped");
    // The neutral stopped status is the authorized control on this same installed
    // target. Withdraw only its sender grant and probe with a fresh direct status
    // ID after the bridge has completed the unmodified eight-callback schedule.
    assert_eq!(requests[3]["op"], "status");
    sender_grant_isolation(
        router,
        observed,
        root,
        uid,
        [("hub.status", &requests[3])],
        0xdf,
    )
    .await;
    let target = &deploy["params"]["target"];
    let target_str = target.as_str().unwrap();
    let hub = SecretKey::from_bytes(&[2; 32]).public().to_string();
    let device = deploy["params"]["device"].as_str().unwrap();
    let actor = format!("hub:{hub}");
    let store = Store::open(router.state_path().join("kernel.db")).unwrap();
    let artifact = store
        .build_artifact(uid, deploy["operation_id"].as_str().unwrap())
        .unwrap()
        .unwrap();
    let patch = Patch::decode(&artifact.patch).unwrap();
    patch.verify(&hub, target_str).unwrap();
    assert_eq!(patch.value(), &artifact.signed);
    assert_eq!(artifact.signed["generation"], 1);
    assert_eq!(
        artifact.reproduction["request"]["source_tree"],
        deploy["params"]["source_tree"]
    );
    let db = read_only(router.state_path().join("kernel.db"));
    let mut expected_children = vec![
        child(
            uid,
            &requests[0]["operation_id"],
            "preflight",
            target,
            "hub.status",
            json!({}),
        ),
        child(
            uid,
            &requests[0]["operation_id"],
            "patch",
            target,
            "manage.patch",
            json!({"size":artifact.patch.len(),"sha256":hash(&artifact.patch)}),
        ),
        child(
            uid,
            &requests[0]["operation_id"],
            "install",
            target,
            "hub.install",
            json!({"initial":artifact.signed["revision"],"delegation":artifact.signed["delegation"]}),
        ),
        child(
            uid,
            &requests[0]["operation_id"],
            "start",
            target,
            "hub.start",
            json!({}),
        ),
        child(
            uid,
            &requests[0]["operation_id"],
            "running",
            target,
            "hub.status",
            json!({}),
        ),
    ];
    // Delegation is a fixed fixture input signed by the coglet, not artifact output.
    let delegation = lifecycle::sign(
        &SecretKey::from_bytes(&[73; 32]),
        json!({"purpose":"delegation",
        "hub":hub,"device":device,"coglet":target,"generation":1,"expires":NOW+10000,"methods":METHODS}),
    );
    expected_children[2]["params"]["delegation"] = delegation.clone();
    for request in &requests[1..] {
        let op = request["op"].as_str().unwrap();
        expected_children.push(child(
            uid,
            &request["operation_id"],
            op,
            target,
            if op == "stop" {
                "hub.stop"
            } else {
                "hub.status"
            },
            json!({}),
        ));
    }
    let mut offset = 0;
    for (index, request) in requests.iter().enumerate() {
        let progress = progress(&db, uid, request);
        let n = if index == 0 { 5 } else { 1 };
        assert_eq!(progress["format"], "manage.patch/v1");
        assert_eq!(progress["actor"], actor);
        assert_eq!(
            progress["children"],
            json!(&expected_children[offset..offset + n])
        );
        assert_eq!(progress["attempted"], json!(vec![true; n]));
        let outcomes = progress["outcomes"].as_array().unwrap();
        assert_eq!(outcomes.len(), n);
        for outcome in outcomes {
            assert_eq!(outcome["state"], "applied");
        }
        if index == 0 {
            assert_eq!(outcomes[0]["observation"]["state"], "stopped");
            assert_eq!(outcomes[4]["observation"]["state"], "running");
            assert_eq!(progress["tree"], artifact.signed["revision"]);
            assert_eq!(progress["generation"], 1);
        } else if request["op"] == "status" {
            assert_eq!(outcomes[0]["observation"], replies[index]["result"]);
        }
        let response: String = db
            .query_row(
                "SELECT response FROM operator_operations WHERE uid=?1 AND id=?2",
                rusqlite::params![uid, request["operation_id"].as_str().unwrap()],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(
            serde_json::from_str::<Value>(&response).unwrap(),
            replies[index]
        );
        offset += n;
    }
    let callbacks = observed.callbacks.lock().unwrap().clone();
    assert_eq!(
        callbacks,
        expected_children
            .iter()
            .map(|r| json!({"request":r,"peer":hub,"local":device}))
            .collect::<Vec<_>>(),
        "every actual receiver callback, in order; no raw lifecycle setup or relabelled frames"
    );
    // Receiving SQL owns the signed bytes and operation, independently of callbacks.
    let receiver = read_only(root.join("device.db"));
    let (request, bytes, receipt): (String,Vec<u8>,String) = receiver.query_row(
        "SELECT request,patch,receipt FROM proto_patch_operations WHERE peer=?1 AND operation_id=?2 AND target=?3",
        rusqlite::params![hub,expected_children[1]["correlation_id"].as_str().unwrap(),target_str],
        |r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap();
    assert_eq!(bytes, artifact.patch);
    assert_eq!(
        serde_json::from_str::<Value>(&request).unwrap(),
        expected_children[1]
    );
    assert_eq!(
        serde_json::from_str::<Value>(&receipt).unwrap()["state"],
        "applied"
    );
    // Exact method/target grants and actor scopes, not a wildcard or peer-only grant.
    for path in [
        root.join("device.db"),
        router.state_path().join("kernel.db"),
    ] {
        let db = read_only(path);
        let mut q = db
            .prepare(
                "SELECT method,target,expires,generation FROM proto_grants ORDER BY method,target",
            )
            .unwrap();
        let rows: Vec<(String, String, String, String)> = q
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))
            .unwrap()
            .map(Result::unwrap)
            .collect();
        let mut expected: Vec<_> = METHODS
            .iter()
            .map(|m| {
                (
                    (*m).to_owned(),
                    target_str.to_owned(),
                    (NOW + 10000).to_string(),
                    "1".to_owned(),
                )
            })
            .collect();
        expected.sort();
        assert_eq!(rows, expected);
    }
    let mut q = receiver.prepare("SELECT actor,ticket,method,target,expires,generation FROM proto_scopes ORDER BY method").unwrap();
    let rows: Vec<(String, String, String, String, String, String)> = q
        .query_map([], |r| {
            Ok((
                r.get(0)?,
                r.get(1)?,
                r.get(2)?,
                r.get(3)?,
                r.get(4)?,
                r.get(5)?,
            ))
        })
        .unwrap()
        .map(Result::unwrap)
        .collect();
    let mut expected: Vec<_> = METHODS
        .iter()
        .map(|m| {
            (
                actor.clone(),
                String::new(),
                (*m).to_owned(),
                target_str.to_owned(),
                (NOW + 10000).to_string(),
                "1".to_owned(),
            )
        })
        .collect();
    expected.sort_by(|a, b| a.2.cmp(&b.2));
    assert_eq!(rows, expected);
    handler.drain_receiver(target_str).await.unwrap();
    let raw = std::fs::read(
        root.join("wal")
            .join(hash(target_str.as_bytes()))
            .join("state.wal"),
    )
    .unwrap();
    let frames = wal::read_frames(&raw).unwrap();
    assert!(
        frames
            .iter()
            .all(|f| f.journal.is_null() && f.log_stream.is_none()),
        "lifecycle alone must not enter guest"
    );
    let state = &frames.last().unwrap().state;
    assert_eq!(state["managed"]["running"], false);
    assert_eq!(state["managed"]["paused"], false);
    assert_eq!(state["runtime"]["step"], 0);
    assert_eq!(
        state["receiver"],
        json!({"active_step":null,"retired_wakes":[],"cancellations":{},"rejected_actions":{},"operations":{},"pending":[],"messages":{},"audit":[]})
    );
    assert_eq!(state["managed"]["cancellation_pending"], false);
    assert!(state["managed"]["recovery_fault"].is_null());
    assert!(state["runtime"]["unresolved_attempt"].is_null());
    assert_eq!(state["router"]["queue"], json!([]));
    let prepared = patch
        .prepare(&hub, target_str, &BTreeMap::new(), None, 0, |files| {
            coglet_proto::manage_code::validate_code(files, 64 * 1024 * 1024)
        })
        .unwrap();
    assert_eq!(
        prepared.files()["bin/step.wasm"],
        hex::encode(wat::parse_str(lifecycle::WAT).unwrap()),
        "DEV-only builder must install the pinned integer-WAT bytes"
    );
    assert_eq!(
        prepared.files()["manifest.json"],
        hex::encode(std::fs::read(root.join("source/manifest.json")).unwrap())
    );
    let files: BTreeMap<_, _> = prepared
        .files()
        .iter()
        .map(|(k, v)| (format!("/code/{k}"), v.clone()))
        .collect();
    assert_eq!(state["runtime"]["files"], json!(files));
    let managed = &state["managed"]["operations"];
    assert_eq!(managed.as_object().unwrap().len(), 2);
    for index in [3, 6] {
        let request = &expected_children[index];
        let id = request["correlation_id"].as_str().unwrap();
        assert_eq!(
            managed[id]["scope"],
            json!({"actor":actor,"method":request["method"]})
        );
        assert_eq!(
            managed[id]["receipt"],
            json!({"operation_id":id,"state":"applied","step":0,"error":null})
        );
        assert_eq!(managed[id]["intent"],hash(&coglet_proto::wire::encode(&json!({"peer":hub,"method":request["method"],"target":target,"params":request["params"],"context":request["context"]})).unwrap()));
    }
    let recovery = &state["managed"]["recovery"];
    assert_eq!(
        recovery["operation_id"],
        expected_children[3]["correlation_id"]
    );
    assert_eq!(recovery["delegation"], delegation);
    assert_eq!(recovery["grant_generation"], 1);
    assert_eq!(recovery["delegation_generation"], 1);
    std::fs::write(root.join("lifecycle-proof.json"),serde_json::to_vec(&json!({"scope":"DEV-only-integer-WAT-production-lifecycle-sender-not-protected-R3","callbacks":callbacks,"requests":requests,"replies":replies,"wal_sha256":hash(&raw),"wal_frames":frames.len(),"guest_steps":0})).unwrap()).unwrap();
}
