//! Real admitted Surface -> encrypted enrolled session -> Kernel -> pinned inbox -> guest.
use super::*;
use coglet_runtime::{SurfaceBinding, SurfaceSession, SurfaceTranscriptBinding};
const KIND: &str = "babybear.transcript_turn";
const URI: &str = "https://example.invalid/babybear/1#turn";
fn payload() -> Value {
    json!({"client_turn_id":"turn","utterance":"ab".repeat(16),"device_id":"kitchen",
        "heard_user":{"text":"hello","end_ms":10,"alignment":[{"end_ms":10,"utf8_end":5}]},
        "heard_reply":{"text":"PRIVATE_REPLY_CANARY"},"health":"PRIVATE_HEALTH_CANARY",
        "mail":"PRIVATE_MAIL_CANARY","location":"PRIVATE_LOCATION_CANARY","result":"PRIVATE_RESULT_CANARY",
        "timing":{"clock_epoch":"epoch","mono_start_us":1,"mono_end_us":2,"wall_start_ms":3,"wall_end_ms":4}})
}
fn rule(v: &Value) -> Value {
    match v {
        Value::Object(o) => {
            json!({"op":"record","fields":o.iter().map(|(k,v)|json!({"name":k,"optional":false,"type":rule(v)})).collect::<Vec<_>>()})
        }
        Value::Array(a) => json!({"op":"array","min":0,"max":4096,"item":rule(&a[0])}),
        Value::String(_) => json!({"op":"primitive","name":"tstr"}),
        Value::Number(_) => json!({"op":"range","min":0,"max":u64::MAX}),
        _ => panic!("fixture type"),
    }
}
fn send(s: &mut SurfaceSession, kind: &str, body: Value) -> coglet_runtime::Result<()> {
    match s.send(
        &coglet_runtime::cbor(&json!({"type":kind,"body":body})).unwrap(),
        1,
    ) {
        0 => Ok(()),
        status => Err(format!("surface send {status}")),
    }
}
async fn fixture(seed: u8) -> (Env, String, String, SurfaceSession) {
    let export_key = key(seed, 7);
    let export_target = format!("coglet:{}", export_key.public());
    let mut env = Env::new(
        seed,
        Options {
            manage: true,
            export_target: Some(export_target.clone()),
            delegation_methods: vec![
                "manage.patch",
                "hub.install",
                "hub.start",
                "hub.stop",
                "hub.status",
                "hub.receipt",
                "hub.inbox",
                "manage.read",
                "manage.step",
            ],
            ..Options::default()
        },
    )
    .await
    .unwrap();
    env.retire_handler().await;
    let raw = serde_json::to_string(&json!({"version":1,"namespace":"babybear",
        "entries":{"babybear.transcript":[]},"rules":{"turn":rule(&payload())},"schemas":{URI:"turn"},
        "operations":{KIND:{"entry":"babybear.transcript","direction":"event","input":URI,"resources":[],"single_owner":true}}})).unwrap();
    env.config
        .targets
        .get_mut(&env.coglet)
        .unwrap()
        .trusted_extension_catalog = Some(
        serde_json::from_value(json!({"json":raw,"sha256":coglet_runtime::digest(raw.as_bytes())}))
            .unwrap(),
    );
    env.config.catalog = json!([{"events":[KIND],"reads":[],"actions":[],"exclusive":[]}]);
    env.config.grants = json!({"coglet":env.coglet,"operations":[KIND],"resources":[]});
    env.reopen_handler(false).await;
    let wasm = wat::parse_str(WASM_WAT).unwrap();
    let manifest = json!({"version":"1.0","id":env.coglet,"subscriptions":["runtime.inbox"],"required_capabilities":[],"exclusive_outputs":[],
        "budgets":{"compute":10000,"compute_mode":native_compute_mode(),"memory_pages":2,"wall_time_us":2_000_000,"max_events":16,"host_bytes":65536}});
    let bundle = env.bundle_code(1, None, &[], &wasm, &manifest);
    assert_eq!(env.push(&bundle).await["type"], "reply");
    let delegation = env.delegation();
    assert_eq!(
        env.install(&bundle.initial, &delegation).await["type"],
        "reply"
    );
    let request = env.request("hub.start", json!({}));
    assert_eq!(env.call(request).await["result"]["state"], "applied");
    let source = format!("surface:{}", key(seed, 8).public());
    env.hub
        .kernel()
        .register(coglet_hub::Registration {
            coglet: export_target.clone(),
            device: env.endpoint.id().to_string(),
            grant_generation: GRANT_GEN,
            delegation: Env::delegation_for(
                &export_key,
                &export_target,
                env.hub.id().to_string(),
                env.endpoint.id().to_string(),
                DELEGATION_GEN,
                DELEGATION_EXPIRES,
                &["hub.events"],
            ),
            events: vec![coglet_hub::EventGrant {
                source: source.clone(),
                kind: KIND.into(),
            }],
            actions: vec![],
        })
        .await
        .unwrap();
    let service = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let mut surface = SurfaceSession::with_service(
        SurfaceBinding::new(source.clone(), vec![env.coglet.clone()]).unwrap(),
        service,
    )
    .unwrap();
    send(&mut surface,"hello",json!({"surface":source,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":correlation(100)})).unwrap();
    surface.pop();
    send(&mut surface,"capabilities",json!({"revision":1,"clock":0,"entries":[{"name":"babybear.transcript","events":[KIND],"reads":[],"actions":[],"exclusive":[],"schemas":{KIND:URI}}],"correlation_id":correlation(101)})).unwrap();
    send(&mut surface,"grants",json!({"epoch":1,"entries":[{"coglet":env.coglet,"operations":[KIND],"resources":[],"expires":60_000_000}],"correlation_id":correlation(102)})).unwrap();
    (env, export_target, source, surface)
}
fn event(source: &str, n: u64) -> Value {
    json!({"source":source,"kind":KIND,"seq":n,"logical_time":n,"correlation_id":correlation(n+200),"payload":payload()})
}
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn admitted_surface_transcript_kernel_inbox_guest_and_default_off() {
    let (mut env, target, source, mut surface) = fixture(211).await;
    send(&mut surface, "event", event(&source, 1)).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert!(env.hub.kernel().events(&target).await.unwrap().is_empty());
    let handler = env.handler.as_ref().unwrap();
    let binding = SurfaceTranscriptBinding {
        owner: env.coglet.clone(),
        source: source.clone(),
        target: target.clone(),
    };
    assert!(
        handler
            .bind_surface_transcript_export(binding.clone(), &env.session)
            .is_err(),
        "reverse hub-local session is not the enrolled device sender"
    );
    let guard = handler
        .bind_surface_transcript_export(binding.clone(), &env.device_session)
        .unwrap();
    assert!(
        handler
            .bind_surface_transcript_export(binding, &env.device_session)
            .is_err()
    );
    send(&mut surface, "event", event(&source, 2)).unwrap();
    let events = tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let events = env.hub.kernel().events(&target).await.unwrap();
            if !events.is_empty() {
                break events;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    assert_eq!(events.len(), 1);
    let observed = &events[0];
    assert!(!observed.to_string().contains("PRIVATE_"));
    assert_eq!(observed["payload"]["heard_reply"], Value::Null);
    for k in ["source", "kind", "seq", "logical_time", "correlation_id"] {
        assert_eq!(observed[k], event(&source, 2)[k]);
    }
    // Authenticated router sends a router-origin inbox envelope. The original
    // Surface identity remains data, never an overridden transport sender.
    let request=env.request("hub.inbox",json!({"message":{"id":correlation(500),"sender":env.actor,
        "event":{"source":env.actor,"kind":KIND,"seq":1,"logical_time":1,"correlation_id":observed["correlation_id"],"payload":observed}}}));
    let reply = env.call(request).await;
    assert_eq!(reply["type"], "reply", "{reply}");
    let service = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    tokio::time::timeout(Duration::from_secs(2), async {
        loop {
            let records = service.lock().unwrap().records().to_vec();
            if records.iter().any(|r| {
                r["inputs"]["events"]
                    .as_array()
                    .is_some_and(|events| events.iter().any(|e| e["kind"] == "runtime.inbox"))
            }) {
                assert!(json!(records).to_string().contains("hello"));
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    })
    .await
    .unwrap();
    drop(guard);
    send(&mut surface, "event", event(&source, 3)).unwrap();
    tokio::time::sleep(Duration::from_millis(30)).await;
    assert_eq!(env.hub.kernel().events(&target).await.unwrap().len(), 1);
    assert!(
        send(&mut surface, "event", event(&source, 3)).is_err(),
        "replay rejected"
    );
}
