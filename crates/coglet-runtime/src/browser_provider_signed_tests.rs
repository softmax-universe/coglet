//! Signed installed two-owner join, compiled Face/browser guests, original TLS
//! ingress and final ciphertext writer. Assignment/report ingress and browser
//! responses are trusted-local adapter fixtures, NOT WorkRouter/remote transport.
//! This does NOT qualify RuntimeHost or native browser enrollment.
use super::*;
use crate::execution::browser_provider_native::fixture::pair_with_ingress_wait;
use std::task::{Context, Poll, Waker};
#[path = "browser_provider_host_tests.rs"]
mod installed_host;
#[path = "browser_original_control_tests.rs"]
mod original_control;

const FACE_OPS: &[&str] = &[
    "intent.request",
    "intent.cancel",
    "speech.work_result",
    "speech.speak_chunk",
];

#[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_device_original_tls_final_writer_success() {
    run("success", 141).await;
}
#[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_browser_shared_epoch_authorized_start() {
    run("common-epoch", 154).await;
}
#[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_device_original_tls_pending_then_delegation_revoke() {
    run("revoke", 142).await;
}
#[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn signed_device_original_tls_pending_then_kill() {
    run("kill", 143).await;
}

macro_rules! signed_pending_control {
    ($name:ident, $mode:literal, $seed:literal) => {
        #[ignore = "requires qualified Face/browser Wasm and COGLET_SIGNED_TEST_VALIDATOR"]
        #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
        async fn $name() {
            run($mode, $seed).await;
        }
    };
}
signed_pending_control!(
    signed_device_original_tls_pending_then_owner_stop,
    "owner-stop",
    144
);
signed_pending_control!(
    signed_device_original_tls_pending_then_executor_stop,
    "executor-stop",
    145
);
signed_pending_control!(
    signed_device_original_tls_pending_then_execution_revoke,
    "execution-revoke",
    146
);
signed_pending_control!(
    signed_device_original_tls_pending_then_disclosure_revoke,
    "disclosure-revoke",
    147
);
signed_pending_control!(
    signed_device_original_tls_pending_then_speech_disconnect,
    "speech-disconnect",
    148
);
signed_pending_control!(
    signed_device_original_tls_pending_then_browser_disconnect,
    "browser-disconnect",
    149
);
signed_pending_control!(
    signed_device_original_tls_pending_then_expiry,
    "expiry",
    150
);
signed_pending_control!(
    signed_device_original_tls_pending_then_binding_replacement,
    "binding",
    151
);

signed_pending_control!(signed_device_original_tls_pending_then_barge, "barge", 152);
signed_pending_control!(
    signed_device_original_tls_pending_then_capture_reset,
    "capture-reset",
    153
);

async fn run(mode: &str, seed: u8) {
    let mut env = Env::new(seed, Options::default()).await.unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&env.root, std::fs::Permissions::from_mode(0o700)).unwrap();
    let owner = env.coglet.clone();
    let executor_key = key(seed, 6);
    let executor = format!("coglet:{}", executor_key.public());
    let source = format!("surface:{}", key(seed, 5).public());
    let speech_source = format!("surface:{}", key(seed, 4).public());
    let adapter_source = format!("surface:{}", key(seed, 7).public());
    let browser_code = std::fs::read(
        std::env::var_os("COGLET_BROWSER_WORK_WASM").expect("compiled browser guest"),
    )
    .unwrap();
    let face_code =
        std::fs::read(std::env::var_os("COGLET_FACE_WASM").expect("compiled Face guest")).unwrap();
    let pin = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: executor.clone(),
        wasm_sha256: digest(&browser_code),
        browser_adapter: adapter_source.clone(),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    env.retire_handler().await;
    let mut target = env.config.targets[&owner].clone();
    target.trusted_extension_catalog = Some(serde_json::from_value(json!({"json":INTENT,"sha256":INTENT_PIN,"additional":[{"json":BROWSER,"sha256":BROWSER_PIN}]})).unwrap());
    env.config.targets.insert(owner.clone(), target.clone());
    env.config.targets.insert(executor.clone(), target);
    env.config.catalog = json!([{"events":["intent.assign","intent.report","browser.stopped","speech.work_intent","speech.start","speech.end","speech.barge_in"],"reads":[],"actions":["browser.open","browser.keep","intent.complete","intent.request","intent.cancel","speech.work_result","speech.speak_chunk"],"exclusive":["audio.mic","audio.speaker"]}]);
    let operations = json!([
        "intent.assign",
        "intent.complete",
        "browser.open",
        "browser.keep",
        "browser.stopped",
        "intent.request",
        "intent.cancel",
        "intent.report",
        "speech.work_intent",
        "speech.start",
        "speech.end",
        "speech.barge_in",
        "speech.work_result",
        "speech.speak_chunk"
    ]);
    let mut adapters = Vec::new();
    for (i, target) in [&owner, &executor].into_iter().enumerate() {
        let binding_path = env.root.join(format!("binding-{i}.json"));
        std::fs::write(&binding_path, serde_json::to_vec(&json!({"surface":if i==0 {&speech_source} else {&adapter_source},"permitted_coglets":[target]})).unwrap()).unwrap();
        adapters.push(crate::AdapterConfig { socket:env.root.join(format!("adapter-{i}.sock")), binding:binding_path, uid:unsafe {libc::getuid()}, coglet:target.clone(), grants:Some(json!({"coglet":target,"operations":operations,"resources":["audio.mic","audio.speaker"]})) });
    }
    let authority_path = env.root.join("authority.sqlite");
    {
        let authority = Authority::open(&authority_path).unwrap();
        authority
            .accept_delegation(
                env.hub.id(),
                env.endpoint.id(),
                &executor,
                &Env::delegation_for(
                    &executor_key,
                    &executor,
                    env.hub.id().to_string(),
                    env.endpoint.id().to_string(),
                    DELEGATION_GEN,
                    DELEGATION_EXPIRES,
                    &METHODS,
                ),
                || Some(T0),
            )
            .unwrap();
    }
    let handler = if mode.starts_with("control-") {
        // This selected peer is embedded, not a filesystem socket listener.
        // Its actual SurfaceSession is consumed by the native capability below.
        DeviceHandler::embedded_browser_peer_fixture(
            env.config.clone(),
            Authority::open(&authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            adapters,
            None,
        )
    } else if mode == "common-epoch" {
        DeviceHandler::new_with_browser_work_adapters(
            env.config.clone(),
            Authority::open(&authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            adapters,
            pin.clone(),
        )
    } else {
        DeviceHandler::new_with_adapters(
            env.config.clone(),
            Authority::open(&authority_path).unwrap(),
            validator_path(),
            clock_fn(&env.clock, &env.reads, &env.trap),
            adapters,
        )
    }
    .unwrap();
    env.serve = tokio::spawn(serve(env.device_session.clone(), handler.clone()));
    env.handler = Some(handler.clone());
    let budgets = json!({"compute":1_000_000_000,"compute_mode":native_compute_mode(),"memory_pages":1024,"wall_time_us":20_000_000,"max_events":16,"host_bytes":64_000_000});
    let face_manifest = json!({"version":"1.0","id":owner,"subscriptions":["speech.work_intent","intent.report","speech.start","speech.end","speech.barge_in"],"required_capabilities":FACE_OPS,"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":budgets});
    let face_config = serde_json::to_vec(&json!({"catalog_sha256":INTENT_PIN,"speech_source":speech_source,"router_source":source,"executor":executor,"timeout_us":29_999_890,"browser":pin})).unwrap();
    let identity = serde_json::to_vec(&json!({"coglet":owner})).unwrap();
    let patch = env.bundle_code(
        1,
        None,
        &[
            ("face/work.json", &face_config),
            ("face/identity.json", &identity),
        ],
        &face_code,
        &face_manifest,
    );
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    assert_eq!(
        env.install(&patch.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    env.coglet = executor.clone();
    env.coglet_key = executor_key;
    let browser_manifest = json!({"version":"1.0","id":executor,"subscriptions":["intent.assign","browser.stopped"],"required_capabilities":["browser.open","browser.keep","intent.complete"],"exclusive_outputs":[],"budgets":budgets});
    let config=serde_json::to_vec(&json!({"binding":pin,"router_source":source,"owner":owner,"origins":["https://example.com"]})).unwrap();
    let patch = env.bundle_code(
        1,
        None,
        &[("browser-work/config.json", &config)],
        &browser_code,
        &browser_manifest,
    );
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    assert_eq!(
        env.install(&patch.initial, &env.delegation()).await["result"]["state"],
        "applied"
    );
    let registration = handler
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
    let origin = handler.share_service(&owner).unwrap();
    let consumer = handler.share_service(&executor).unwrap();
    if mode.starts_with("control-terminal") {
        // Completion crosses runtimes: establish the actual shared epoch before
        // either SurfaceSession can independently anchor the consumer.
        env.coglet = owner.clone();
        let req = env.request("hub.start", json!({}));
        assert_eq!(env.call(req).await["result"]["state"], "applied");
        origin.lock().unwrap().supervised_now().unwrap();
        handler
            .select_browser_clock_origin(&owner, &pin)
            .await
            .unwrap();
        env.coglet = executor.clone();
        let req = env.request("hub.start", json!({}));
        assert_eq!(env.call(req).await["result"]["state"], "applied");
        handler
            .verify_browser_clock_origin(&owner, &pin)
            .await
            .unwrap();
    }
    if mode == "common-epoch" {
        assert!(
            consumer.lock().unwrap().state.clock_anchor.is_none(),
            "explicit consumer listener must not independently anchor at install"
        );
        assert!(
            !env.root.join("adapter-1.sock").exists(),
            "consumer listener stays absent before selected authorized start"
        );
        // Select before SurfaceSession::with_service establishes an independent
        // target anchor. Both starts still traverse the ordinary signed gate.
        env.coglet = owner.clone();
        let req = env.request("hub.start", json!({}));
        let reply = env.call(req).await;
        assert_eq!(reply["result"]["state"], "applied", "{reply}");
        origin.lock().unwrap().supervised_now().unwrap();
        let before = serde_json::to_value(&consumer.lock().unwrap().state).unwrap();
        handler
            .select_browser_clock_origin(&owner, &pin)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&consumer.lock().unwrap().state).unwrap(),
            before,
            "selection is metadata, not start or WAL initialization"
        );
        assert!(
            handler
                .verify_browser_clock_origin(&owner, &pin)
                .await
                .is_err(),
            "a selection is not established runtime continuity"
        );
        env.coglet = executor.clone();
        let mut denied = env.request("hub.start", json!({}));
        denied["context"]["actor"] = json!(format!("surface:{}", key(seed, 8).public()));
        assert_eq!(env.call(denied).await["error"]["code"], "permission_denied");
        assert!(
            consumer.lock().unwrap().state.clock_anchor.is_none(),
            "selection must not let an ungranted operator initialize the WAL epoch"
        );
        let req = env.request("hub.start", json!({}));
        let reply = env.call(req).await;
        assert_eq!(reply["result"]["state"], "applied", "{reply}");
        handler
            .verify_browser_clock_origin(&owner, &pin)
            .await
            .unwrap();
        handler
            .select_browser_clock_origin(&owner, &pin)
            .await
            .unwrap();
        assert_eq!(
            serde_json::to_value(&origin.lock().unwrap().state.clock_anchor).unwrap(),
            serde_json::to_value(&consumer.lock().unwrap().state.clock_anchor).unwrap()
        );
        let mut replacement = pin.clone();
        replacement.generation += 1;
        assert!(
            handler
                .select_browser_clock_origin(&owner, &replacement)
                .await
                .is_err()
        );
        assert!(
            !env.root.join("adapter-1.sock").exists(),
            "no hidden browser pump"
        );
        // Actual signed installed attachment, with a LOCAL socket-pair peer.
        // This is NOT native code-signing, browser enrollment or a typed actuator.
        let (stream, mut peer) = std::os::unix::net::UnixStream::pair().unwrap();
        let mut attached = handler
            .attach_browser_work_stream(&owner, &pin, stream, Duration::from_secs(30))
            .await
            .unwrap();
        assert_eq!(attached.session().surface(), adapter_source);
        assert_eq!(attached.session().grant_epoch(), 0);
        use std::io::{Read, Write};
        let hello = crate::cbor(&json!({"type":"hello","body":{
            "surface":adapter_source,"offer":{"versions":["0.1"]},"clock":100,
            "correlation_id":"a".repeat(32)}}))
        .unwrap();
        peer.write_all(&(hello.len() as u32).to_be_bytes()).unwrap();
        peer.write_all(&hello).unwrap();
        assert!(attached.poll_receive().unwrap().is_ready());
        assert!(attached.poll_control().unwrap().is_ready());
        let mut header = [0; 4];
        peer.set_read_timeout(Some(Duration::from_secs(1))).unwrap();
        peer.read_exact(&mut header).unwrap();
        let mut reply = vec![0; u32::from_be_bytes(header) as usize];
        peer.read_exact(&mut reply).unwrap();
        let reply: Value = coglet_types::decode_profile(&reply)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(reply["type"], "hello_reply");
        // Mere hello/attachment is not a browser operation grant or consent.
        assert_eq!(attached.session().grant_epoch(), 0);
        let (duplicate, _) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(
            handler
                .attach_browser_work_stream(&owner, &pin, duplicate, Duration::from_secs(30))
                .await
                .is_err()
        );
        attached.close();
        assert!(attached.poll_receive().is_err());
        let (replacement, _) = std::os::unix::net::UnixStream::pair().unwrap();
        assert!(
            handler
                .attach_browser_work_stream(&owner, &pin, replacement, Duration::from_secs(30))
                .await
                .is_err()
        );
        // This case proves signed install/native initialization/start/attachment
        // ordering only. The legacy TLS cases below use fixture adapter clocks;
        // do not reinterpret those as real shared-epoch Store/browser execution.
        return;
    }
    handler
        .provision_private_owner(
            &owner,
            &speech_source,
            vec![
                "speech.barge_in".into(),
                "speech.end".into(),
                "speech.start".into(),
                "speech.work_intent".into(),
            ],
            std::collections::BTreeSet::new(),
        )
        .await
        .unwrap();
    let speech_ir=json!({"entries":{"speech.work":[],"speech.control":["audio.mic","audio.speaker"]},"operations":{
        "speech.work_intent":{"entry":"speech.work","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent"},
        "speech.start":{"entry":"speech.control","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"},
        "speech.end":{"entry":"speech.control","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-end"},
        "speech.barge_in":{"entry":"speech.control","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-barge-in"},
        "speech.work_result":{"entry":"speech.work","direction":"action","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"},
        "speech.speak_chunk":{"entry":"speech.control","direction":"action","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"}}}).to_string();
    let speech = if mode == "control-swift" || mode.starts_with("control-terminal") {
        SurfaceSession::with_service(
            SurfaceBinding::new(speech_source.clone(), vec![owner.clone()]).unwrap(),
            origin.clone(),
        )
        .unwrap()
    } else {
        session_with_grants(
            origin.clone(),
            &speech_source,
            &owner,
            &speech_ir,
            &[
                "speech.work_intent",
                "speech.start",
                "speech.end",
                "speech.barge_in",
                "speech.work_result",
                "speech.speak_chunk",
            ],
            &[
                "speech.work_intent",
                "speech.start",
                "speech.end",
                "speech.barge_in",
                "speech.work_result",
                "speech.speak_chunk",
            ],
        )
    };
    let mut origin_router = session_with_grants(
        origin.clone(),
        &source,
        &owner,
        INTENT,
        &["intent.report", "intent.request", "intent.cancel"],
        &["intent.report", "intent.request", "intent.cancel"],
    );
    let mut router = session_with_grants(
        consumer.clone(),
        &source,
        &executor,
        INTENT,
        &["intent.assign", "intent.complete"],
        &["intent.assign", "intent.complete"],
    );
    let mut browser = session_with_grants(
        consumer.clone(),
        &adapter_source,
        &executor,
        BROWSER,
        &["browser.open", "browser.keep", "browser.stopped"],
        &["browser.open", "browser.keep", "browser.stopped"],
    );
    let (mut connection, peer) = pair_with_ingress_wait("openai", Duration::from_secs(60));
    // These existing TLS controls retain their explicit independent fixture clocks.
    {
        let mut s = origin.lock().unwrap();
        s.managed_start().unwrap();
        s.supervised_now().unwrap();
    }
    if mode.starts_with("control-") {
        original_control::run_control(
            mode,
            handler.clone(),
            &owner,
            connection,
            peer,
            origin.clone(),
            speech,
            &mut |control, call| {
                installed_host::complete_control(
                    mode,
                    control,
                    call,
                    &origin,
                    &consumer,
                    &mut origin_router,
                    &mut router,
                    &mut browser,
                    &registration,
                    &face_code,
                    &face_manifest,
                    &browser_code,
                    &browser_manifest,
                )
            },
        );
        return;
    }
    let mut heartbeat = SpeechHeartbeat::new(origin.clone(), speech);
    let speech = heartbeat.session.clone();
    {
        let mut s = consumer.lock().unwrap();
        s.managed_start().unwrap();
        s.supervised_now().unwrap();
    }
    assert_ne!(
        serde_json::to_value(&origin.lock().unwrap().state.clock_anchor).unwrap(),
        serde_json::to_value(&consumer.lock().unwrap().state.clock_anchor).unwrap()
    );
    assert!(
        handler
            .select_browser_clock_origin(&owner, &pin)
            .await
            .is_err(),
        "already-independent epochs must stay unavailable, never rebase"
    );
    assert!(
        handler
            .verify_browser_clock_origin(&owner, &pin)
            .await
            .is_err()
    );
    let playback = if mode == "barge" {
        let guard = speech.lock().unwrap();
        let mut s = origin.lock().unwrap();
        for (kind, seq, time, payload) in [
            (
                "speech.start",
                1,
                103,
                json!({"utterance":"a".repeat(32),"position_ms":0}),
            ),
            (
                "speech.end",
                2,
                104,
                json!({"utterance":"a".repeat(32),"revision":1,"text":"Portable playback fixture.","position_ms":1}),
            ),
        ] {
            let e = json!({"source":guard.surface(),"kind":kind,"seq":seq,"logical_time":time,"correlation_id":"a".repeat(32),"payload":payload});
            let now = s.supervised_clock_mapping().unwrap().0;
            s.record_surface_event(&guard, &e, now).unwrap();
        }
        let spoken = action(
            &step_granted(&mut s, &face_code, &face_manifest, 105, FACE_OPS),
            "speech.speak_chunk",
        );
        let now = s.supervised_clock_mapping().unwrap().0;
        s.prepare_dispatch(&guard, spoken["id"].as_str().unwrap(), now)
            .unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        s.record_surface_accept(
            &guard,
            &json!({"id":spoken["id"],"correlation_id":spoken["correlation_id"],"accepted":true}),
            now,
        )
        .unwrap();
        let e = json!({"source":guard.surface(),"kind":"speech.start","seq":3,"logical_time":108,"correlation_id":"b".repeat(32),"payload":{"utterance":"b".repeat(32),"position_ms":2}});
        let now = s.supervised_clock_mapping().unwrap().0;
        s.record_surface_event(&guard, &e, now).unwrap();
        Some(spoken)
    } else {
        None
    };
    if mode.starts_with("host-") {
        installed_host::run_host(
            mode,
            handler.clone(),
            &owner,
            connection,
            peer,
            origin.clone(),
            consumer.clone(),
            &speech,
            &origin_router,
            &router,
            &browser,
            &registration,
            &face_code,
            &face_manifest,
            &browser_code,
            &browser_manifest,
        )
        .await;
        heartbeat.pause();
        return;
    }
    let call = connection
        .take_original_call("fixture-original-call")
        .unwrap();
    let local_call = call.call().to_owned();
    let receipt = {
        let speech = speech.lock().unwrap();
        let mut s = origin.lock().unwrap();
        let now = s.supervised_clock_mapping().unwrap().0;
        s.admit_native_browser_provider_call(
            &speech,
            call,
            &"2".repeat(32),
            1,
            if mode == "barge" { 4 } else { 1 },
            if mode == "barge" { 109 } else { 105 },
            &"d".repeat(32),
            now,
        )
        .unwrap()
    };
    assert_eq!(receipt.call(), local_call);
    let request_action = {
        let mut s = origin.lock().unwrap();
        let request = action(
            &step_granted(&mut s, &face_code, &face_manifest, 110, FACE_OPS),
            "intent.request",
        );
        s.prepare_dispatch(&origin_router, request["id"].as_str().unwrap(), 111)
            .unwrap();
        request
    };
    let request = &request_action["args"];
    assert_eq!(request["call"], local_call);
    let id = request["request"].as_str().unwrap();
    let proof = origin
        .lock()
        .unwrap()
        .bind_native_browser_provider_request(receipt, id)
        .unwrap();
    if mode != "success" {
        connection.test_limit_write(1);
    }
    let mut writer = connection.bind_original_call(proof).unwrap();
    let report = {
        let mut s = consumer.lock().unwrap();
        s.install_browser_work_boundary(&registration).unwrap();
        let event = json!({"source":source,"kind":"intent.assign","seq":1,"logical_time":120,"payload":request,"correlation_id":request_action["correlation_id"]});
        s.provision_browser_private_execution(&registration, &router, &browser, &event, 120)
            .unwrap();
        s.admit_browser_work(&registration, &router, &browser, &event, 120)
            .unwrap();
        let opened = action(
            &step(&mut s, &browser_code, &browser_manifest, 130),
            "browser.open",
        );
        local_dispatch(&mut s, &registration, &router, &browser, id, &opened, 140);
        receipt_outcome(
            &mut s,
            &browser,
            &opened,
            1,
            json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/redirect?q=CANARY","title":"PRIVATE_CANARY","nodes":[],"truncated":false}),
            150,
        );
        let kept = action(
            &step(&mut s, &browser_code, &browser_manifest, 160),
            "browser.keep",
        );
        local_dispatch(&mut s, &registration, &router, &browser, id, &kept, 170);
        receipt_outcome(&mut s, &browser, &kept, 2, json!({}), 180);
        let complete = action(
            &step(&mut s, &browser_code, &browser_manifest, 190),
            "intent.complete",
        );
        let joined = s.browser_joined_evidence(&registration, id, 200).unwrap();
        assert!(!serde_json::to_string(&joined).unwrap().contains("CANARY"));
        local_dispatch(&mut s, &registration, &router, &browser, id, &complete, 200);
        complete["args"].clone()
    };
    let mut attempt = {
        let speech_guard = speech.lock().unwrap();
        let mut s = origin.lock().unwrap();
        let event = json!({"source":origin_router.surface(),"kind":"intent.report","seq":1,"logical_time":207,"correlation_id":request_action["correlation_id"],"payload":report});
        s.admit_browser_report(&origin_router, &event, 207).unwrap();
        let result = action(
            &step_granted(&mut s, &face_code, &face_manifest, 210, FACE_OPS),
            "speech.work_result",
        );
        assert_eq!(result["args"]["status"], "succeeded");
        assert_eq!(result["args"]["call"], local_call);
        assert!(!result.to_string().contains("CANARY"));
        let now = s.supervised_clock_mapping().unwrap().0;
        s.provision_browser_provider_disclosure(id, writer.destination(), now)
            .unwrap();
        s.prepare_browser_provider_result(
            &speech_guard,
            id,
            result["id"].as_str().unwrap(),
            writer.destination(),
            now,
        )
        .unwrap()
    };
    let mut cx = Context::from_waker(Waker::noop());
    if mode == "success" {
        peer.start.send(false).unwrap();
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        loop {
            match handler
                .poll_native_browser_provider_result(
                    &owner,
                    &speech.lock().unwrap(),
                    &mut attempt,
                    &mut writer,
                    &mut cx,
                )
                .unwrap()
            {
                Poll::Ready(Ok(true)) => break,
                Poll::Ready(Err(e)) => panic!("native writer: {e}"),
                _ => {
                    assert!(std::time::Instant::now() < deadline);
                    std::thread::sleep(Duration::from_millis(1));
                }
            }
        }
        drop(writer);
        connection.close();
        let wire = peer.done.join().unwrap();
        let text = decode_client_frames(&wire);
        assert!(text.contains("fixture-original-call"));
        assert!(text.contains(SUMMARY));
        assert!(!text.contains("CANARY"));
        assert!(!text.contains("https://"));
    } else {
        let mut filler = 0;
        let until = std::time::Instant::now() + Duration::from_secs(3);
        loop {
            filler += writer.test_fill_tcp();
            let polled = handler
                .poll_native_browser_provider_result(
                    &owner,
                    &speech.lock().unwrap(),
                    &mut attempt,
                    &mut writer,
                    &mut cx,
                )
                .unwrap();
            assert!(
                polled.is_pending(),
                "expected actual backpressure: {polled:?}"
            );
            if writer.test_actual_would_block() {
                break;
            }
            assert!(
                std::time::Instant::now() < until,
                "no actual TCP WouldBlock"
            );
        }
        // The current DeviceHandler guard takes SQL/runtime locks between fill
        // and write. An ACK can reopen the window during that interval; count
        // every authorized partial ciphertext byte before the actual Pending.
        let before_fence = filler + writer.test_ciphertext_written();
        peer.start.send(true).unwrap();
        assert!(writer.wait_writable(Duration::from_secs(1)).unwrap());
        if matches!(mode, "capture-reset" | "speech-disconnect") {
            heartbeat.pause();
        }
        match mode {
            "barge" => {
                let guard = speech.lock().unwrap();
                let mut s = origin.lock().unwrap();
                let played = playback.as_ref().unwrap();
                let now = s.supervised_clock_mapping().unwrap().0;
                let e = json!({"source":guard.surface(),"kind":"speech.barge_in","seq":5,"logical_time":now,"correlation_id":"b".repeat(32),"payload":{"utterance":"b".repeat(32),"stream":played["args"]["stream"],"item":played["id"],"played_ms":0,"position_ms":3,"reflex":"ducked"}});
                s.record_surface_event(&guard, &e, now).unwrap();
            }
            "capture-reset" => {
                // A capture-mode host must retire the old link before replacing
                // it. Exercise that exact existing epoch invalidation seam;
                // this is not an app UI/capture-device fixture.
                let guard = speech.lock().unwrap();
                let mut s = origin.lock().unwrap();
                s.purge_surface_events(guard.surface(), guard.grant_epoch())
                    .unwrap();
                s.record_surface_epoch(guard.surface(), guard.grant_epoch() + 1)
                    .unwrap();
            }
            "kill" => std::fs::write(env.root.join("kill.json"), b"{\"latched\":true}").unwrap(),
            "revoke" => Authority::open(&authority_path)
                .unwrap()
                .revoke_delegation(env.hub.id(), &executor)
                .unwrap(),
            "owner-stop" => {
                let mut s = origin.lock().unwrap();
                let now = s.supervised_clock_mapping().unwrap().0;
                s.managed_stop(now).unwrap();
            }
            "executor-stop" => {
                let mut s = consumer.lock().unwrap();
                let now = s.supervised_clock_mapping().unwrap().0;
                s.managed_stop(now).unwrap();
            }
            "execution-revoke" => consumer
                .lock()
                .unwrap()
                .revoke_browser_private_execution(id)
                .unwrap(),
            "disclosure-revoke" => origin
                .lock()
                .unwrap()
                .revoke_browser_provider_disclosure(id)
                .unwrap(),
            "speech-disconnect" => {
                let guard = speech.lock().unwrap();
                origin
                    .lock()
                    .unwrap()
                    .purge_surface_events(guard.surface(), guard.grant_epoch())
                    .unwrap();
            }
            "browser-disconnect" => consumer
                .lock()
                .unwrap()
                .purge_surface_events(browser.surface(), browser.grant_epoch())
                .unwrap(),
            "expiry" => {
                let end = request["deadline"].as_u64().unwrap();
                while origin.lock().unwrap().supervised_clock_mapping().unwrap().0 < end {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
            "binding" => {
                // Trusted-local replacement of the installed config projection;
                // not a publisher/enrollment or UI activation fixture.
                let mut s = consumer.lock().unwrap();
                let mut files = s.state.runtime.files.files().clone();
                files.remove("/code/browser-work/config.json");
                s.state.runtime.files = crate::filesystem::Snapshot::new(files).unwrap();
            }
            _ => panic!("unknown fence {mode}"),
        }
        assert!(
            handler
                .poll_native_browser_provider_result(
                    &owner,
                    &speech.lock().unwrap(),
                    &mut attempt,
                    &mut writer,
                    &mut cx
                )
                .is_err()
        );
        drop(writer);
        let wire = peer.done.join().unwrap();
        assert_eq!(wire.len(), before_fence, "post-fence ciphertext escaped");
        assert!(origin.lock().unwrap().browser_report_receipt(id).is_ok());
        assert!(
            consumer.lock().unwrap().state.dispatches.values().any(|d| {
                d.outcome
                    .as_ref()
                    .is_some_and(|outcome| outcome.to_string().contains("PRIVATE_CANARY"))
            }),
            "private local receipt evidence was discarded"
        );
    }
}
fn decode_client_frames(mut bytes: &[u8]) -> String {
    let mut output = String::new();
    while !bytes.is_empty() {
        assert!(bytes.len() >= 6);
        assert_eq!(bytes[0], 0x81);
        assert_ne!(bytes[1] & 0x80, 0);
        let mut n = (bytes[1] & 127) as usize;
        let mut at = 2;
        if n == 126 {
            n = u16::from_be_bytes(bytes[2..4].try_into().unwrap()) as usize;
            at = 4;
        } else if n == 127 {
            n = u64::from_be_bytes(bytes[2..10].try_into().unwrap()) as usize;
            at = 10;
        }
        let mask = &bytes[at..at + 4];
        at += 4;
        let payload: Vec<_> = bytes[at..at + n]
            .iter()
            .enumerate()
            .map(|(i, b)| b ^ mask[i % 4])
            .collect();
        output.push_str(std::str::from_utf8(&payload).unwrap());
        bytes = &bytes[at + n..];
    }
    output
}
// This is the trusted-local browser adapter fixture, not a WorkRouter transport.
// Each operation still uses the runtime's actual immutable attempt and guarded poll.
fn local_dispatch(
    s: &mut RuntimeService,
    registration: &crate::browser_work::BrowserRegistration,
    router: &SurfaceSession,
    browser: &SurfaceSession,
    request: &str,
    action: &Value,
    now: u64,
) {
    let mut attempt = s
        .prepare_browser_work_dispatch(
            registration,
            router,
            browser,
            request,
            action["id"].as_str().unwrap(),
            now,
        )
        .unwrap();
    let mut sent = Vec::new();
    while !attempt.finished() {
        assert!(matches!(
            s.poll_browser_work_dispatch(
                registration,
                router,
                browser,
                &mut attempt,
                now,
                |bytes| {
                    sent.extend_from_slice(bytes);
                    Poll::Ready(Ok(bytes.len()))
                }
            )
            .unwrap(),
            Poll::Ready(Ok(_))
        ));
    }
    let frame: Value = coglet_types::decode("surface-message", &sent[4..])
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(frame["body"]["action"], *action);
}
// Real adapter heartbeats keep the original speech link live while compiled
// guests run. No clock injection: each heartbeat samples this owner's durable
// native mapping, separately from the executor's final-poll mapping.
struct SpeechHeartbeat {
    session: Arc<Mutex<SurfaceSession>>,
    stop: Arc<std::sync::atomic::AtomicBool>,
    worker: Option<std::thread::JoinHandle<()>>,
}
impl SpeechHeartbeat {
    fn pause(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            worker.join().unwrap();
        }
    }
    fn new(origin: Arc<Mutex<RuntimeService>>, speech: SurfaceSession) -> Self {
        let session = Arc::new(Mutex::new(speech));
        let stop = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (s, stopped) = (session.clone(), stop.clone());
        let (ready, wait) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let mut first = true;
            while !stopped.load(Ordering::SeqCst) {
                let now = origin.lock().unwrap().supervised_clock_mapping().unwrap().0;
                // Negotiation used fixture logical samples through 102; wait
                // for the REAL epoch to catch up rather than rounding it up.
                if now < 103 {
                    std::thread::sleep(Duration::from_millis(1));
                    continue;
                }
                let mut speech = s.lock().unwrap();
                while speech.pop().is_some() {}
                send(
                    &mut speech,
                    "health",
                    json!({"state":"ready","clock":now,"pending":0,"correlation_id":"f".repeat(32)}),
                    now,
                );
                while speech.pop().is_some() {}
                if first {
                    ready.send(()).unwrap();
                    first = false;
                }
                drop(speech);
                std::thread::sleep(Duration::from_millis(100));
            }
        });
        wait.recv_timeout(Duration::from_secs(3)).unwrap();
        Self {
            session,
            stop,
            worker: Some(worker),
        }
    }
}
impl Drop for SpeechHeartbeat {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}
