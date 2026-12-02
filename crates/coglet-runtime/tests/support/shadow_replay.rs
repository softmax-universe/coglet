//! M1b.2 synthetic compiled-guest replay, not production memory/pool qualification.
use super::*;
use coglet_runtime::{NativeEngine, Runtime, Snapshot};

pub(super) fn initial_setup(trace: &Value) -> Value {
    let manifest_bytes = hex::decode(
        trace["blobs"][trace["manifest_hash"].as_str().unwrap()]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let manifest: Value = coglet_types::decode("manifest", &manifest_bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    let mut setup = json!({"manifest":manifest});
    for field in [
        "initial_files",
        "initial_effect_ids",
        "initial_actions",
        "initial_inbox_wakes",
        "initial_timers",
        "initial_llm_requests",
    ] {
        setup[field] = trace[field].clone();
    }
    setup
}

pub(super) async fn final_trace(shadow: &Shadow, step: u64) -> Value {
    let deadline = tokio::time::Instant::now() + Duration::from_secs(120);
    loop {
        // The writer publishes by atomic rename. Use the latest complete receipt,
        // then bind it to the expected final step rather than trusting mtime alone.
        let latest = receipts(&shadow.traces)
            .into_iter()
            .max_by_key(|path| std::fs::metadata(path).unwrap().modified().unwrap());
        if let Some(path) = latest {
            let trace: Value = serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
            if trace["records"].as_array().unwrap().last().unwrap()["step"] == step {
                Runtime::import_trace(&trace).unwrap();
                return trace;
            }
        }
        assert!(
            tokio::time::Instant::now() < deadline,
            "final trace not published"
        );
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn ten_shadow_turns_replay_identical_fs_hashes() {
    tokio::time::timeout(Duration::from_secs(1800), async {
        let fake = Fake::start(r#"{"text":"Synthetic shadow answer","expression":"neutral"}"#);
        let mut shadow = Shadow::start(0x66).await;
        let coglet = shadow.coglet.clone();
        let mut provider = provider(&fake);
        let mut gateway = gateway(&shadow.root.join("gateway.db"), &coglet, provider.required_ceiling());
        let mut step_hashes = Vec::new();
        let mut final_step = 0;
        for n in 0..10u64 {
            let utterance = format!("{:032x}", 0xa000 + n);
            let mut payload = turn(DEVICE, DEVICE, &utterance, "[probe] synthetic garden gate query");
            payload["utterance"] = json!(utterance);
            payload["client_turn_id"] = json!(format!("probe-turn-{n}"));
            let mut message = turn_message(&shadow.router, n * 1000 + 1, payload);
            message["event"]["correlation_id"] = json!(utterance);
            shadow.deliver(message).await;
            let request_step = shadow.step().await;
            let record = shadow.record(request_step).await;
            assert_eq!(record["status"], "committed");
            assert_eq!(record["actions"], json!([]), "no chat/device actuation");
            assert_eq!(record["llm_requests"].as_array().unwrap().len(), 1);
            step_hashes.push(record["output_hash"].as_str().unwrap().to_owned());
            let made = shadow.drive_outbox_mode(request_step, &mut gateway, &mut provider, false).await;
            assert_eq!(made.len(), 1);
            final_step = shadow.step().await;
            let record = shadow.record(final_step).await;
            assert_eq!(record["status"], "committed");
            assert_eq!(record["actions"], json!([]));
            assert_eq!(record["llm_requests"], json!([]));
            step_hashes.push(record["output_hash"].as_str().unwrap().to_owned());
            assert_eq!(shadow.shadow_state().await["plan"]["text"], "Synthetic shadow answer");
        }
        assert_eq!(fake.hits(), 10, "ten actual TCP dispatches");
        assert_eq!(shadow.shadow_state().await["stats"]["plan_requests"], 10);
        let trace = final_trace(&shadow, final_step).await;
        let records = trace["records"].as_array().unwrap();
        assert_eq!(records.len(), 20, "two real compiled handles per turn");
        // Disable all provider and delivery capability before independent replay.
        drop(gateway);
        drop(provider);
        drop(fake);
        shadow.child.kill_and_wait();
        let setup = initial_setup(&trace);
        let mut runtime = Runtime::from_fixture(&setup).unwrap();
        let mut engine = NativeEngine::new(
            fast_loop_wasm().to_vec(), &setup["manifest"]["budgets"], 33_554_432, 262_144,
        ).unwrap();
        let replayed = runtime.replay(records, &mut engine).unwrap();
        assert_eq!(replayed, step_hashes);
        assert_eq!(replayed.len(), 20);
        for (record, hash) in records.iter().zip(&replayed) {
            let files = serde_json::from_value(record["output_files"].clone()).unwrap();
            assert_eq!(&Snapshot::new(files).unwrap().tree_hash().unwrap(), hash);
        }
        assert_eq!(replayed.last().unwrap(), trace["final_hash"].as_str().unwrap());
        eprintln!("native shadow replay: 10 turns, 20 guest steps, 20 coglet-fs hashes, no provider available");
    }).await.expect("ten native turns/replay exceeded explicit test bound");
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn shadow_duplicate_turn_after_restart_does_not_redispatch() {
    tokio::time::timeout(Duration::from_secs(600), async {
        let fake = Fake::start(r#"{"text":"Synthetic original answer","expression":"neutral"}"#);
        let mut shadow = Shadow::start(0x67).await;
        let coglet = shadow.coglet.clone();
        let mut provider = provider(&fake);
        let gateway_path = shadow.root.join("gateway.db");
        let mut gateway = gateway(&gateway_path, &coglet, provider.required_ceiling());
        let message = turn_message(
            &shadow.router,
            1,
            turn(DEVICE, DEVICE, UTTERANCE, "[probe] synthetic query"),
        );
        shadow.deliver(message.clone()).await;
        let first = shadow.step().await;
        shadow
            .drive_outbox_mode(first, &mut gateway, &mut provider, false)
            .await;
        let last = shadow.step().await;
        let _trace = final_trace(&shadow, last).await;
        let before = shadow.shadow_state().await;
        drop(gateway);
        shadow.restart().await;
        let mut gateway = super::gateway(&gateway_path, &coglet, provider.required_ceiling());
        // A new envelope with the same client turn-ID also exercises product
        // deduplication, not only receiver message-ID deduplication.
        let mut duplicate = message;
        duplicate["id"] = json!(format!("{:032x}", 0xb001));
        duplicate["event"]["seq"] = json!(2001);
        shadow.deliver(duplicate).await;
        let step = shadow.step().await;
        let record = shadow.record(step).await;
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]));
        assert_eq!(record["llm_requests"], json!([]));
        let after = shadow.shadow_state().await;
        assert_eq!(after["plan"], before["plan"]);
        assert_eq!(
            after["stats"]["plan_requests"],
            before["stats"]["plan_requests"]
        );
        assert!(
            !gateway
                .dispatch_next(|_| panic!("duplicate must never redispatch"))
                .unwrap()
        );
        assert_eq!(fake.hits(), 1);
    })
    .await
    .expect("duplicate/restart test exceeded explicit bound");
}
