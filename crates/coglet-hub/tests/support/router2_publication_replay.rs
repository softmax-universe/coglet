//! Local native reexecution of the exact protected artifact already installed
//! through this receiving router. NOT a second publication, device scheduling,
//! a delegated trace export, or paired-architecture hosted qualification.
use super::*;
use coglet_runtime::{NativeEngine, Runtime, RuntimeService, Snapshot};

/// These are literal independently selected bit expectations, not a call into
/// the transform under test. Copy/sign operations preserve payload; Add quiets
/// and canonicalizes NaNs under R3. The same admitted guest traps at step two.
fn message(seed: u64) -> String {
    [
        seed,
        seed | (1 << 63),
        0x7ff8_0000_0000_0000,
        0xffc1_2345,
        0xffc1_2345,
        0x7fc0_0000,
    ]
    .iter()
    .map(|v| format!("{v:016x}"))
    .collect()
}

pub fn verify(export: &Path, files: &BTreeMap<String, String>, target: &str, wasm: &[u8]) {
    assert_eq!(files["bin/step.wasm"], hex::encode(wasm));
    let manifest: Value =
        serde_json::from_slice(&hex::decode(&files["manifest.json"]).unwrap()).unwrap();
    assert_eq!(manifest["id"], target);
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    // Retain only setup inputs; no scripted-engine fallback accompanies this
    // explicitly native execution.
    setup.as_object_mut().unwrap().remove("guest_script");
    setup.as_object_mut().unwrap().remove("operation");
    setup["manifest"] = manifest.clone();
    setup["inputs"]["coglet"] = json!(target);
    setup["inputs"]["budgets"] = manifest["budgets"].clone();
    setup["inputs"]["grants"] = json!([]);
    let payload = hex::encode(0xfff8_0000_0000_0042u64.to_le_bytes());
    setup["initial_files"] = json!({"/data/payload.bin":payload});
    for (name, bytes) in files {
        setup["initial_files"][format!("/code/{name}")] = json!(bytes);
    }
    let out = export.join("replay");
    std::fs::create_dir(&out).unwrap();
    std::fs::write(out.join("setup.json"), serde_json::to_vec(&setup).unwrap()).unwrap();
    // Fresh local service, never an accessor claiming to be the device WAL.
    let wal = out.join("local-runtime.wal");
    let engine =
        || NativeEngine::new(wasm.to_vec(), &manifest["budgets"], 16 * 1024 * 1024, 65536).unwrap();
    let seeds = [
        0xfff8_0000_0000_0042u64,
        0xfff8_0000_0000_0042,
        0x7ff8_0000_0000_0000,
    ];
    let mut hashes = Vec::new();
    let mut records = Vec::new();
    for (step, seed) in seeds.into_iter().enumerate() {
        let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
        assert_eq!(
            service.records(),
            records,
            "durable close/open retains complete journals"
        );
        let mut event = setup["inputs"]["events"][0].clone();
        event["seq"] = json!(step + 1);
        event["logical_time"] = json!(10 + step);
        service.enqueue(event).unwrap();
        let mut context = setup["inputs"].clone();
        context["logical_time"] = json!(10 + step);
        context["seed"] = json!(seed);
        let outcome = service.run_next(&context, &mut engine());
        // Persist actual native outcome before assertions, including failures.
        std::fs::write(
            out.join(format!("outcome-{step}.json")),
            serde_json::to_vec(&json!({"context":context,"outcome":outcome})).unwrap(),
        )
        .unwrap();
        let result = outcome.unwrap().unwrap();
        let journal = &result["journal"];
        std::fs::write(
            out.join(format!("journal-{step}.json")),
            serde_json::to_vec(journal).unwrap(),
        )
        .unwrap();
        assert_eq!(journal["step"], step);
        assert_eq!(journal["engine"], pins()["runtime_engine"]);
        assert!(journal["usage"]["compute"].as_u64().unwrap() > 0);
        assert_eq!(journal["calls"].as_array().unwrap().len(), 1);
        assert_eq!(journal["calls"][0]["op"], "log");
        assert_eq!(journal["calls"][0]["result"], 0);
        assert_eq!(journal["calls"][0]["argument"]["message"], message(seed));
        assert_eq!(journal["output_files"]["/data/payload.bin"], payload);
        assert_eq!(
            result["state_hash"],
            Snapshot::new(serde_json::from_value(journal["output_files"].clone()).unwrap())
                .unwrap()
                .tree_hash()
                .unwrap()
        );
        if step < 2 {
            assert_eq!(journal["status"], "committed");
            assert_ne!(journal["input_hash"], journal["output_hash"]);
            let log = String::from_utf8(
                hex::decode(
                    journal["output_files"]["/logs/events.jsonl"]
                        .as_str()
                        .unwrap(),
                )
                .unwrap(),
            )
            .unwrap();
            let lines: Vec<Value> = log
                .lines()
                .map(|s| serde_json::from_str(s).unwrap())
                .collect();
            assert_eq!(lines.len(), step + 1);
            assert_eq!(lines.last().unwrap()["message"], message(seed));
        } else {
            assert_eq!(journal["status"], "aborted");
            assert_eq!(journal["failure"]["kind"], "trap");
            assert_eq!(journal["input_hash"], journal["output_hash"]);
            assert_eq!(journal["input_files"], journal["output_files"]);
            assert_eq!(journal["logs"], json!([]));
        }
        assert_eq!(service.queued(), 0);
        hashes.push(result["state_hash"].as_str().unwrap().to_owned());
        records = service.records().to_vec();
    }
    assert_ne!(hashes[0], hashes[1]);
    assert_eq!(hashes[1], hashes[2]);
    let reopened = RuntimeService::open(&wal, &setup, 128).unwrap();
    assert_eq!(reopened.records(), records);
    assert_eq!(reopened.queued(), 0);
    drop(reopened);
    let replay = || Runtime::from_fixture(&setup).unwrap();
    assert_eq!(replay().replay(&records, &mut engine()).unwrap(), hashes);
    // Replay must compare the rolled-back trap observation too. Same state hash
    // alone cannot detect a different computation that was rolled back.
    let mut tampered = records.clone();
    tampered[2]["calls"][0]["argument"]["message"] = json!("0".repeat(96));
    tampered[2].as_object_mut().unwrap().remove("record_hash");
    tampered[2]["record_hash"] = json!(hash(&coglet_runtime::cbor(&tampered[2]).unwrap()));
    // Keep framing/checksum/schema valid: rejection must come from actual
    // native reexecution, not the earlier record-checksum guard.
    std::fs::write(
        out.join("trap-call-mutant.json"),
        serde_json::to_vec(&tampered).unwrap(),
    )
    .unwrap();
    let rejection = replay().replay(&tampered, &mut engine());
    assert_eq!(rejection, Err("replay mismatch at step 2".into()));
    std::fs::write(
        out.join("records.json"),
        serde_json::to_vec(&records).unwrap(),
    )
    .unwrap();
    std::fs::write(out.join("summary.json"), serde_json::to_vec(&json!({
        "scope":"local-native-reexecution-of-installed-publication", "arch":std::env::consts::ARCH,
        "wasm_sha256":hash(wasm),"records":3,"committed":2,"trapped":1,
        "state_hashes":hashes,"trap_call_mutant_rejection":format!("{rejection:?}")
    })).unwrap()).unwrap();
}
