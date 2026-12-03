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

/// A real compiled-product reply is appended by the receiver but deliberately
/// left unread. A trusted-local archive/export owner then takes the stopped
/// daemon's exclusive WAL, seals it, reopens twice and explicitly starts a new
/// trace segment. The restarted daemon consumes the same reply, not a re-send.
/// This is native unread-boundary qualification, not installed gateway adoption.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_unread_reply_export_reopen_and_segment_consumption() {
    tokio::time::timeout(Duration::from_secs(600), async {
        use coglet_runtime::{DurableStore, RuntimeService};
        let fake = Fake::start(r#"{"text":"Synthetic unread answer","expression":"neutral"}"#);
        let mut shadow = Shadow::start(0x6a).await;
        let coglet = shadow.coglet.clone();
        let mut provider = provider(&fake);
        let gateway_path = shadow.root.join("gateway.db");
        let mut gateway = gateway(&gateway_path, &coglet, provider.required_ceiling());
        let transcript = turn_message(
            &shadow.router, 1,
            turn(DEVICE, DEVICE, UTTERANCE, "[probe] synthetic unread reply"),
        );
        shadow.deliver(transcript).await;
        let request_step = shadow.step().await;
        assert_eq!(shadow.record(request_step).await["actions"], json!([]));
        let deliveries = shadow.drive_outbox_mode(request_step, &mut gateway, &mut provider, false).await;
        assert_eq!(deliveries.len(), 1);
        let request_id = deliveries[0].message["event"]["payload"]["request_id"].as_str().unwrap().to_owned();
        let confirmed_line = gateway.replay_inbox(&coglet, &request_id).unwrap();
        let unread_inbox = shadow.read("/data/inbox.jsonl").await.unwrap();
        assert!(unread_inbox.as_bytes().ends_with(&confirmed_line));
        assert_eq!(fake.hits(), 1);
        assert!(shadow.read(&format!("@step/{}", request_step + 1)).await.is_none());
        shadow.child.kill_and_wait();
        let wal = shadow.root.join("wal").join(coglet_runtime::digest(coglet.as_bytes())).join("state.wal");
        let store = DurableStore::open(&wal).unwrap();
        let durable = store.state().unwrap();
        let setup = durable["runtime"]["initial_setup"].clone();
        let cutoff = durable["runtime"]["time"].as_u64().unwrap();
        drop(store);
        let predecessor = shadow.config["targets"][&coglet]["native_schedule"]["trace_id"].clone();
        let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
        // The Link inserts one unrelated message before the real llm.reply.
        assert_eq!(service.queued(), 2, "both unread receiver appends own wakes");
        let before_records = service.records().to_vec();
        let trace = service.export_trace(&predecessor, cutoff).unwrap();
        assert!(!trace["trailing_boundary"].is_null(), "actual unread append is sealed");
        assert_eq!(service.queued(), 2, "export must not duplicate native unread wakes");
        Runtime::import_trace(&trace).unwrap();
        let sealed_records = service.records().to_vec();
        assert_eq!(sealed_records.len(), before_records.len() + 1, "one trailing seal, no new guest step");
        drop(service);
        for _ in 0..2 {
            let mut reopened = RuntimeService::open(&wal, &setup, 128).unwrap();
            assert_eq!(reopened.queued(), 2);
            assert_eq!(reopened.records(), sealed_records);
            assert_eq!(reopened.export_trace(&predecessor, cutoff).unwrap(), trace);
        }
        let successor = json!("33".repeat(16));
        let mut service = RuntimeService::open(&wal, &setup, 128).unwrap();
        service.start_segment(&successor).unwrap(); // explicit local administrator transition
        assert_eq!(service.queued(), 2);
        drop(service);
        shadow.config["targets"][&coglet]["native_schedule"]["trace_id"] = successor.clone();
        drop(gateway);
        shadow.restart().await;
        assert_eq!(shadow.read("/data/inbox.jsonl").await.unwrap(), unread_inbox);
        let mut gateway = super::gateway(&gateway_path, &coglet, provider.required_ceiling());
        assert_eq!(gateway.replay_inbox(&coglet, &request_id).unwrap(), confirmed_line);
        assert!(!gateway.dispatch_next(|_| panic!("unread reply must not resend provider I/O")).unwrap());
        let reply_step = shadow.step().await;
        // @step/N is trace-local and may select the predecessor's same-number
        // record after a segment cut. Bind the native publisher's archive to the
        // new trace identity instead of treating that ambiguous read as new work.
        let consumed = final_trace(&shadow, reply_step).await;
        assert_eq!(consumed["trace_id"], successor);
        let record = consumed["records"].as_array().unwrap().last().unwrap();
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]));
        assert_eq!(record["llm_requests"], json!([]));
        assert_eq!(shadow.shadow_state().await["plan"]["text"], "Synthetic unread answer");
        assert_eq!(fake.hits(), 1, "restart/export/segment cannot call provider again");
        shadow.child.kill_and_wait();
        drop(gateway);
        drop(provider);
        drop(fake);
        for archive in [&trace, &consumed] {
            let setup = initial_setup(archive);
            let mut runtime = Runtime::from_fixture(&setup).unwrap();
            let mut engine = NativeEngine::new(fast_loop_wasm().to_vec(), &setup["manifest"]["budgets"], 33_554_432, 262_144).unwrap();
            let mut records = archive["records"].as_array().unwrap().clone();
            assert_eq!(records.len(), 1, "one independent compiled handle per segment");
            // replay() validates on a private candidate and does not advance its
            // caller. Supply the trailing boundary in the SAME replay invocation.
            if !archive["trailing_boundary"].is_null() {
                records.push(archive["trailing_boundary"].clone());
            }
            let hashes = runtime.replay(&records, &mut engine).unwrap();
            assert_eq!(hashes.len(), records.len());
            assert_eq!(hashes.last().unwrap(), archive["final_hash"].as_str().unwrap());
        }
        eprintln!("native unread reply: 2 wakes before/after export and two WAL reopens; same exact inbox; explicit segment; 2 independently replayed native handles; 1 HTTP; 0 actions");
    }).await.expect("native unread boundary proof exceeded its explicit bound");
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
