//! Two dispatches from one native guest session and one retained AWS adapter.
use super::*;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn native_shadow_aws_pool_rotates_secret_in_one_session() {
    tokio::time::timeout(Duration::from_secs(600), exercise_rotation())
        .await
        .expect("native secret rotation exceeded explicit bound");
}

async fn exercise_rotation() {
    use coglet_llm::broker_secrets::{BrokerSecret, TokenBrokerStore};
    let mut shadow = Shadow::start(0xc4).await;
    let canaries = [
        format!("synthetic-rotation-first-{}", shadow.coglet),
        format!("synthetic-rotation-second-{}", shadow.coglet),
    ];
    let pool = Pool::with_canaries(Mode::Success, canaries.to_vec(), None);
    let exe = shadow.root.join("rotation-broker");
    // No complete canary is retained in the executable or configuration. A/B
    // remain split argv pieces, solely for this synthetic host-side fixture.
    std::fs::write(&exe, "#!/bin/sh\na=$1; b=$2; c=$3; d=$4; count=$5; shift 5\n[ \"$1 $2 $3\" = 'exec --scope user/coglet-pool-llm-token' ] || exit 8\nif [ -f \"$count\" ]; then left=$c; right=$d; else left=$a; right=$b; fi\nprintf . >> \"$count\"\nshift 6\nCOGLET_POOL_LLM_TOKEN=\"$left$right\" exec \"$@\"\n").unwrap();
    std::fs::set_permissions(&exe, std::fs::Permissions::from_mode(0o700)).unwrap();
    let count_path = shadow.root.join("rotation-count");
    let mut args = Vec::new();
    for canary in &canaries {
        let split = canary.len() / 2;
        args.push(canary[..split].into());
        args.push(canary[split..].into());
    }
    args.push(count_path.clone().into_os_string());
    let store = TokenBrokerStore::with_executable(
        BTreeMap::from([(
            "host/pool".into(),
            BrokerSecret::new("user/coglet-pool-llm-token", "COGLET_POOL_LLM_TOKEN"),
        )]),
        Duration::from_secs(2),
        exe.into_os_string(),
        args,
    )
    .unwrap();
    let authority = shadow.llm_authority();
    let mut provider = tokio::task::block_in_place(|| {
        let p = authority
            .pool(
                HttpConfig {
                    api: Api::OpenAi,
                    endpoint: pool.endpoint.clone(),
                    model: "fixture-pool".into(),
                    secret_name: "host/pool".into(),
                    max_output_tokens: 64,
                    max_prompt_bytes: 4096,
                    input_micro_per_token: 1,
                    output_micro_per_token: 2,
                    timeout: Duration::from_secs(5),
                    chat: Default::default(),
                },
                store,
                "subscription-pool-only".into(),
            )
            .unwrap();
        Blocking {
            ceiling: p.required_ceiling(),
            inner: Some(Box::new(p)),
        }
    });
    let gateway_path = shadow.root.join("gateway.db");
    let routes = BTreeMap::from([(
        "small".into(),
        Route {
            provider: "subscription-pool-only".into(),
            ceiling: provider.required_ceiling(),
        },
    )]);
    let mut gateway = Gateway::open(&gateway_path, routes.clone()).unwrap();
    gateway.set_budget(&shadow.coglet, 100_000).unwrap();
    let coglet = shadow.coglet.clone();
    let router = shadow.router.clone();
    let trace_id = shadow.config["targets"][&coglet]["native_schedule"]["trace_id"]
        .as_str()
        .unwrap()
        .to_owned();
    let mut bindings = Vec::new();
    let mut hashes = Vec::new();
    let mut final_step = 0;
    for n in 0..2u64 {
        let utterance = format!("{:032x}", 0xc400 + n);
        let mut payload = turn(
            DEVICE,
            DEVICE,
            &utterance,
            "[probe] synthetic rotation query",
        );
        payload["utterance"] = json!(utterance);
        payload["client_turn_id"] = json!(format!("rotation-turn-{n}"));
        let mut message = turn_message(&router, n * 1000 + 1, payload);
        message["event"]["correlation_id"] = json!(utterance);
        shadow.deliver(message).await;
        let step = shadow.step().await;
        let record = shadow.record(step).await;
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]));
        hashes.push(record["output_hash"].as_str().unwrap().to_owned());
        let target = StepTarget {
            coglet: &coglet,
            router: &router,
            target: DEVICE,
            trace: &trace_id,
            step,
            seq_floor: (n + 1) * 1000,
        };
        let mut link = authority.receiver(Link {
            shadow: &mut shadow,
            handle: tokio::runtime::Handle::current(),
            restart_before_confirmation: false,
        });
        let ids = gateway.bind_step(&target, &record, &mut link).unwrap();
        assert_eq!(ids.len(), 1);
        let report = gateway.pump(now_ms(), &mut link, &mut provider).unwrap();
        assert_eq!(report.confirmed, ids, "{report:?}");
        bindings.extend(ids);
        final_step = shadow.step().await;
        let record = shadow.record(final_step).await;
        assert_eq!(record["status"], "committed");
        assert_eq!(record["actions"], json!([]));
        assert_eq!(record["llm_requests"], json!([]));
        hashes.push(record["output_hash"].as_str().unwrap().to_owned());
        assert_eq!(pool.hits.load(Ordering::SeqCst), n as usize + 1);
        assert_eq!(
            std::fs::read(&count_path).unwrap(),
            vec![b'.'; n as usize + 1]
        );
        for canary in &canaries {
            let mut count = 0;
            scan(&shadow.root, canary, &mut count);
            assert!(count > 5);
            for raw in record["output_files"].as_object().unwrap().values() {
                inspect(
                    "rotation decoded native output",
                    &hex::decode(raw.as_str().unwrap()).unwrap(),
                    canary,
                );
            }
        }
    }
    assert_ne!(bindings[0], bindings[1]);
    let trace = replay::final_trace(&shadow, final_step).await;
    let records = trace["records"].as_array().unwrap();
    assert_eq!(records.len(), 4);
    for record in records {
        assert_eq!(record["actions"], json!([]));
        for (path, raw) in record["output_files"].as_object().unwrap() {
            let bytes = hex::decode(raw.as_str().unwrap()).unwrap();
            for canary in &canaries {
                inspect(path, &bytes, canary);
            }
            // This immutable product guest never logs. Explicitly assert that
            // fact rather than credit an invented positive native log control.
            assert!(
                !path.starts_with("/logs/"),
                "guest logging changed; add natural log coverage"
            );
        }
    }
    for (digest, raw) in trace["blobs"].as_object().unwrap() {
        for canary in &canaries {
            inspect(digest, &hex::decode(raw.as_str().unwrap()).unwrap(), canary);
        }
    }
    drop(gateway);
    shadow.restart().await;
    let mut gateway = Gateway::open(&gateway_path, routes).unwrap();
    let mut link = authority.receiver(Link {
        shadow: &mut shadow,
        handle: tokio::runtime::Handle::current(),
        restart_before_confirmation: false,
    });
    let report = gateway.pump(now_ms(), &mut link, &mut provider).unwrap();
    assert!(report.dispatched.is_empty());
    assert_eq!(std::fs::read(&count_path).unwrap(), b"..");
    assert_eq!(pool.hits.load(Ordering::SeqCst), 2);
    drop(gateway);
    drop(provider);
    drop(pool);
    shadow.child.kill_and_wait();
    for canary in &canaries {
        scan(&shadow.root, canary, &mut 0);
    }
    let setup = replay::initial_setup(&trace);
    let mut runtime = coglet_runtime::Runtime::from_fixture(&setup).unwrap();
    let mut engine = coglet_runtime::NativeEngine::new(
        fast_loop_wasm().to_vec(),
        &setup["manifest"]["budgets"],
        33_554_432,
        262_144,
    )
    .unwrap();
    assert_eq!(runtime.replay(records, &mut engine).unwrap(), hashes);
    eprintln!(
        "native rotation: same adapter/session, two AWS lookups, distinct A/B headers, four independently replayed steps, zero canary/actions; product guest emits no logs"
    );
}
