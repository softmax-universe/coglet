//! Compiled, signed Face origin for the joined portable path. No provider SDK,
//! native browser enrollment or deployment is implied by this test surface.
use super::*;
const GRANTS: &[&str] = &[
    "intent.request",
    "intent.cancel",
    "speech.work_result",
    "speech.speak_chunk",
];
pub(super) struct FaceOrigin {
    pub env: Env,
    pub shared: Arc<Mutex<RuntimeService>>,
    pub router: SurfaceSession,
    pub speech: SurfaceSession,
    pub request_action: Value,
    manifest: Value,
    code: Vec<u8>,
    result_id: Option<String>,
    mode: String,
    playback: Option<Value>,
}
impl FaceOrigin {
    pub async fn new(binding: &BrowserBinding, seed: u8, mode: &str) -> Self {
        let code = std::fs::read(
            std::env::var_os("COGLET_FACE_WASM").expect("qualified compiled Face required"),
        )
        .unwrap();
        let mut env = Env::new(seed, Options::default()).await.unwrap();
        let router_source = format!("surface:{}", key(seed, 5).public());
        let speech_source = format!("surface:{}", key(seed, 4).public());
        env.config
            .targets
            .get_mut(&env.coglet)
            .unwrap()
            .trusted_extension_catalog =
            Some(serde_json::from_value(json!({"json":INTENT,"sha256":INTENT_PIN})).unwrap());
        env.config.catalog = json!([{"events":["intent.report","speech.work_intent","speech.start","speech.end","speech.barge_in","speech.work_done"],"reads":[],"actions":GRANTS,"exclusive":["audio.mic","audio.speaker"]}]);
        env.config.grants = json!({"coglet":env.coglet,"operations":["intent.request","intent.cancel","intent.report","speech.work_intent","speech.work_result","speech.speak_chunk","speech.start","speech.end","speech.barge_in","speech.work_done"],"resources":["audio.mic","audio.speaker"]});
        env.restart_handler().await;
        let mut configured = json!({"catalog_sha256":INTENT_PIN,"speech_source":speech_source,"router_source":router_source,"executor":binding.browser_executor,"timeout_us":if matches!(mode, "timeout" | "queued-timeout" | "lost-link" | "denied-after-deadline") {890} else {29_999_890},"browser":binding});
        if mode == "missing-catalog" {
            // A historical selected catalog is NOT silently upgraded to do.
            configured["catalog_sha256"] =
                json!("7deaacd8a9e63758a25a1a4c8ff47ec994ea104b826d734bd4419e9c12bbe346");
            configured.as_object_mut().unwrap().remove("browser");
        }
        let config = serde_json::to_vec(&configured).unwrap();
        let manifest = json!({"version":"1.0","id":env.coglet,"subscriptions":["speech.work_intent","intent.report","speech.start","speech.end","speech.barge_in","speech.work_done"],"required_capabilities":GRANTS,"exclusive_outputs":["audio.mic","audio.speaker"],"budgets":{"compute":1_000_000_000,"compute_mode":native_compute_mode(),"memory_pages":1024,"wall_time_us":20_000_000,"max_events":16,"host_bytes":64_000_000}});
        coglet_runtime::admit_manifest(&manifest, &env.config.catalog, &env.config.grants).unwrap();
        let identity = serde_json::to_vec(&json!({"coglet":env.coglet})).unwrap();
        let mut files = vec![("face/identity.json", identity.as_slice())];
        if mode != "unavailable" {
            files.push(("face/work.json", config.as_slice()));
        }
        let patch = env.bundle_code(1, None, &files, &code, &manifest);
        let pushed = env.push(&patch).await;
        assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
        assert_eq!(
            env.install(&patch.initial, &env.delegation()).await["result"]["state"],
            "applied"
        );
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        // Real trusted-local initial ownership admission; no actor export or
        // provider-disclosure grant is inferred from the speech operation grant.
        env.handler
            .as_ref()
            .unwrap()
            .provision_private_owner(
                &env.coglet,
                &speech_source,
                vec![
                    "speech.barge_in".into(),
                    "speech.end".into(),
                    "speech.start".into(),
                    "speech.work_done".into(),
                    "speech.work_intent".into(),
                ],
                std::collections::BTreeSet::new(),
            )
            .await
            .unwrap();
        let router = session_with_grants(
            shared.clone(),
            &router_source,
            &env.coglet,
            INTENT,
            &["intent.report", "intent.request", "intent.cancel"],
            &["intent.report", "intent.request", "intent.cancel"],
        );
        // The same schema/grant negotiation path as the browser test adapter.
        let speech_ir = json!({"entries":{"speech.work":[],"speech.control":["audio.mic","audio.speaker"]},"operations":{
            "speech.work_intent":{"entry":"speech.work","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-intent"},
            "speech.end":{"entry":"speech.control","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-end"},
            "speech.speak_chunk":{"entry":"speech.control","direction":"action","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speak-chunk"},
            "speech.start":{"entry":"speech.control","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start"},
            "speech.barge_in":{"entry":"speech.control","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-barge-in"},
            "speech.work_done":{"entry":"speech.work","direction":"event","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-done"},
            "speech.work_result":{"entry":"speech.work","direction":"action","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}
        }}).to_string();
        let mut speech = session_with_grants(
            shared.clone(),
            &speech_source,
            &env.coglet,
            &speech_ir,
            &[
                "speech.work_intent",
                "speech.work_result",
                "speech.start",
                "speech.end",
                "speech.speak_chunk",
                "speech.barge_in",
                "speech.work_done",
            ],
            &[
                "speech.work_intent",
                "speech.work_result",
                "speech.start",
                "speech.end",
                "speech.speak_chunk",
                "speech.barge_in",
                "speech.work_done",
            ],
        );
        shared.lock().unwrap().managed_start().unwrap();
        let playback = if mode == "fence-barge" {
            // Actual compiled Face creates a spoken item through ordinary speech
            // input/output. Adapter acceptance is portable, NOT acoustic/provider proof.
            send(
                &mut speech,
                "event",
                json!({"source":speech_source,"kind":"speech.start","seq":1,"logical_time":103,"correlation_id":"a".repeat(32),"payload":{"utterance":"a".repeat(32),"position_ms":0}}),
                103,
            );
            send(
                &mut speech,
                "event",
                json!({"source":speech_source,"kind":"speech.end","seq":2,"logical_time":104,"correlation_id":"a".repeat(32),"payload":{"utterance":"a".repeat(32),"revision":1,"text":"Portable playback fixture.","position_ms":1}}),
                104,
            );
            let mut service = shared.lock().unwrap();
            let spoken = action(
                &step_granted(&mut service, &code, &manifest, 105, GRANTS),
                "speech.speak_chunk",
            );
            service
                .prepare_dispatch(&speech, spoken["id"].as_str().unwrap(), 106)
                .unwrap();
            service.record_surface_accept(&speech, &json!({"id":spoken["id"],"correlation_id":spoken["correlation_id"],"accepted":true}), 107).unwrap();
            drop(service);
            // Barge belongs to an OPEN capture, not the ended utterance that
            // produced this playback item. Start it before the work call.
            send(
                &mut speech,
                "event",
                json!({"source":speech_source,"kind":"speech.start","seq":3,"logical_time":108,"correlation_id":"b".repeat(32),"payload":{"utterance":"b".repeat(32),"position_ms":2}}),
                108,
            );
            Some(spoken)
        } else {
            None
        };
        let intent_time = if playback.is_some() { 109 } else { 105 };
        let event = json!({"source":speech_source,"kind":"speech.work_intent","seq":if playback.is_some() {4} else {1},"logical_time":intent_time,"correlation_id":"d".repeat(32),"payload":{"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}}});
        speech.wire_profile().validate("event", &event).unwrap();
        send(&mut speech, "event", event, intent_time);
        let request_action = {
            let mut service = shared.lock().unwrap();
            let request = action(
                &step_granted(&mut service, &code, &manifest, 110, GRANTS),
                if matches!(mode, "unavailable" | "missing-catalog") {
                    "speech.work_result"
                } else {
                    "intent.request"
                },
            );
            if matches!(mode, "unavailable" | "missing-catalog") {
                assert_eq!(request["args"]["status"], "failed");
                assert_eq!(request["args"]["value"]["code"], "unavailable");
                drop(service);
                return Self {
                    env,
                    shared: shared.clone(),
                    router,
                    speech,
                    request_action: request,
                    manifest,
                    code,
                    result_id: None,
                    mode: mode.into(),
                    playback,
                };
            }
            if mode == "restart-unprepared" {
                drop(service);
                return Self {
                    env,
                    shared: shared.clone(),
                    router,
                    speech,
                    request_action: request,
                    manifest,
                    code,
                    result_id: None,
                    mode: mode.into(),
                    playback,
                };
            }
            let bytes = service
                .prepare_dispatch(&router, request["id"].as_str().unwrap(), 111)
                .unwrap();
            let frame: Value = coglet_types::decode("surface-message", &bytes)
                .unwrap()
                .deserialized()
                .unwrap();
            assert_eq!(frame["body"]["action"], request);
            assert!(
                service
                    .prepare_dispatch(&router, request["id"].as_str().unwrap(), 112)
                    .is_err(),
                "original browser request ID never grants fresh request disclosure"
            );
            assert_eq!(request["args"]["request"], request["id"]);
            assert_ne!(
                request["id"], request["correlation_id"],
                "exercise distinct original action/correlation"
            );
            request
        };
        Self {
            env,
            shared,
            router,
            speech,
            request_action,
            manifest,
            code,
            result_id: None,
            mode: mode.into(),
            playback,
        }
    }
    #[allow(clippy::too_many_arguments)]
    pub fn check_delivery_fence(
        &self,
        report: &Value,
        store: &mut Store,
        w: &Witness,
        executor: &RuntimeService,
        registration: &coglet_runtime::browser_work::BrowserRegistration,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
    ) {
        let id = report["request"].as_str().unwrap();
        let event = store
            .work_browser_retain_delivery(
                WorkRole::Origin,
                w,
                id,
                &self.router,
                &AdapterNow {
                    adapter_us: Some(207),
                    work: clock(206),
                },
            )
            .unwrap();
        if self.mode == "delivery-report-epoch" {
            store
                .work_adapter_pin_epoch(&AdapterEpoch {
                    surface: self.router.surface().into(),
                    role: WorkRole::Origin,
                    coglet: w.target.clone(),
                    grant_epoch: 2,
                    expires_us: 60_000_000,
                    witness: WitnessPin::of(w),
                })
                .unwrap();
        }
        let mut origin = self.shared.lock().unwrap();
        assert!(
            store
                .work_browser_deliver_report(
                    w,
                    id,
                    executor,
                    registration,
                    executor_router,
                    browser,
                    &mut origin,
                    &self.router,
                    || AdapterNow {
                        adapter_us: Some(if self.mode == "delivery-report-expiry" {
                            60_000_000
                        } else {
                            207
                        }),
                        work: clock(206)
                    },
                    || Ok(207)
                )
                .is_err()
        );
        assert!(
            origin.browser_report_receipt(id).is_err(),
            "current delivery epoch/expiry checked in report receiver writer"
        );
        assert_eq!(
            store
                .work_browser_delivery(WorkRole::Origin, id)
                .unwrap()
                .unwrap(),
            event
        );
        assert!(!store.work_browser_report_acknowledged(id).unwrap());
    }
    #[allow(clippy::too_many_arguments)]
    pub fn check_terminal(
        &mut self,
        report: &Value,
        store: &mut Store,
        w: &Witness,
        path: &Path,
        executor: &RuntimeService,
        registration: &coglet_runtime::browser_work::BrowserRegistration,
        executor_router: &SurfaceSession,
        browser: &SurfaceSession,
        mut observe: impl FnMut() -> coglet_hub::Result<(
            WorkClock,
            coglet_runtime::browser_work::BrowserExecutionReadiness,
        )>,
    ) -> Value {
        let id = report["request"].as_str().unwrap();
        let event = store
            .work_browser_retain_delivery(
                WorkRole::Origin,
                w,
                id,
                &self.router,
                &AdapterNow {
                    adapter_us: Some(207),
                    work: clock(206),
                },
            )
            .unwrap();
        assert_eq!(event["payload"], *report);
        assert_eq!(
            event["correlation_id"],
            self.request_action["correlation_id"]
        );
        let mut service = self.shared.lock().unwrap();
        assert!(service.browser_report_receipt(id).is_err());
        let mut wrong = event.clone();
        wrong["correlation_id"] = report["request"].clone();
        assert!(
            service
                .admit_browser_report(&self.router, &wrong, 207)
                .is_err(),
            "request ID is not the original correlation"
        );
        let mut injected = event.clone();
        // Schema-valid and original-tuple-matching, but NOT the actual retained
        // terminal. Removing the Store payload comparison must admit this forged
        // failure and make the negative control fail, not merely hit a schema gate.
        injected["payload"]["status"] = json!("failed");
        injected["payload"]["summary"] = json!("");
        injected["payload"]["error"] =
            json!({"code":"unavailable","message":"work failed","retryable":false});
        assert!(
            store
                .work_browser_receive_report(
                    w,
                    id,
                    executor,
                    registration,
                    executor_router,
                    browser,
                    &mut service,
                    &self.router,
                    &injected,
                    || clock(206),
                    || Ok(207),
                )
                .is_err()
        );
        assert!(service.browser_report_receipt(id).is_err());
        // Distinct receiver time: a still-current executor cannot extend the
        // origin's expired deadline. Never substitute the executor's epoch.
        assert!(
            store
                .work_browser_receive_report(
                    w,
                    id,
                    executor,
                    registration,
                    executor_router,
                    browser,
                    &mut service,
                    &self.router,
                    &event,
                    || clock(206),
                    || Ok(30_000_000),
                )
                .is_err()
        );
        assert!(service.browser_report_receipt(id).is_err());
        let db = rusqlite::Connection::open(path).unwrap();
        db.execute_batch("CREATE TRIGGER suppress_join_report_ack BEFORE INSERT ON work_browser_report_acks BEGIN SELECT RAISE(IGNORE); END;").unwrap();
        assert!(
            store
                .work_browser_deliver_report(
                    w,
                    id,
                    executor,
                    registration,
                    executor_router,
                    browser,
                    &mut service,
                    &self.router,
                    || AdapterNow {
                        adapter_us: Some(207),
                        work: clock(206)
                    },
                    || Ok(207),
                )
                .is_err()
        );
        assert!(service.browser_report_receipt(id).is_ok());
        assert!(!store.work_browser_report_acknowledged(id).unwrap());
        db.execute_batch("DROP TRIGGER suppress_join_report_ack")
            .unwrap();
        let receipt = store
            .work_browser_poll_report(w, id, &mut observe, |body| {
                assert_eq!(body, report);
                service.admit_browser_report(&self.router, &event, 207)
            })
            .unwrap()
            .unwrap();
        let saved = serde_json::to_value(&receipt).unwrap();
        assert_eq!(saved["request_action"], self.request_action["id"]);
        assert_eq!(saved["correlation"], self.request_action["correlation_id"]);
        assert_eq!(
            saved["request_digest"],
            digest(&cbor(&self.request_action["args"]).unwrap())
        );
        assert!(!saved.to_string().contains("https://"));
        assert!(!store.work_browser_report_acknowledged(id).unwrap());
        let db = rusqlite::Connection::open(path).unwrap();
        for table in ["work_browser_report_acks", "audit"] {
            for failure in ["IGNORE", "ABORT,'injected receiver ack failure'"] {
                db.execute_batch(&format!("CREATE TRIGGER suppress_report_ack BEFORE INSERT ON {table} BEGIN SELECT RAISE({failure}); END;")).unwrap();
                assert!(
                    store
                        .work_browser_ack_report(w, &receipt, &clock(208))
                        .is_err()
                );
                assert!(!store.work_browser_report_acknowledged(id).unwrap());
                db.execute_batch("DROP TRIGGER suppress_report_ack")
                    .unwrap();
            }
        }
        // Lost sender-side ack: recover from the receiver's retained original
        // receipt. Exact delivery retry cannot enqueue a second report.
        *store = Store::open(path).unwrap();
        let receipt = service
            .admit_browser_report(&self.router, &event, 208)
            .unwrap();
        let recovered = store
            .work_browser_deliver_report(
                w,
                id,
                executor,
                registration,
                executor_router,
                browser,
                &mut service,
                &self.router,
                || AdapterNow {
                    adapter_us: None,
                    work: clock(208),
                },
                || panic!("historical ack recovery cannot enter the origin receiver"),
            )
            .unwrap();
        assert_eq!(serde_json::to_value(recovered).unwrap(), saved);
        store
            .work_browser_ack_report(w, &receipt, &clock(208))
            .unwrap();
        assert!(store.work_browser_report_acknowledged(id).unwrap());
        let joined = store
            .work_browser_receive_report(
                w,
                id,
                executor,
                registration,
                executor_router,
                browser,
                &mut service,
                &self.router,
                &event,
                || clock(208),
                || Ok(209),
            )
            .unwrap();
        assert_eq!(serde_json::to_value(joined).unwrap(), saved);
        let mut samples = 0;
        assert!(matches!(
            store.work_browser_receive_report(
                w,
                id,
                executor,
                registration,
                executor_router,
                browser,
                &mut service,
                &self.router,
                &event,
                || {
                    samples += 1;
                    clock(if samples == 3 { 209 } else { 210 })
                },
                || Ok(209),
            ),
            Err(coglet_hub::Error::DeadlineExceeded)
        ));
        assert_eq!(samples, 3);
        if self.mode == "restart-before-consume" {
            return saved;
        }
        let result = action(
            &step_granted(&mut service, &self.code, &self.manifest, 210, GRANTS),
            "speech.work_result",
        );
        assert_eq!(result["args"]["status"], "succeeded");
        assert_eq!(result["args"]["call"], report["call"]);
        assert_eq!(
            result["correlation_id"],
            self.request_action["correlation_id"]
        );
        assert!(!result.to_string().contains("https://"));
        assert!(!result.to_string().contains("CANARY"));
        self.result_id = Some(result["id"].as_str().unwrap().to_owned());
        let result_id = self.result_id.as_deref().unwrap();
        assert!(
            service
                .prepare_dispatch(&self.speech, result_id, 211)
                .is_err(),
            "generic transport cannot escape the current joined writer"
        );
        if matches!(
            self.mode.as_str(),
            "denied-before-write" | "denied-after-deadline"
        ) {
            let now = if self.mode == "denied-after-deadline" {
                let deadline = self.request_action["args"]["deadline"].as_u64().unwrap();
                // The report has been consumed but no result reserved. The
                // original timer must not create a competing result.
                let wake = step_granted(&mut service, &self.code, &self.manifest, deadline, GRANTS);
                assert!(
                    wake["journal"]["actions"].as_array().unwrap().is_empty(),
                    "deadline wake cannot emit a competing result or cancellation"
                );
                assert!(
                    service
                        .prepare_browser_result_dispatch(&self.speech, id, result_id, deadline)
                        .is_err()
                );
                deadline
            } else {
                211
            };
            db.execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                .unwrap();
            assert!(
                store
                    .work_browser_poll_report(w, id, &mut observe, |_| panic!(
                        "disclosure denial must precede result reservation"
                    ))
                    .is_err()
            );
            assert!(
                service
                    .prepare_browser_permission_failure_dispatch(&self.speech, id, result_id, now)
                    .is_err(),
                "no manufactured failure before refusal"
            );
            service
                .reject_browser_result_disclosure(&self.speech, id, result_id, now)
                .unwrap();
            assert!(
                service
                    .reject_browser_result_disclosure(&self.speech, id, result_id, now)
                    .is_err()
            );
            assert!(
                service
                    .prepare_browser_result_dispatch(&self.speech, id, result_id, now)
                    .is_err()
            );
            let release = action(
                &step_granted(&mut service, &self.code, &self.manifest, now + 1, GRANTS),
                "speech.work_result",
            );
            assert_eq!(
                release["args"],
                json!({"turn":report["turn"],"call":report["call"],
                "epoch":report["epoch"],"status":"failed",
                "value":{"code":"permission_denied","message":"work failed","retryable":false}})
            );
            assert_eq!(
                release["correlation_id"],
                self.request_action["correlation_id"]
            );
            let release_id = release["id"].as_str().unwrap();
            let mut cursor = service
                .prepare_browser_permission_failure_dispatch(&self.speech, id, release_id, now + 2)
                .unwrap();
            let mut bytes = Vec::new();
            assert!(matches!(
                service
                    .poll_browser_result_dispatch(&self.speech, &mut cursor, now + 2, |frame| {
                        bytes.extend_from_slice(frame);
                        std::task::Poll::Ready(Ok(frame.len()))
                    })
                    .unwrap(),
                std::task::Poll::Ready(Ok(true))
            ));
            let frame: Value = coglet_types::decode("surface-message", &bytes[4..])
                .unwrap()
                .deserialized()
                .unwrap();
            assert_eq!(frame["body"]["action"], release);
            assert!(!frame.to_string().contains("https://"));
            assert!(!frame.to_string().contains("CANARY"));
            assert!(
                service
                    .prepare_browser_permission_failure_dispatch(
                        &self.speech,
                        id,
                        release_id,
                        now + 3
                    )
                    .is_err()
            );
            assert!(
                service
                    .poll_browser_result_dispatch(&self.speech, &mut cursor, now + 3, |_| panic!(
                        "no duplicate fixed failure"
                    ))
                    .is_err()
            );
            assert!(
                try_step_granted(&mut service, &self.code, &self.manifest, now + 3, GRANTS)
                    .is_none()
            );
            assert_eq!(
                serde_json::to_value(service.browser_report_receipt(id).unwrap()).unwrap(),
                saved
            );
            return saved;
        }
        let mut cursor = store
            .work_browser_poll_report(w, id, &mut observe, |_| {
                service.prepare_browser_result_dispatch(&self.speech, id, result_id, 211)
            })
            .unwrap()
            .unwrap();
        assert!(
            service
                .reject_browser_result_disclosure(&self.speech, id, result_id, 211)
                .is_err(),
            "even an unwritten RESERVED success cannot be replaced"
        );
        let mut bytes = Vec::new();
        if self.mode.starts_with("fence-") {
            // Only a prefix of the ordinary length header has escaped. A fence
            // must stop the continuation before any remaining header/body byte.
            let partial = store
                .work_browser_poll_report(w, id, &mut observe, |_| {
                    service.poll_browser_result_dispatch(&self.speech, &mut cursor, 211, |frame| {
                        bytes.extend_from_slice(&frame[..2]);
                        std::task::Poll::Ready(Ok(2))
                    })
                })
                .unwrap()
                .unwrap();
            assert!(matches!(partial, std::task::Poll::Ready(Ok(false))));
            drop(service);
            if self.mode == "fence-done" {
                for (seq, call, epoch) in [
                    (2, "4".repeat(32), 1),
                    (3, report["call"].as_str().unwrap().to_owned(), 2),
                ] {
                    let unrelated = json!({"source":self.speech.surface(),"kind":"speech.work_done","seq":seq,"logical_time":212,"correlation_id":"e".repeat(32),"payload":{"turn":report["turn"],"call":call,"epoch":epoch,"status":"cancelled","value":{"code":"cancelled","message":"Cancelled.","retryable":false}}});
                    send(&mut self.speech, "event", unrelated, 212);
                    let mut service = self.shared.lock().unwrap();
                    let allowed = store
                        .work_browser_poll_report(w, id, &mut observe, |_| {
                            service.poll_browser_result_dispatch(
                                &self.speech,
                                &mut cursor,
                                212,
                                |_| std::task::Poll::Pending,
                            )
                        })
                        .unwrap()
                        .unwrap();
                    assert!(
                        matches!(allowed, std::task::Poll::Pending),
                        "another call/epoch cannot fence this original result"
                    );
                }
            }
            match self.mode.as_str() {
                "fence-epoch" => {
                    let event = json!({"source":self.speech.surface(),"kind":"speech.work_intent","seq":2,"logical_time":212,"correlation_id":"e".repeat(32),"payload":{"turn":"4".repeat(32),"call":"5".repeat(32),"epoch":2,"name":"face.do","arguments":{"app":"browser","request":"open https://example.com/"}}});
                    send(&mut self.speech, "event", event, 212);
                }
                "fence-start" | "fence-barge" | "fence-done" => {
                    let (kind, payload) = match self.mode.as_str() {
                        "fence-start" => (
                            "speech.start",
                            json!({"utterance":"a".repeat(32),"position_ms":0}),
                        ),
                        "fence-barge" => (
                            "speech.barge_in",
                            json!({"utterance":"b".repeat(32),"stream":self.playback.as_ref().unwrap()["args"]["stream"],"item":self.playback.as_ref().unwrap()["id"],"played_ms":0,"position_ms":3,"reflex":"ducked"}),
                        ),
                        _ => (
                            "speech.work_done",
                            json!({"turn":report["turn"],"call":report["call"],"epoch":1,"status":"cancelled","value":{"code":"cancelled","message":"Cancelled.","retryable":false}}),
                        ),
                    };
                    let event = json!({"source":self.speech.surface(),"kind":kind,"seq":if self.mode == "fence-barge" {5} else if self.mode == "fence-done" {4} else {2},"logical_time":212,"correlation_id":"e".repeat(32),"payload":payload});
                    send(&mut self.speech, "event", event, 212);
                }
                "fence-revoke" => send(
                    &mut self.speech,
                    "grants",
                    json!({"epoch":2,"entries":[],"correlation_id":"e".repeat(32)}),
                    212,
                ),
                "fence-disclosure" => {
                    db.execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                        .unwrap();
                }
                _ => panic!("unknown result fence case"),
            }
            let mut service = self.shared.lock().unwrap();
            let status = store.work_browser_poll_report(w, id, &mut observe, |_| {
                service.poll_browser_result_dispatch(&self.speech, &mut cursor, 213, |_| {
                    panic!("fenced original result body escaped")
                })
            });
            assert!(status.is_err() || status.unwrap().is_err());
            assert_eq!(bytes.len(), 2);
            assert!(
                service
                    .prepare_dispatch(&self.speech, result_id, 213)
                    .is_err()
            );
            assert_eq!(
                serde_json::to_value(service.browser_report_receipt(id).unwrap()).unwrap(),
                saved
            );
            return saved;
        }
        let status = store
            .work_browser_poll_report(w, id, &mut observe, |_| {
                service.poll_browser_result_dispatch(&self.speech, &mut cursor, 211, |frame| {
                    bytes.extend_from_slice(frame);
                    std::task::Poll::Ready(Ok(frame.len()))
                })
            })
            .unwrap()
            .unwrap();
        assert!(matches!(status, std::task::Poll::Ready(Ok(true))));
        assert!(
            service
                .prepare_browser_result_dispatch(&self.speech, id, result_id, 211)
                .is_err(),
            "original ID cannot create a second result attempt"
        );
        let frame: Value = coglet_types::decode("surface-message", &bytes[4..])
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(
            frame["body"]["action"], result,
            "actual original speech action is prepared; not a provider acknowledgement"
        );
        // Duplicate receipt lookup after consumption is metadata only.
        assert_eq!(
            serde_json::to_value(
                service
                    .admit_browser_report(&self.router, &event, 211)
                    .unwrap()
            )
            .unwrap(),
            saved
        );
        saved
    }
    /// Ordinary failed request action outcome from the test WorkRouter adapter,
    /// NOT a fabricated executor completion or provider acknowledgement.
    pub fn check_admission_failure(&mut self, code: &str) {
        let mut service = self.shared.lock().unwrap();
        let request = &self.request_action;
        service.record_surface_accept(&self.router, &json!({"id":request["id"],"correlation_id":request["correlation_id"],"accepted":true}), 115).unwrap();
        let event = json!({"source":self.router.surface(),"kind":"action.outcome","seq":1,"logical_time":116,"correlation_id":request["correlation_id"],"payload":{"id":request["id"],"correlation_id":request["correlation_id"],"status":"failed","error":{"code":code,"message":"PRIVATE_ADMISSION_CANARY","retryable":false}}});
        service
            .record_surface_outcome(&self.router, &event, 116)
            .unwrap();
        let step = step_granted(&mut service, &self.code, &self.manifest, 120, GRANTS);
        let result = action(&step, "speech.work_result");
        assert_eq!(result["args"]["status"], "failed");
        assert_eq!(
            result["args"]["value"],
            json!({"code":code,"message":"Browser work did not complete.","retryable":false})
        );
        assert!(!result.to_string().contains("PRIVATE_ADMISSION_CANARY"));
        let id = request["id"].as_str().unwrap();
        let mut cursor = service
            .prepare_browser_result_dispatch(&self.speech, id, result["id"].as_str().unwrap(), 121)
            .unwrap();
        let mut sent = Vec::new();
        assert!(matches!(
            service
                .poll_browser_result_dispatch(&self.speech, &mut cursor, 121, |bytes| {
                    sent.extend_from_slice(bytes);
                    std::task::Poll::Ready(Ok(bytes.len()))
                })
                .unwrap(),
            std::task::Poll::Ready(Ok(true))
        ));
        let frame: Value = coglet_types::decode("surface-message", &sent[4..])
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(frame["body"]["action"], result);
        assert!(service.browser_report_receipt(id).is_err());
        assert!(try_step_granted(&mut service, &self.code, &self.manifest, 130, GRANTS).is_none());
    }
    pub fn check_unjoined_report(&mut self, report: &Value) {
        let event = json!({"source":self.router.surface(),"kind":"intent.report","seq":1,"logical_time":207,"correlation_id":self.request_action["correlation_id"],"payload":report});
        assert_eq!(
            self.router
                .send(&cbor(&json!({"type":"event","body":event})).unwrap(), 207),
            -2,
            "ordinary event ingress cannot bypass joined receiver admission"
        );
        let mut service = self.shared.lock().unwrap();
        assert!(
            service
                .browser_report_receipt(report["request"].as_str().unwrap())
                .is_err()
        );
        assert!(
            try_step_granted(&mut service, &self.code, &self.manifest, 210, GRANTS).is_none(),
            "unjoined terminal report never reaches compiled Face"
        );
    }
    pub fn check_timeout(&mut self, report: &Value) {
        let mut service = self.shared.lock().unwrap();
        let result = step_granted(&mut service, &self.code, &self.manifest, 1001, GRANTS);
        let actions = result["journal"]["actions"].as_array().unwrap();
        assert_eq!(
            actions.len(),
            2,
            "one timeout result and one ordinary cancellation"
        );
        let terminal = actions
            .iter()
            .find(|a| a["capability"] == "speech.work_result")
            .unwrap();
        assert_eq!(terminal["args"]["status"], "failed");
        assert_eq!(terminal["args"]["value"]["retryable"], false);
        assert_eq!(
            terminal["args"]["value"]["details"],
            json!({"effect":"unknown"})
        );
        assert!(actions.iter().any(|a| a["capability"] == "intent.cancel"));
        let result_id = terminal["id"].as_str().unwrap();
        assert!(
            service
                .prepare_dispatch(&self.speech, result_id, 1002)
                .is_err()
        );
        let mut cursor = service
            .prepare_browser_result_dispatch(
                &self.speech,
                report["request"].as_str().unwrap(),
                result_id,
                1002,
            )
            .unwrap();
        let mut frame = Vec::new();
        let written = service
            .poll_browser_result_dispatch(&self.speech, &mut cursor, 1002, |bytes| {
                frame.extend_from_slice(bytes);
                std::task::Poll::Ready(Ok(bytes.len()))
            })
            .unwrap();
        assert!(matches!(written, std::task::Poll::Ready(Ok(true))));
        let result: Value = coglet_types::decode("surface-message", &frame[4..])
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(result["body"]["action"], *terminal);
        assert!(
            service
                .prepare_browser_result_dispatch(
                    &self.speech,
                    report["request"].as_str().unwrap(),
                    result_id,
                    1002
                )
                .is_err()
        );
        let event = json!({"source":self.router.surface(),"kind":"intent.report","seq":1,"logical_time":1002,"correlation_id":self.request_action["correlation_id"],"payload":report});
        assert!(
            service
                .admit_browser_report(&self.router, &event, 1002)
                .is_err(),
            "actual joined success after the original deadline cannot be re-injected"
        );
        assert_eq!(
            service
                .browser_report_receipt(report["request"].as_str().unwrap())
                .is_ok(),
            self.mode == "queued-timeout"
        );
        assert!(!serde_json::to_string(actions).unwrap().contains("CANARY"));
    }
    pub async fn check_origin_restart(self, report: Option<&Value>) {
        let Self {
            mut env,
            shared,
            router,
            speech,
            request_action,
            ..
        } = self;
        let router_source = router.surface().to_owned();
        let speech_source = speech.surface().to_owned();
        // Release the actual coordinator/WAL owner before reopening. Keeping an
        // old Arc alive is not a process restart and correctly holds its flock.
        drop(router);
        drop(speech);
        drop(shared);
        env.restart_handler().await;
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        let raw = json!({"entries":{"speech.work":[]},"operations":{"speech.work_result":{"entry":"speech.work","direction":"action","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}}).to_string();
        shared.lock().unwrap().managed_start().unwrap();
        let epoch = 2;
        let router = session_with_grants_epoch(
            shared.clone(),
            &router_source,
            &env.coglet,
            INTENT,
            &["intent.report", "intent.request", "intent.cancel"],
            &["intent.report", "intent.request", "intent.cancel"],
            epoch,
        );
        let _speech = session_with_grants_epoch(
            shared.clone(),
            &speech_source,
            &env.coglet,
            &raw,
            &["speech.work_result"],
            &["speech.work_result"],
            epoch,
        );
        let mut service = shared.lock().unwrap();
        let id = request_action["id"].as_str().unwrap();
        let error = service.prepare_dispatch(&router, id, 216).unwrap_err();
        assert!(
            error.contains("retired")
                || error.contains("stopped")
                || error.contains("metadata-only"),
            "{error}"
        );
        if let Some(report) = report {
            let event = json!({"source":router.surface(),"kind":"intent.report","seq":1,"logical_time":216,"correlation_id":request_action["correlation_id"],"payload":report});
            let error = service
                .admit_browser_report(&router, &event, 216)
                .err()
                .expect("retired original report must be refused");
            assert!(
                error.contains("retired") || error.contains("fenced"),
                "{error}"
            );
        }
        assert!(service.browser_report_receipt(id).is_err());
    }
    pub async fn check_recovery(self, expected: Value) {
        let Self {
            mut env,
            shared,
            router,
            speech,
            request_action,
            result_id,
            ..
        } = self;
        let speech_source = speech.surface().to_owned();
        drop(router);
        drop(speech);
        drop(shared);
        env.restart_handler().await;
        let shared = env
            .handler
            .as_ref()
            .unwrap()
            .share_service(&env.coglet)
            .unwrap();
        let raw = json!({"entries":{"speech.work":[],"speech.control":["audio.mic","audio.speaker"]},"operations":{"speech.work_result":{"entry":"speech.work","direction":"action","input":"https://coglet.dev/spec/messages/speech.schema.json#/$defs/work-result"}}}).to_string();
        let speech = session_with_grants_epoch(
            shared.clone(),
            &speech_source,
            &env.coglet,
            &raw,
            &["speech.work_result"],
            &["speech.work_result"],
            3,
        );
        let mut service = shared.lock().unwrap();
        if result_id.is_none() {
            assert_eq!(
                serde_json::to_value(
                    service
                        .browser_report_receipt(request_action["id"].as_str().unwrap())
                        .unwrap()
                )
                .unwrap(),
                expected
            );
            service.managed_start().unwrap();
            assert!(
                try_step_granted(&mut service, &self.code, &self.manifest, 220, GRANTS).is_none(),
                "recovered receiver receipt never requeues original report"
            );
            return;
        }
        let error = service
            .prepare_dispatch(&speech, result_id.as_deref().unwrap(), 220)
            .unwrap_err();
        assert!(
            error.contains("original browser report publication retired"),
            "restart must fence the actual original result before transport: {error}"
        );
        let request = request_action["id"].as_str().unwrap();
        assert_eq!(
            serde_json::to_value(service.browser_report_receipt(request).unwrap()).unwrap(),
            expected,
            "actual receiver-owner restart preserves only original admission metadata"
        );
    }
}
