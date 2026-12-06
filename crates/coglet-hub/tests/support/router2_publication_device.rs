//! Actual device mutations and original WAL, not the separate local replay.
//! The enrolled router Session is a trusted-local raw sender, not Kernel relay
//! policy or a standalone signed trace export. Granted manage.read acquires the
//! public records over that Session before native replay. Both listeners use this
//! identical operation schedule after the neutral deploy has completed.
use super::*;
use coglet_runtime::{NativeEngine, Runtime};
#[path = "router2_publication_acquire.rs"]
mod acquire;

fn save(out: &Path, name: &str, value: &Value) {
    std::fs::write(out.join(name), serde_json::to_vec(value).unwrap()).unwrap();
}

fn request(target: &str, method: &str, id: u8, params: Value) -> Value {
    let actor = format!("hub:{}", SecretKey::from_bytes(&[2; 32]).public());
    let mut value = json!({"method":method,"target":target,"correlation_id":format!("{id:02x}").repeat(16),
        "timeout_ms":10000,"params":params});
    if method == "hub.inbox" {
        value["params"]["actor"] = json!(actor);
    } else {
        value["context"] = json!({"actor":actor});
    }
    value
}

async fn exchange(session: &Session, request: &Value, wire: &mut Vec<Value>, out: &Path) -> Value {
    let reply = session.request(request.clone()).await.unwrap();
    wire.push(json!({"request":request,"reply":reply}));
    save(out, "wire.json", &json!(wire));
    assert_eq!(reply["type"], "reply", "{reply}");
    reply["result"].clone()
}

fn terminal_state(req: &Value) -> &'static str {
    if req["method"] == "manage.step" && req["correlation_id"] == "b6".repeat(16) {
        "failed" // The exact admitted guest traps on original device step two.
    } else {
        "applied"
    }
}

fn expected_receipt(req: &Value) -> Value {
    let id = req["correlation_id"].as_str().unwrap();
    let byte = u8::from_str_radix(&id[..2], 16).unwrap();
    let guest_step = if byte == 0xb0 { 0 } else { (byte - 0xb1) / 2 };
    let failed = terminal_state(req) == "failed";
    let step = if req["method"] == "hub.inbox" {
        guest_step.saturating_sub(1)
    } else {
        guest_step
    };
    json!({"operation_id":id,"state":terminal_state(req),
        "step":(!failed).then_some(step),"error":failed.then(||
        json!({"code":"unavailable","message":"unavailable","retryable":false}))})
}

async fn mutation(session: &Session, req: &Value, wire: &mut Vec<Value>, out: &Path) -> Value {
    let mut result = exchange(session, req, wire, out).await;
    let deadline = tokio::time::Instant::now() + Duration::from_secs(15);
    loop {
        let receipt = result.get("receipt").unwrap_or(&result);
        if receipt["state"] != "queued" {
            assert_eq!(*receipt, expected_receipt(req), "{result}");
            return result;
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "unsettled {req}: {result}"
        );
        let poll = request(
            req["target"].as_str().unwrap(),
            "hub.receipt",
            0xf0,
            json!({"operation_id":req["correlation_id"]}),
        );
        result = exchange(session, &poll, wire, out).await;
        if result["state"] == "queued" {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

/// Parse the original bytes without opening production recovery (which could
/// truncate a partial tail). Both frame and journal checksum chains are checked.
fn frames(mut bytes: &[u8]) -> Vec<Value> {
    let mut previous = Value::Null;
    let mut result = Vec::new();
    while !bytes.is_empty() {
        assert!(bytes.len() >= 4);
        let n = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
        assert!(n > 0 && n <= bytes.len() - 4);
        let value: Value = coglet_proto::wire::decode(&bytes[4..4 + n]).unwrap();
        bytes = &bytes[4 + n..];
        let mut unhashed = value.clone();
        unhashed.as_object_mut().unwrap().remove("hash");
        assert_eq!(
            value["hash"],
            hash(&coglet_runtime::cbor(&unhashed).unwrap())
        );
        assert_eq!(value["previous"], previous);
        previous = value["hash"].clone();
        assert!(value.get("db_record").is_none());
        result.push(value);
    }
    assert!(!result.is_empty());
    result
}

pub async fn verify(
    handler: &DeviceHandler,
    root: &Path,
    export: &Path,
    target: &str,
    session: &Session,
    files: &BTreeMap<String, String>,
    wasm: &[u8],
) {
    let out = export.join("device");
    std::fs::create_dir(&out).unwrap();
    let wal = root
        .join("wal")
        .join(hash(target.as_bytes()))
        .join("state.wal");
    let initial = std::fs::read(&wal).unwrap();
    std::fs::write(out.join("before.wal"), &initial).unwrap();
    let mut wire = Vec::new();
    mutation(
        session,
        &request(target, "manage.pause", 0xb0, json!({})),
        &mut wire,
        &out,
    )
    .await;
    let mut mutations = Vec::new();
    for step in 0..3u8 {
        let message_id = format!("{:02x}", 0xd0 + step).repeat(16);
        let inbox = request(
            target,
            "hub.inbox",
            0xb1 + 2 * step,
            json!({"message":{
            "id":message_id,"sender":target,"event":{"source":target,"kind":"test.publication",
            "seq":step,"logical_time":step,"payload":{"step":step},"correlation_id":message_id}}}),
        );
        mutation(session, &inbox, &mut wire, &out).await;
        let step_request = request(target, "manage.step", 0xb2 + 2 * step, json!({}));
        mutation(session, &step_request, &mut wire, &out).await;
        mutations.extend([inbox, step_request]);
    }
    handler.drain_receiver(target).await.unwrap();
    let original = std::fs::read(&wal).unwrap();
    std::fs::write(out.join("original-device.wal"), &original).unwrap();
    // Actual original-ID receiver reconciliation and identical mutation retries
    // must not append WAL or run the guest again, including the trapping turn.
    for req in &mutations {
        let poll = request(
            target,
            "hub.receipt",
            0xf1,
            json!({"operation_id":req["correlation_id"]}),
        );
        let receipt = exchange(session, &poll, &mut wire, &out).await;
        assert_eq!(receipt, expected_receipt(req));
        let retry = exchange(session, req, &mut wire, &out).await;
        let expected = if req["method"] == "manage.step" {
            let byte =
                u8::from_str_radix(&req["correlation_id"].as_str().unwrap()[..2], 16).unwrap();
            json!({"step":(byte-0xb2)/2,"receipt":receipt})
        } else {
            receipt
        };
        assert_eq!(retry, expected);
        assert_eq!(
            std::fs::read(&wal).unwrap(),
            original,
            "retry or receipt changed device WAL"
        );
    }
    save(&out, "mutations.json", &json!(mutations));
    let all = frames(&original);
    let records: Vec<Value> = all
        .iter()
        .filter_map(|v| v.get("journal").filter(|j| !j.is_null()).cloned())
        .collect();
    save(&out, "records.json", &json!(records));
    assert_eq!(records.len(), 3);
    assert!(original.starts_with(&initial));
    let last = &all.last().unwrap()["state"];
    assert_eq!(last["runtime"]["step"], 3);
    assert_eq!(last["receiver"]["pending"], json!([]));
    assert!(last["receiver"]["active_step"].is_null());
    assert!(last["runtime"]["unresolved_attempt"].is_null());
    assert_eq!(last["router"]["queue"], json!([]));
    for (step, record) in records.iter().enumerate() {
        assert_eq!(record["step"], step);
        assert_eq!(record["engine"], pins()["runtime_engine"]);
        assert!(record["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(record["calls"][0]["op"], "log");
        assert_eq!(record["events"][0]["kind"], "runtime.inbox");
        assert_eq!(
            record["events"][0]["payload"]["id"],
            format!("{:02x}", 0xd0 + step).repeat(16)
        );
        for (name, bytes) in files {
            assert_eq!(record["output_files"][format!("/code/{name}")], *bytes);
        }
        let receiver = &last["receiver"];
        for req in &mutations[2 * step..2 * step + 2] {
            let id = req["correlation_id"].as_str().unwrap();
            let saved = &receiver["operations"][id];
            let is_step = req["method"] == "manage.step";
            let actor = if is_step {
                &req["context"]["actor"]
            } else {
                &req["params"]["actor"]
            };
            assert_eq!(saved["request"], *req);
            assert_eq!(
                saved["scope"],
                json!({"actor":actor,"method":req["method"]})
            );
            assert_eq!(saved["intent"], hash(&coglet_proto::wire::encode(&json!({
                "method":req["method"],"target":target,"params":req["params"],"context":req["context"]
            })).unwrap()));
            assert_eq!(saved["receipt"], expected_receipt(req));
            assert_eq!(
                saved["response"],
                if is_step {
                    json!({"step":step,"receipt":expected_receipt(req)})
                } else {
                    Value::Null
                }
            );
            let audit: Vec<Value> = receiver["audit"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|a| a["operation_id"] == id)
                .cloned()
                .collect();
            let queued_hash = if is_step {
                &record["input_hash"]
            } else {
                &record["before_hash"]
            };
            let after = if is_step {
                &record["output_hash"]
            } else {
                &record["input_hash"]
            };
            assert_eq!(
                audit,
                vec![
                    json!({"operation_id":id,"actor":actor,"ticket":null,"method":req["method"],"target":target,
                    "step":step.saturating_sub(1),"before_hash":queued_hash,"after_hash":queued_hash,"outcome":"queued"}),
                    json!({"operation_id":id,"actor":actor,"ticket":null,"method":req["method"],"target":target,
                    "step":if is_step {step} else {step.saturating_sub(1)},"before_hash":record["before_hash"],
                    "after_hash":after,"outcome":terminal_state(req)})
                ]
            );
        }
        if step < 2 {
            assert_eq!(record["status"], "committed");
        } else {
            assert_eq!(record["status"], "aborted");
            assert_eq!(record["failure"]["kind"], "trap");
            assert_eq!(record["input_files"], record["output_files"]);
        }
    }
    // Native replay consumes the records actually acquired over the enrolled
    // encrypted Session, after byte-for-byte comparison with the original WAL.
    let records = acquire::read(
        session,
        target,
        root,
        &out,
        &records,
        &wal,
        &original,
        &records.last().unwrap()["output_hash"],
    )
    .await;
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup.as_object_mut().unwrap().remove("guest_script");
    setup.as_object_mut().unwrap().remove("operation");
    let initial_setup = &all.first().unwrap()["state"]["runtime"]["initial_setup"];
    for (key, value) in initial_setup.as_object().unwrap() {
        setup[key] = value.clone();
    }
    setup["inputs"]["coglet"] = json!(target);
    setup["inputs"]["budgets"] = setup["manifest"]["budgets"].clone();
    setup["inputs"]["grants"] = json!([]);
    save(&out, "setup.json", &setup);
    let wasm = wasm.to_vec();
    let output = out.clone();
    tokio::task::spawn_blocking(move || {
        let engine = || NativeEngine::new(wasm.clone(),&setup["manifest"]["budgets"],8388608,65536).unwrap();
        let runtime = || Runtime::from_fixture(&setup).unwrap();
        let hashes: Vec<String> = records.iter().map(|r|r["output_hash"].as_str().unwrap().to_owned()).collect();
        assert_eq!(runtime().replay(&records,&mut engine()).unwrap(),hashes);
        let mut mutant = records.clone();
        mutant[2]["calls"][0]["argument"]["message"] = json!("0".repeat(96));
        mutant[2].as_object_mut().unwrap().remove("record_hash");
        mutant[2]["record_hash"] = json!(hash(&coglet_runtime::cbor(&mutant[2]).unwrap()));
        save(&output,"trap-call-mutant.json",&json!(mutant));
        let rejection = runtime().replay(&mutant,&mut engine());
        assert_eq!(rejection,Err("replay mismatch at step 2".into()));
        save(&output,"summary.json",&json!({"scope":"original-device-wal-native-replay",
            "arch":std::env::consts::ARCH,"wasm_sha256":hash(&wasm),"records":3,
            "committed":2,"trapped":1,"wal_frames":all.len(),"state_hashes":hashes,
            "trap_call_mutant_rejection":format!("{rejection:?}"),"no_duplicate_wal_sha256":hash(&original)}));
    }).await.unwrap();
}
