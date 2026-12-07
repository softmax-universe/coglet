//! Normal-library local custody composition. Real signed install, compiled guest,
//! negotiated SurfaceSessions and opaque receipt import. Browser responses and
//! authenticated peering ingress are trusted-host fixtures, NOT native enrollment,
//! a remote evidence transport, provider disclosure or the full L3 fault matrix.
#![cfg(all(feature = "private-ownership-foundation", feature = "native-engine"))]
use super::*;
use coglet_hub::work_router::{AdapterEpoch, AdapterNow};
use coglet_hub::{
    Store,
    memory_boundary::Witness,
    peering::{
        AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, PeeringLimits,
        RouteAdmissionInput,
    },
    work_router::{Ingested, WitnessPin, WorkClock, WorkLink, WorkRole},
};
use coglet_runtime::{NativeEngine, RuntimeService, SurfaceBinding, SurfaceSession, cbor, digest};
use coglet_types::browser_work::{BROWSER_PIN, BrowserBinding, INTENT_PIN, SUMMARY};
#[path = "browser_adapter_completion.rs"]
mod adapter_completion;
#[path = "browser_joined_face.rs"]
mod face;
#[path = "browser_joined_faults.rs"]
mod faults;
#[path = "browser_local_controls.rs"]
mod local_controls;
#[path = "browser_store_window_controls.rs"]
mod store_window_controls;
const INTENT: &str = include_str!("../../../../spec/catalogs/intent.catalog.v2.json");
const BROWSER: &str =
    include_str!("../../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json");
const OPS: &[&str] = &[
    "intent.assign",
    "intent.complete",
    "browser.open",
    "browser.keep",
    "browser.stopped",
];
fn clock(now: u64) -> WorkClock {
    WorkClock {
        unix_s: Some(T0),
        logical_us: Some(now),
    }
}
#[track_caller]
fn send(s: &mut SurfaceSession, kind: &str, body: Value, now: u64) {
    let status = s.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now);
    if status != 0 {
        let diagnostics: Vec<_> = std::iter::from_fn(|| s.pop()).collect();
        panic!("{kind} status {status}: {diagnostics:?}");
    }
}
fn session_with_grants(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    target: &str,
    raw: &str,
    ops: &[&str],
    grants: &[&str],
) -> SurfaceSession {
    session_with_grants_epoch(service, source, target, raw, ops, grants, 1)
}
fn session_with_grants_epoch(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    target: &str,
    raw: &str,
    ops: &[&str],
    grants: &[&str],
    epoch: u64,
) -> SurfaceSession {
    let mut s = SurfaceSession::with_service(
        SurfaceBinding::new(source.into(), vec![target.into()]).unwrap(),
        service,
    )
    .unwrap();
    send(
        &mut s,
        "hello",
        json!({"surface":source,"offer":{"versions":["0.1"]},"clock":100,"correlation_id":"a".repeat(32)}),
        100,
    );
    let a: Value = serde_json::from_str(raw).unwrap();
    let mut entries = vec![];
    let mut resources = vec![];
    for (name, res) in a["entries"].as_object().unwrap() {
        let mut e =
            json!({"name":name,"events":[],"reads":[],"actions":[],"exclusive":res,"schemas":{}});
        let mut present = false;
        for op in ops {
            let spec = &a["operations"][*op];
            if spec["entry"] != *name {
                continue;
            }
            present = true;
            let dir = match spec["direction"].as_str().unwrap() {
                "event" => "events",
                "read" => "reads",
                _ => "actions",
            };
            e[dir].as_array_mut().unwrap().push(json!(op));
            e["schemas"][*op] = spec["input"].clone();
        }
        if present || !res.as_array().unwrap().is_empty() {
            entries.push(e);
            resources.extend(res.as_array().unwrap().iter().cloned());
        }
    }
    send(
        &mut s,
        "capabilities",
        json!({"revision":1,"clock":101,"entries":entries,"correlation_id":"b".repeat(32)}),
        101,
    );
    send(
        &mut s,
        "grants",
        json!({"epoch":epoch,"entries":[{"coglet":target,"operations":grants,"resources":resources,"expires":60_000_000}],"correlation_id":"c".repeat(32)}),
        102,
    );
    s
}
fn witness(
    path: &Path,
    signer: &SecretKey,
    hub: iroh::PublicKey,
    device: iroh::PublicKey,
    method: &str,
    generation: u64,
) -> Witness {
    let target = format!("coglet:{}", signer.public());
    let authority = Authority::open(path).unwrap();
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: Some(TICKET.into()),
    };
    let grant = Grant {
        method: method.into(),
        target: Some(target.clone()),
        generation: GRANT_GEN,
        expires: T0 + 100_000,
    };
    if authority.enroll(hub, None).is_err() {
        authority.open_window(Duration::from_secs(30)).unwrap();
        let invite = authority
            .issue_invite(hub, Duration::from_secs(30), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub, Some(&invite)).unwrap();
        authority.provision_scope(hub, &scope, &grant).unwrap();
    } else {
        // The local fixture provided this exact target/method in the ORIGINAL
        // enrollment. Do not mint or expand an existing peer's authority here.
        authority
            .authorize(hub, method, Some(&target), Some(T0), GRANT_GEN)
            .unwrap();
        authority
            .authorize_scope(hub, &scope, &grant, Some(T0))
            .unwrap();
    }
    let d = Env::delegation_for(
        signer,
        &target,
        hub.to_string(),
        device.to_string(),
        generation,
        DELEGATION_EXPIRES,
        &[method],
    );
    authority
        .accept_delegation(hub, device, &target, &d, || Some(T0))
        .unwrap();
    Witness {
        hub,
        device,
        target,
        scope,
        grant,
        delegation_generation: generation,
    }
}
fn peer(store: &mut Store, link: &WorkLink) {
    store.work_router_pin_link(link).unwrap();
    let (a, b) = if link.role == WorkRole::Origin {
        (&link.local_router, &link.remote_router)
    } else {
        (&link.remote_router, &link.local_router)
    };
    store
        .peering_pin_link(&PeerLinkPin {
            household: link.household.clone(),
            local_router: link.local_router.clone(),
            remote_router: link.remote_router.clone(),
            attending: a.clone(),
        })
        .unwrap();
    for cap in ["intent.request", "intent.cancel", "intent.report"] {
        let (sender, receiver, origin, target) = if cap == "intent.report" {
            (b, a, &link.executor, &link.origin)
        } else {
            (a, b, &link.origin, &link.executor)
        };
        store
            .peering_pin_route(&PeerRoutePin {
                household: link.household.clone(),
                sender: sender.clone(),
                receiver: receiver.clone(),
                origin: origin.clone(),
                target: target.clone(),
                capability: cap.into(),
            })
            .unwrap();
        store
            .peering_pin_origin_binding(&OriginBinding {
                sender: link.remote_router.clone(),
                origin: if cap == "intent.report" {
                    link.executor.clone()
                } else {
                    link.origin.clone()
                },
                actor: link.recv_actor.clone(),
                ticket: None,
            })
            .unwrap();
        for layer in AuthorityLayer::ALL {
            store.peering_set_layer_grant(layer, cap, true).unwrap();
        }
    }
}
fn step(service: &mut RuntimeService, code: &[u8], manifest: &Value, now: u64) -> Value {
    step_granted(service, code, manifest, now, OPS)
}
fn step_granted(
    service: &mut RuntimeService,
    code: &[u8],
    manifest: &Value,
    now: u64,
    grants: &[&str],
) -> Value {
    try_step_granted(service, code, manifest, now, grants).expect("admitted ordinary wake")
}
fn try_step_granted(
    service: &mut RuntimeService,
    code: &[u8],
    manifest: &Value,
    now: u64,
    grants: &[&str],
) -> Option<Value> {
    let budgets = &manifest["budgets"];
    let mut engine =
        NativeEngine::new(code.to_vec(), budgets, 128 * 1024 * 1024, 256 * 1024).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut inputs = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]["inputs"]
        .clone();
    inputs["coglet"] = manifest["id"].clone();
    inputs["logical_time"] = json!(now);
    inputs["budgets"] = budgets.clone();
    inputs["grants"] = json!(grants);
    service.run_next(&inputs, &mut engine).unwrap()
}
fn action(result: &Value, operation: &str) -> Value {
    // Journal output is actual compiled guest output, not pre-seeded pending actions.
    let actions = result["journal"]["actions"]
        .as_array()
        .expect("step actions");
    assert_eq!(
        actions.len(),
        1,
        "operation={operation}, status={}, failure={}",
        result["journal"]["status"],
        result["journal"]["failure"]
    );
    assert_eq!(actions[0]["capability"], operation);
    actions[0].clone()
}
fn receipt(
    service: &mut RuntimeService,
    browser: &SurfaceSession,
    action: &Value,
    seq: u64,
    result: Value,
    now: u64,
) {
    let corr = action["correlation_id"].clone();
    service
        .record_surface_accept(
            browser,
            &json!({"id":action["id"],"correlation_id":corr,"accepted":true}),
            now,
        )
        .unwrap();
    service.record_surface_outcome(browser,&json!({"source":browser.surface(),"kind":"action.outcome","seq":seq,"logical_time":now+1,"correlation_id":corr,
        "payload":{"id":action["id"],"correlation_id":corr,"status":"succeeded","result":result}}),now+1).unwrap();
}
#[allow(clippy::too_many_arguments)] // Explicit original custody handles; no global fixture authority.
fn dispatch(
    store: &mut Store,
    w: &Witness,
    service: &mut RuntimeService,
    registration: &coglet_runtime::browser_work::BrowserRegistration,
    router: &SurfaceSession,
    browser: &SurfaceSession,
    request: &str,
    action: &Value,
    now: u64,
) {
    use std::{
        io::{Read, Write},
        task::Poll,
    };
    let mut attempt = store
        .work_browser_prepare_dispatch(
            w,
            request,
            action["id"].as_str().unwrap(),
            service,
            registration,
            router,
            browser,
            || clock(now),
        )
        .unwrap();
    let (mut sender, mut receiver) = std::os::unix::net::UnixStream::pair().unwrap();
    sender.set_nonblocking(true).unwrap();
    while !attempt.finished() {
        assert!(matches!(
            store
                .work_browser_poll_dispatch(
                    w,
                    service,
                    registration,
                    router,
                    browser,
                    &mut attempt,
                    || clock(now),
                    |bytes, recheck| Poll::Ready(
                        recheck().and_then(|()| sender.write(&bytes[..bytes.len().min(17)]))
                    )
                )
                .unwrap(),
            Poll::Ready(Ok(_))
        ));
    }
    let mut header = [0; 4];
    receiver.read_exact(&mut header).unwrap();
    let mut bytes = vec![0; u32::from_be_bytes(header) as usize];
    receiver.read_exact(&mut bytes).unwrap();
    let wire: Value = coglet_types::decode("surface-message", &bytes)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(wire["type"], "act");
    assert_eq!(wire["body"]["action"], *action);
    assert_eq!(wire["body"]["grant_epoch"], 1);
}
#[allow(clippy::too_many_arguments)]
fn crash_entry(
    case: &Value,
    store: &mut Store,
    path: &Path,
    w: &Witness,
    service: &mut RuntimeService,
    registration: &coglet_runtime::browser_work::BrowserRegistration,
    router: &SurfaceSession,
    browser: &SurfaceSession,
    request: &str,
    action: &Value,
    now: u64,
) {
    let frames = match case["entry"].as_str().unwrap() {
        "before" => {
            let attempt = store
                .work_browser_prepare_dispatch(
                    w,
                    request,
                    action["id"].as_str().unwrap(),
                    service,
                    registration,
                    router,
                    browser,
                    || clock(now),
                )
                .unwrap();
            drop(attempt); // driver dies before the test adapter receives bytes
            0
        }
        "after" => {
            // Real framed action consumed by the test adapter; its terminal
            // response is lost. A sender write alone is not success or an ack.
            dispatch(
                store,
                w,
                service,
                registration,
                router,
                browser,
                request,
                action,
                now,
            );
            1
        }
        other => panic!("unknown crash boundary {other}"),
    };
    assert_eq!(case["wire_frames"], frames);
    // New on-disk Store connection simulates driver recovery. No new executor,
    // forged completion, or replacement action ID is introduced.
    *store = Store::open(path).unwrap();
    assert_eq!(
        store.work_router_expire(Some(30_000_000)).unwrap(),
        vec![request]
    );
    let db = rusqlite::Connection::open(path).unwrap();
    let raw: String = db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role='executor' AND request=?1",
            [request],
            |row| row.get(0),
        )
        .unwrap();
    let terminal: Value = serde_json::from_str(&raw).unwrap();
    assert_eq!(
        terminal["status"], case["expected_status"],
        "{}",
        case["name"]
    );
    assert_eq!(terminal["summary"], "");
    assert_eq!(terminal["error"]["code"], case["expected_code"]);
    assert_eq!(terminal["error"]["retryable"], case["retryable"]);
    assert_eq!(
        terminal["error"]["details"]["effect"],
        case["expected_effect"]
    );
    store.work_browser_fence_local(request, service).unwrap();
    assert!(
        store
            .work_browser_prepare_dispatch(
                w,
                request,
                action["id"].as_str().unwrap(),
                service,
                registration,
                router,
                browser,
                || clock(now + 1)
            )
            .is_err(),
        "original ID must not repeat the browser effect after recovery"
    );
    assert!(
        service
            .browser_work_readiness(registration, router, browser, request, now + 1)
            .is_err()
    );
    let ack = service.browser_assignment_receipt(request).unwrap();
    assert_eq!(
        ack.tuple()["request"],
        request,
        "receiver receipt remains metadata only"
    );
    assert_eq!(
        db.query_row(
            "SELECT terminal FROM work_router_items WHERE role='executor' AND request=?1",
            [request],
            |row| row.get::<_, String>(0)
        )
        .unwrap(),
        raw
    );
}
async fn check_recovered_assignment(env: &mut Env, request: &str, receipt: &Value) {
    env.restart_handler().await;
    let shared = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let service = shared.lock().unwrap();
    assert_eq!(
        serde_json::to_value(service.browser_assignment_receipt(request).unwrap()).unwrap(),
        *receipt,
        "receiver tombstone survives actual runtime-owner retirement/reopen"
    );
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM from check.py; explicit local custody composition"]
async fn browser_store_authorization_highwater() {
    for stage in ["prepare", "pending", "write", "physical", "expiry"] {
        run_compiled_browser_case(Some(&json!({"clock_stage":stage}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM from check.py; explicit local custody composition"]
async fn signed_compiled_browser_joins_opaque_store_custody() {
    run_compiled_browser_case(None).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser; installed receiver clock/ack custody only"]
async fn browser_installed_receiver_clock_tests() {
    for suppressed in [false, true] {
        run_compiled_browser_case(Some(
            &json!({"phase":"receiver_clock","suppressed":suppressed}),
        ))
        .await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser consumer; ordinary Store/runtime crash boundary fixture"]
async fn compiled_browser_operation_entry_crash_cases() {
    let cases: Value = serde_json::from_str(include_str!("browser_entry_crashes.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser; retained original local delivery controls"]
async fn browser_installed_delivery_tests() {
    for phase in [
        "delivery_storage",
        "delivery_expiry",
        "delivery_receiver_expiry",
        "delivery_epoch",
        "delivery_recovery",
    ] {
        run_compiled_browser_case(Some(&json!({"phase":phase}))).await;
    }
}
/// Actual qualified Face/browser bytes and ordinary action ledgers on one
/// Store, WITHOUT fixture peering ingress or invented second router identity.
/// Browser responses and the authority enrollment remain explicit test fixtures;
/// this is not RuntimeHost activation, native effects or live provider acceptance.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled Face/browser; finite local WorkRouter topology"]
async fn browser_local_work_router_tests() {
    for control in [
        "success",
        "origin_revoke",
        "executor_revoke",
        "cancel",
        "report_fence",
        "binding_replace",
    ] {
        eprintln!("local WorkRouter control: {control}");
        run_compiled_browser_case(Some(
            &json!({"local":true,"with_face":true,"local_control":control}),
        ))
        .await;
    }
}

/// Exact selected local pair's independent signed Store windows survive to the
/// final writer guard. Transport callback is a fixture; physical gate is proved
/// separately by browser_store_windows_checked_after_physical_wait.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled Face/browser; Store final-time controls"]
async fn browser_local_store_window_tests() {
    for side in ["origin", "executor"] {
        for bound in ["grant", "scope", "delegation"] {
            run_compiled_browser_case(Some(&json!({"local":true,"with_face":true,
                "phase":"store_final_window","side":side,"bound":bound})))
            .await;
        }
    }
}

/// IntentWorkAdmissionTests: actual signed compiled artifact, negotiated full
/// capabilities and independently withheld per-operation grants.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM; portable joined admission gate"]
async fn browser_intent_work_admission_tests() {
    let cases: Value = serde_json::from_str(include_str!("browser_admission_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
/// IntentWorkReceiptTests: the compiled consumer supplies the original actions;
/// late authenticated operation outcomes remain audit-only after unknown expiry.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires COGLET_BROWSER_WORK_WASM; portable joined receipt gate"]
async fn browser_intent_work_receipt_tests() {
    let cases: Value = serde_json::from_str(include_str!("browser_receipt_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
/// FaceIntentReportTests at the portable compiled Face + browser-work boundary.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires qualified compiled browser-work AND Face; not native/provider proof"]
async fn browser_face_intent_report_tests() {
    run_compiled_browser_case(Some(&json!({"with_face":true}))).await;
    run_compiled_browser_case(Some(
        &json!({"with_face":true,"face_mode":"generic-report"}),
    ))
    .await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both compiled consumers; original report delivery currency only"]
async fn browser_installed_report_delivery_tests() {
    for mode in ["delivery-report-expiry", "delivery-report-epoch"] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
/// FaceAsyncAcknowledgementTests: actual execution finishes while Face waits;
/// its original timer wins before receiver delivery, with no started result or
/// replacement success from the later authenticated joined outcome.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable timeout gate"]
async fn browser_face_async_acknowledgement_tests() {
    let cases: Value =
        serde_json::from_str(include_str!("browser_face_lifecycle_cases.json")).unwrap();
    for case in cases.as_array().unwrap() {
        let mode = case["mode"].as_str().unwrap();
        eprintln!("portable Face lifecycle case: {mode}");
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable duck barge writer gate"]
async fn browser_face_barge_writer_tests() {
    run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":"fence-barge"}))).await;
}
/// FaceUnavailableWorkTests: even a registered installed browser consumer and
/// grants cannot activate default Face do without its explicit trusted config.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable unavailable gate"]
async fn browser_face_unavailable_work_tests() {
    for mode in [
        "unavailable",
        "missing-catalog",
        "missing-consumer",
        "missing-grant",
        "lost-link",
    ] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode,"missing_grant":if mode == "missing-grant" {Some("browser.keep")} else {None}}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable origin restart gate"]
async fn browser_face_permission_release_tests() {
    for mode in ["denied-before-write", "denied-after-deadline"] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires both qualified compiled consumers; portable origin restart gate"]
async fn browser_face_origin_restart_tests() {
    for mode in ["restart-unprepared", "restart-prepared"] {
        run_compiled_browser_case(Some(&json!({"with_face":true,"face_mode":mode}))).await;
    }
}
// Clippy conservatively keeps the guard in the async frame despite the explicit
// drop(service)/drop(shared) on EVERY recovery branch below. The compiled owner
// recovery probes require the last Arc and actual WAL flock to be released, so
// retaining any guard causes those tests to fail rather than masking a deadlock.
#[expect(
    clippy::await_holding_lock,
    reason = "all recovery awaits follow explicit guard and coordinator retirement"
)]
async fn run_compiled_browser_case(fault: Option<&Value>) {
    // Device Session budgets are per authenticated peer, process-wide, and
    // survive fixture retirement. Each case needs its own signing identities.
    static NEXT: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(180);
    let seed = NEXT.fetch_add(1, Ordering::SeqCst);
    assert!(
        seed >= 180,
        "bounded fixture signing-identity space exhausted"
    );
    let code = std::fs::read(
        std::env::var_os("COGLET_BROWSER_WORK_WASM").expect("compiled artifact required"),
    )
    .unwrap();
    let with_face = fault.is_some_and(|c| c["with_face"] == true);
    let local = fault.is_some_and(|c| c["local"] == true);
    let origin_fixture_key = if with_face {
        key(seed - 120, 3)
    } else {
        key(seed, 6)
    };
    let options = Options {
        additional_grants: if local {
            vec![Grant {
                method: "hub.inbox".into(),
                target: Some(format!("coglet:{}", origin_fixture_key.public())),
                generation: GRANT_GEN,
                expires: T0 + 100_000,
            }]
        } else {
            vec![]
        },
        ..Options::default()
    };
    let mut env = Env::new(seed, options).await.unwrap();
    let face_mode = fault
        .and_then(|c| c["face_mode"].as_str())
        .unwrap_or("report");
    let face_seed = seed - 120;
    let owner_key = if with_face {
        key(face_seed, 3)
    } else {
        key(seed, 6)
    };
    let owner = format!("coglet:{}", owner_key.public());
    let source = format!("surface:{}", key(seed, 5).public());
    let pin = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: env.coglet.clone(),
        wasm_sha256: digest(&code),
        browser_adapter: format!("surface:{}", key(seed, 4).public()),
        intent_catalog_sha256: INTENT_PIN.into(),
        browser_catalog_sha256: BROWSER_PIN.into(),
        generation: 1,
    };
    env.config.targets.get_mut(&env.coglet).unwrap().trusted_extension_catalog=Some(serde_json::from_value(json!({"json":INTENT,"sha256":INTENT_PIN,"additional":[{"json":BROWSER,"sha256":BROWSER_PIN}]})).unwrap());
    env.config.catalog = json!([{"events":["intent.assign","browser.stopped"],"reads":[],"actions":["browser.open","browser.keep","intent.complete"],"exclusive":[]}]);
    env.config.grants = json!({"coglet":env.coglet,"operations":OPS,"resources":[]});
    env.restart_handler().await;
    let config=serde_json::to_vec(&json!({"binding":pin,"router_source":source,"owner":owner,"origins":["https://example.com"]})).unwrap();
    let manifest = json!({"version":"1.0","id":env.coglet,"subscriptions":["intent.assign","browser.stopped"],"required_capabilities":["browser.open","browser.keep","intent.complete"],"exclusive_outputs":[],"budgets":{"compute":1_000_000_000,"compute_mode":native_compute_mode(),"memory_pages":1024,"wall_time_us":20_000_000,"max_events":16,"host_bytes":64_000_000}});
    let patch = env.bundle_code(
        1,
        None,
        &[("browser-work/config.json", &config)],
        &code,
        &manifest,
    );
    let pushed = env.push(&patch).await;
    assert_eq!(pushed["result"]["state"], "applied", "{pushed}");
    let installed = env.install(&patch.initial, &env.delegation()).await;
    assert_eq!(installed["result"]["state"], "applied", "{installed}");
    let registration = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&pin)
        .await
        .unwrap();
    let mut changed_registrations = Vec::new();
    if fault.is_none() {
        for field in [
            "browser_executor",
            "wasm_sha256",
            "browser_adapter",
            "intent_catalog_sha256",
            "browser_catalog_sha256",
            "generation",
        ] {
            let mut changed = serde_json::to_value(&pin).unwrap();
            changed[field] = match field {
                "browser_executor" => json!(owner),
                "browser_adapter" => json!(source),
                "generation" => json!(2),
                _ => json!("0".repeat(64)),
            };
            let changed: BrowserBinding = serde_json::from_value(changed).unwrap();
            match env
                .handler
                .as_ref()
                .unwrap()
                .authenticate_browser_registration(&changed)
                .await
            {
                Ok(registration) => changed_registrations.push(registration),
                Err(_) => assert!(
                    matches!(
                        field,
                        "browser_executor"
                            | "wasm_sha256"
                            | "intent_catalog_sha256"
                            | "browser_catalog_sha256"
                    ),
                    "unexpected auth rejection for {field}"
                ),
            }
        }
    }
    let shared = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let omitted = fault.and_then(|c| c["missing_grant"].as_str());
    let router_grants: Vec<_> = ["intent.assign", "intent.complete"]
        .into_iter()
        .filter(|op| Some(*op) != omitted)
        .collect();
    let browser_grants: Vec<_> = ["browser.open", "browser.keep", "browser.stopped"]
        .into_iter()
        .filter(|op| Some(*op) != omitted)
        .collect();
    let router = session_with_grants(
        shared.clone(),
        &source,
        &env.coglet,
        INTENT,
        &["intent.assign", "intent.complete"],
        &router_grants,
    );
    let mut browser = session_with_grants(
        shared.clone(),
        &pin.browser_adapter,
        &env.coglet,
        BROWSER,
        &["browser.open", "browser.keep", "browser.stopped"],
        &browser_grants,
    );
    let mut face_origin = if with_face {
        Some(face::FaceOrigin::new(&pin, face_seed, face_mode).await)
    } else {
        None
    };
    if with_face && matches!(face_mode, "unavailable" | "missing-catalog") {
        assert_eq!(
            face_origin.as_ref().unwrap().request_action["capability"],
            "speech.work_result"
        );
        return; // Compiled Face refused before creating any WorkRouter request.
    }
    if with_face && face_mode == "restart-unprepared" {
        face_origin.take().unwrap().check_origin_restart(None).await;
        return;
    }
    let path_b = env.root.join("authority.sqlite");
    let mut b = Store::open(&path_b).unwrap();
    // Existing signed hub.start delegation and provisioned scope, not a role hash.
    let wb = Witness {
        hub: env.hub.id(),
        device: env.endpoint.id(),
        target: env.coglet.clone(),
        scope: Scope {
            actor: env.actor.clone(),
            ticket: Some(TICKET.into()),
        },
        grant: Grant {
            method: "hub.start".into(),
            target: Some(env.coglet.clone()),
            generation: GRANT_GEN,
            expires: T0 + 100_000,
        },
        delegation_generation: DELEGATION_GEN,
    };
    let hub_a = if local {
        env.hub.id()
    } else {
        key(seed, 7).public()
    };
    let path_a = if local {
        path_b.clone()
    } else {
        env.root.join("origin.sqlite")
    };
    let wa = witness(
        &path_a,
        &owner_key,
        hub_a,
        if local {
            env.endpoint.id()
        } else {
            key(seed, 8).public()
        },
        "hub.inbox",
        DELEGATION_GEN,
    );
    let mut a = Store::open(&path_a).unwrap();
    let la = WorkLink {
        role: WorkRole::Origin,
        household: "7".repeat(32),
        local_router: format!("hub:{hub_a}"),
        remote_router: env.actor.clone(),
        origin: owner.clone(),
        owner: owner.clone(),
        executor: env.coglet.clone(),
        send_actor: "a1".repeat(32),
        send_ticket: None,
        recv_actor: "b2".repeat(32),
        recv_ticket: None,
        private: None,
        clock_offset: 0,
        witness: WitnessPin::of(&wa),
    };
    let lb = WorkLink {
        role: WorkRole::Executor,
        local_router: la.remote_router.clone(),
        remote_router: la.local_router.clone(),
        send_actor: la.recv_actor.clone(),
        recv_actor: la.send_actor.clone(),
        witness: WitnessPin::of(&wb),
        ..la.clone()
    };
    let (la, lb) = if local {
        local_controls::pin_storage(&mut a, &path_a, &la.household, &wa, &wb, &registration);
        let (o, e) = a
            .work_browser_pin_local_pair(&la.household, &wa, &wb, &registration, &clock(110))
            .unwrap();
        assert!(
            a.work_router_pin_link(&o).is_err(),
            "ordinary remote link pinning still refuses self routes"
        );
        assert_eq!(a.peering_inbox_len().unwrap(), 0);
        (o, e)
    } else {
        peer(&mut a, &la);
        peer(&mut b, &lb);
        (la, lb)
    };
    if !local && face_mode != "missing-consumer" {
        a.work_browser_pin_registration(&la, &wa, &registration, &clock(110))
            .unwrap();
    }
    // Receiver pin is deliberately withheld until the negative route control.
    let request = json!({"request":"1".repeat(32),"owner":owner,"executor":env.coglet,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":30_000_000,"kind":"do","app":"browser","text":"open https://example.com/"});
    let mut request = face_origin
        .as_ref()
        .map_or(request, |f| f.request_action["args"].clone());
    // Expire work while the separately granted adapter link is still live.
    if fault.is_some_and(|c| c["phase"] == "late_keep") {
        request["deadline"] = json!(1000);
    }
    let id = request["request"].as_str().unwrap();
    let correlation = face_origin
        .as_ref()
        .map_or(id, |f| f.request_action["correlation_id"].as_str().unwrap());
    if face_mode == "missing-consumer" {
        assert!(
            a.work_router_admit_request(&wa, &request, &clock(110))
                .is_err()
        );
        assert!(
            shared
                .lock()
                .unwrap()
                .browser_assignment_receipt(id)
                .is_err()
        );
        // Test WorkRouter adapter maps absent installed registration honestly;
        // it does not manufacture an intent.complete or executor success.
        face_origin
            .as_mut()
            .unwrap()
            .check_admission_failure("unavailable");
        return;
    }
    // Use the ordinary retained adapter action, preserving the actual compiled
    // Face correlation when present. The no-Face branch is explicitly a trusted
    // adapter fixture, not an assertion of provider/runtime ingress provenance.
    let origin_surface = face_origin
        .as_ref()
        .map(|f| f.router.surface().to_owned())
        .unwrap_or_else(|| format!("surface:{}", key(seed, 9).public()));
    a.work_adapter_pin_epoch(&coglet_hub::work_router::AdapterEpoch {
        surface: origin_surface.clone(),
        role: WorkRole::Origin,
        coglet: owner.clone(),
        grant_epoch: 1,
        expires_us: 60_000_000,
        witness: WitnessPin::of(&wa),
    })
    .unwrap();
    let request_action = face_origin.as_ref().map(|f| f.request_action.clone()).unwrap_or_else(||
        json!({"id":id,"coglet":owner,"capability":"intent.request","args":request,"deadline":request["deadline"],"correlation_id":correlation}));
    let admitted = a
        .work_adapter_act(
            &origin_surface,
            &wa,
            &json!({"grant_epoch":1,"action":request_action}),
            &coglet_hub::work_router::AdapterNow {
                adapter_us: Some(110),
                work: clock(110),
            },
        )
        .unwrap();
    assert!(admitted.accepted, "{admitted:?}");
    let route = json!({"method":"peer.route","correlation_id":id,"household":la.household,"sender":la.local_router,"receiver":la.remote_router,"origin":la.origin,"target":la.executor,"actor":la.send_actor,"capability":"intent.request","deadline":request["deadline"],"payload":request});
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: la.local_router.clone(),
        local_router_hub: la.remote_router.clone(),
        authority_current: true,
        receiver_logical_now: Some(110),
        limits: PeeringLimits::default(),
    };
    if local {
        local_controls::request_storage(&mut a, &path_a, &wa, id);
        let receipt = a.work_browser_local_admit(&wa, id, &clock(110)).unwrap();
        assert_eq!(receipt.state, "claimed");
        assert_eq!(
            b.work_router_state(WorkRole::Executor, id)
                .unwrap()
                .as_deref(),
            Some("claimed")
        );
        let historical = b.work_browser_local_admit(&wa, id, &clock(110)).unwrap();
        assert_eq!(historical, receipt);
        assert!(
            a.work_router_begin_dispatch(
                WorkRole::Origin,
                id,
                coglet_hub::work_router::MsgKind::Request,
                true,
                Some(0),
                true,
                &clock(110)
            )
            .is_err()
        );
        assert_eq!(a.peering_inbox_len().unwrap(), 0);
    } else {
        // Authenticated ingress fixture: real route admission and inbox claim, but
        // no claim that this direct local call exercises a remote transport.
        assert!(
            coglet_hub::peering::validate_capability_payload("intent.request", &request).is_err(),
            "public legacy validator must not upgrade from payload kind"
        );
        assert!(
            b.peering_admit_route(&input, &route).is_err(),
            "receiver needs its own authenticated installation pin"
        );
        assert_eq!(b.peering_inbox_len().unwrap(), 0);
        let prepared = a
            .peering_prepare_outbound_route(true, route.clone(), Some(0))
            .unwrap();
        assert_eq!(prepared.request, route);
        a.work_router_begin_dispatch(
            WorkRole::Origin,
            id,
            coglet_hub::work_router::MsgKind::Request,
            true,
            Some(0),
            true,
            &clock(110),
        )
        .unwrap()
        .unwrap();
        b.work_browser_pin_registration(&lb, &wb, &registration, &clock(110))
            .unwrap();
        let original_pin = a.work_browser_request_pin(&wa, id, &clock(110)).unwrap();
        b.work_browser_pin_origin_request(&lb, &wb, &original_pin, &clock(110))
            .unwrap();
        assert_eq!(
            b.peering_admit_route(
                &RouteAdmissionInput {
                    mutual_enrollment: true,
                    transport_peer_hub: la.local_router.clone(),
                    local_router_hub: la.remote_router.clone(),
                    authority_current: true,
                    receiver_logical_now: Some(110),
                    limits: PeeringLimits::default()
                },
                &route
            )
            .unwrap()["method"],
            "peer.accepted"
        );
        assert_eq!(
            b.work_router_ingest_inbox(true).unwrap(),
            Ingested::Request(id.into())
        );
    }
    if local && fault.is_some_and(|c| c["local_control"] == "binding_replace") {
        let mut next = pin.clone();
        next.generation += 1;
        let next_registration = env
            .handler
            .as_ref()
            .unwrap()
            .authenticate_browser_registration(&next)
            .await
            .unwrap();
        let (next_o, next_e) = a
            .work_browser_pin_local_pair(&la.household, &wa, &wb, &next_registration, &clock(111))
            .unwrap();
        assert_eq!(next_o, la);
        assert_eq!(next_e, lb);
        assert!(a.work_router_cancel_flag(WorkRole::Origin, id).unwrap());
        assert!(b.work_router_cancel_flag(WorkRole::Executor, id).unwrap());
        assert!(
            a.work_browser_request_pin(&wa, id, &clock(112)).is_err(),
            "old generation cannot retarget"
        );
        let db = rusqlite::Connection::open(&path_a).unwrap();
        let heads: i64 = db
            .query_row(
                "SELECT COUNT(*) FROM work_browser_heads WHERE generation='2' AND active=1",
                [],
                |r| r.get(0),
            )
            .unwrap();
        assert_eq!(heads, 2, "both replacement heads commit together");
        assert!(
            shared
                .lock()
                .unwrap()
                .browser_assignment_receipt(id)
                .is_err()
        );
        return;
    }
    {
        let mut service = shared.lock().unwrap();
        service.managed_start().unwrap();
        service
            .install_browser_work_boundary(&registration)
            .unwrap();
        for changed in &changed_registrations {
            assert!(
                service
                    .browser_execution_readiness(changed, &router, &browser, 120)
                    .is_err(),
                "a real installed principal/artifact does not permit an inexact adapter/catalog/generation binding"
            );
        }
        assert!(
            b.work_router_assign_for(&wb, id, true, &clock(120))
                .is_err(),
            "generic assignment cannot bypass runtime readiness"
        );
        if omitted.is_some() {
            assert!(
                service
                    .browser_execution_readiness(&registration, &router, &browser, 120)
                    .is_err(),
                "each operation needs its own grant"
            );
            assert!(
                b.work_browser_assign_for(&wb, id, true, || Ok((
                    clock(120),
                    service
                        .browser_execution_readiness(&registration, &router, &browser, 120)
                        .map_err(|_| coglet_hub::Error::Denied)?
                )))
                .is_err()
            );
            assert!(service.browser_assignment_receipt(id).is_err());
            assert_eq!(
                b.work_router_state(WorkRole::Executor, id)
                    .unwrap()
                    .as_deref(),
                Some("claimed")
            );
            if face_mode == "missing-grant" {
                drop(service);
                face_origin
                    .as_mut()
                    .unwrap()
                    .check_admission_failure("permission_denied");
            }
            return;
        }
        if local {
            if let Some(control) = fault.and_then(|c| c["local_control"].as_str()) {
                if matches!(control, "origin_revoke" | "executor_revoke" | "cancel") {
                    if control == "cancel" {
                        // No runtime assignment was admitted yet, so there is
                        // no browser publication to retire. This control proves
                        // the ordinary cancel prevents later assignment only.
                        assert!(service.browser_assignment_receipt(id).is_err());
                        let mut cancel = request.clone();
                        for key in ["kind", "app", "text"] {
                            cancel.as_object_mut().unwrap().remove(key);
                        }
                        let cancel_act = json!({"grant_epoch":1,"action":{"id":"ed".repeat(16),
                            "coglet":owner,"capability":"intent.cancel","args":cancel,
                            "deadline":30_000_000,"correlation_id":correlation}});
                        assert!(
                            a.work_adapter_act(
                                &origin_surface,
                                &wa,
                                &cancel_act,
                                &AdapterNow {
                                    adapter_us: Some(120),
                                    work: clock(120)
                                }
                            )
                            .unwrap()
                            .accepted
                        );
                        assert!(a.work_router_cancel_flag(WorkRole::Origin, id).unwrap());
                        assert!(b.work_router_cancel_flag(WorkRole::Executor, id).unwrap());
                    } else {
                        // Authority removal uses a separate actual SQLite
                        // connection. No cached startup registration is a lease.
                        let db = rusqlite::Connection::open(&path_a).unwrap();
                        let target = if control == "origin_revoke" {
                            &wa.target
                        } else {
                            &wb.target
                        };
                        assert_eq!(db.execute("DELETE FROM proto_grants WHERE peer=?1 AND target=?2 AND method=?3",
                            rusqlite::params![wa.hub.to_string(),target,if control=="origin_revoke" {"hub.inbox"} else {"hub.start"}]).unwrap(),1);
                        if control == "executor_revoke" {
                            // A failing local pair is NOT global Witness policy.
                            let remote = WorkLink {
                                remote_router: format!("hub:{}", key(seed, 10).public()),
                                executor: format!("coglet:{}", key(seed, 11).public()),
                                ..la.clone()
                            };
                            a.work_router_pin_link(&remote).unwrap();
                            let mut unrelated = request.clone();
                            unrelated["request"] = json!("ef".repeat(16));
                            unrelated["executor"] = json!(remote.executor);
                            unrelated["kind"] = json!("ask");
                            unrelated.as_object_mut().unwrap().remove("app");
                            a.work_router_admit_request(&wa, &unrelated, &clock(120))
                                .unwrap();
                            let mut unrelated_cancel = unrelated;
                            for key in ["kind", "text"] {
                                unrelated_cancel.as_object_mut().unwrap().remove(key);
                            }
                            a.work_router_cancel(&wa, &unrelated_cancel, &clock(120))
                                .unwrap();
                        }
                    }
                    assert!(
                        b.work_browser_assign_for(&wb, id, true, || Ok((
                            clock(120),
                            service
                                .browser_execution_readiness(&registration, &router, &browser, 120)
                                .map_err(|_| coglet_hub::Error::Denied)?
                        )))
                        .is_err()
                    );
                    assert!(service.browser_assignment_receipt(id).is_err());
                    return;
                }
            }
        }
        let assigned = b
            .work_browser_assign_for(&wb, id, true, || {
                Ok((
                    clock(120),
                    service
                        .browser_execution_readiness(&registration, &router, &browser, 120)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            })
            .unwrap();
        let epoch_pin = AdapterEpoch {
            surface: source.clone(),
            role: WorkRole::Executor,
            coglet: env.coglet.clone(),
            grant_epoch: 1,
            expires_us: 60_000_000,
            witness: WitnessPin::of(&wb),
        };
        let delivery_case = fault.is_some_and(|f| {
            f["phase"]
                .as_str()
                .is_some_and(|p| p.starts_with("delivery_"))
        });
        let event = if fault.is_none() || delivery_case {
            b.work_adapter_pin_epoch(&epoch_pin).unwrap();
            let now = AdapterNow {
                adapter_us: Some(120),
                work: clock(120),
            };
            let db = rusqlite::Connection::open(&path_b).unwrap();
            if fault.is_some_and(|f| f["phase"] == "delivery_storage") {
                for table in ["work_browser_deliveries", "audit"] {
                    db.execute_batch(&format!("CREATE TRIGGER suppress_delivery BEFORE INSERT ON {table} BEGIN SELECT RAISE(IGNORE); END;")).unwrap();
                    assert!(
                        b.work_browser_retain_delivery(WorkRole::Executor, &wb, id, &router, &now)
                            .is_err()
                    );
                    assert!(
                        b.work_browser_delivery(WorkRole::Executor, id)
                            .unwrap()
                            .is_none()
                    );
                    let seq: i64 = db
                        .query_row(
                            "SELECT source_seq FROM work_adapter_surfaces WHERE surface=?1",
                            [&source],
                            |r| r.get(0),
                        )
                        .unwrap();
                    assert_eq!(seq, 0, "failed custody must roll back the sequence");
                    assert!(service.browser_assignment_receipt(id).is_err());
                    db.execute_batch("DROP TRIGGER suppress_delivery").unwrap();
                }
            }
            let event = b
                .work_browser_retain_delivery(WorkRole::Executor, &wb, id, &router, &now)
                .unwrap();
            assert_eq!(event["payload"], assigned);
            assert_eq!(event["correlation_id"], correlation);
            assert_eq!(event["seq"], 1);
            assert_eq!(
                b.work_browser_retain_delivery(WorkRole::Executor, &wb, id, &router, &now)
                    .unwrap(),
                event
            );
            let next = b.work_adapter_reserve_seq(&source, 1).unwrap();
            assert_eq!(next, 2, "identical retain cannot consume another sequence");
            b = Store::open(&path_b).unwrap();
            assert_eq!(
                b.work_browser_delivery(WorkRole::Executor, id)
                    .unwrap()
                    .unwrap(),
                event
            );
            event
        } else {
            json!({"source":source,"kind":"intent.assign","seq":1,"logical_time":120,"payload":assigned,"correlation_id":correlation})
        };
        assert!(
            service.browser_assignment_receipt(id).is_err(),
            "sender assignment transition is not a receiver acknowledgement"
        );
        if fault.is_none() {
            for field in ["owner", "executor", "turn", "call", "epoch", "deadline"] {
                let mut wrong = event.clone();
                wrong["payload"][field] = match field {
                    "owner" => json!(env.coglet),
                    "executor" => json!(owner),
                    "epoch" => json!(0),
                    "deadline" => json!(119),
                    _ => json!("0".repeat(32)),
                };
                // turn/call are source-owned tuple choices; use the same Store
                // assignment but a conflicting retry AFTER the positive control.
                if !matches!(field, "turn" | "call") {
                    assert!(
                        service
                            .admit_browser_work(&registration, &router, &browser, &wrong, 120)
                            .is_err()
                    );
                    assert!(service.browser_assignment_receipt(id).is_err());
                }
            }
            let mut wrong_source = event.clone();
            wrong_source["source"] = json!(pin.browser_adapter);
            assert!(
                service
                    .admit_browser_work(&registration, &router, &browser, &wrong_source, 120)
                    .is_err()
            );
        }
        // Independent explicit fixture consent; installation/config grants none.
        service
            .provision_browser_private_execution(&registration, &router, &browser, &event, 120)
            .unwrap();
        if delivery_case {
            let phase = fault.unwrap()["phase"].as_str().unwrap();
            eprintln!("retained receiver delivery control: {phase}");
            if phase == "delivery_epoch" {
                b.work_adapter_pin_epoch(&AdapterEpoch {
                    grant_epoch: 2,
                    ..epoch_pin.clone()
                })
                .unwrap();
            }
            let receiver = (&*service as *const RuntimeService) as usize;
            let mut observations = 0;
            let attempt = b.work_browser_deliver_assignment_current(
                &wb,
                id,
                &registration,
                &mut service,
                &router,
                &browser,
                |actual| {
                    assert_eq!(
                        (actual as *const RuntimeService) as usize,
                        receiver,
                        "fresh observer receives the actual borrowed receiver"
                    );
                    observations += 1;
                    AdapterNow {
                        adapter_us: Some(if phase == "delivery_expiry" {
                            60_000_000
                        } else {
                            120
                        }),
                        // The event was already retained above: first sample is
                        // receiver preflight, SECOND is the final entry sample.
                        work: clock(
                            if phase == "delivery_receiver_expiry" && observations >= 2 {
                                request["deadline"].as_u64().unwrap()
                            } else {
                                120
                            },
                        ),
                    }
                },
            );
            if matches!(
                phase,
                "delivery_epoch" | "delivery_expiry" | "delivery_receiver_expiry"
            ) {
                assert!(attempt.is_err());
                assert!(
                    service.browser_assignment_receipt(id).is_err(),
                    "current delivery epoch/expiry checked at receiver entry"
                );
                return;
            }
            let receipt = attempt.unwrap();
            let encoded = serde_json::to_value(&receipt).unwrap();
            b.work_adapter_pin_epoch(&AdapterEpoch {
                grant_epoch: 2,
                ..epoch_pin
            })
            .unwrap();
            service.revoke_browser_private_execution(id).unwrap();
            // The retained original receipt, not current execution, resolves an
            // ack retry. This branch must not try to admit a fenced event again.
            let recovered = b
                .work_browser_deliver_assignment(
                    &wb,
                    id,
                    &registration,
                    &mut service,
                    &router,
                    &browser,
                    || AdapterNow {
                        adapter_us: None,
                        work: clock(121),
                    },
                )
                .unwrap();
            assert_eq!(serde_json::to_value(recovered).unwrap(), encoded);
            assert_eq!(
                b.work_browser_delivery(WorkRole::Executor, id)
                    .unwrap()
                    .unwrap(),
                event
            );
            return;
        }
        if fault.is_some_and(|c| c["phase"] == "receiver_clock") {
            let db = rusqlite::Connection::open(&path_b).unwrap();
            let suppressed = fault.unwrap()["suppressed"] == true;
            if suppressed {
                db.execute_batch("CREATE TRIGGER suppress_join_ack BEFORE INSERT ON work_browser_assignment_acks BEGIN SELECT RAISE(IGNORE); END;").unwrap();
            }
            let mut samples = 0;
            assert!(
                b.work_browser_receive_assignment(
                    &wb,
                    &registration,
                    &mut service,
                    &router,
                    &browser,
                    &event,
                    || {
                        samples += 1;
                        WorkClock {
                            unix_s: Some(if samples == 3 && !suppressed {
                                T0
                            } else {
                                T0 + 1
                            }),
                            logical_us: Some(120),
                        }
                    },
                )
                .is_err()
            );
            assert_eq!(samples, 3);
            assert!(service.browser_assignment_receipt(id).is_ok());
            assert!(!b.work_browser_assignment_acknowledged(id).unwrap());
            if suppressed {
                db.execute_batch("DROP TRIGGER suppress_join_ack").unwrap();
            }
            // Actual receiver admission must retain the larger authorization
            // clock even when sender ack was lost or its sample rolled back.
            b = Store::open(&path_b).unwrap();
            assert!(
                b.work_browser_reconcile_assignment_receiver(&wb, &service, id, &clock(120))
                    .is_err()
            );
            b.work_browser_reconcile_assignment_receiver(
                &wb,
                &service,
                id,
                &WorkClock {
                    unix_s: Some(T0 + 1),
                    logical_us: Some(120),
                },
            )
            .unwrap();
            assert!(b.work_browser_assignment_acknowledged(id).unwrap());
            return;
        }
        if fault.is_none() {
            // Production local receiver join: an acknowledgement storage fault
            // cannot erase actual receiver admission or authorize redispatch.
            let ack_db = rusqlite::Connection::open(&path_b).unwrap();
            ack_db.execute_batch("CREATE TRIGGER suppress_join_ack BEFORE INSERT ON work_browser_assignment_acks BEGIN SELECT RAISE(IGNORE); END;").unwrap();
            assert!(
                b.work_browser_deliver_assignment(
                    &wb,
                    id,
                    &registration,
                    &mut service,
                    &router,
                    &browser,
                    || AdapterNow {
                        adapter_us: Some(120),
                        work: clock(120)
                    },
                )
                .is_err()
            );
            assert!(service.browser_assignment_receipt(id).is_ok());
            assert!(!b.work_browser_assignment_acknowledged(id).unwrap());
            ack_db
                .execute_batch("DROP TRIGGER suppress_join_ack")
                .unwrap();
        } else {
            service
                .admit_browser_work(&registration, &router, &browser, &event, 120)
                .unwrap();
        }
        let ack = service.browser_assignment_receipt(id).unwrap();
        assert_eq!(ack.binding(), &pin);
        assert_eq!(ack.event_sha256(), digest(&cbor(&event).unwrap()));
        assert_eq!(ack.request_digest(), digest(&cbor(&request).unwrap()));
        assert_eq!(ack.correlation(), correlation);
        assert_eq!(ack.source(), source);
        assert_eq!(ack.grant_epoch(), 1);
        assert_eq!(ack.revision(), patch.tip);
        assert_eq!(ack.tuple().as_object().unwrap().len(), 7);
        for field in [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ] {
            assert_eq!(ack.tuple()[field], request[field]);
        }
        assert!(!serde_json::to_string(&ack).unwrap().contains("https://"));
        assert!(!b.work_browser_assignment_acknowledged(id).unwrap());
        let ack_db = rusqlite::Connection::open(&path_b).unwrap();
        for target in ["work_browser_assignment_acks", "audit"] {
            ack_db.execute_batch(&format!("CREATE TRIGGER suppress_receiver_ack BEFORE INSERT ON {target} BEGIN SELECT RAISE(IGNORE); END;")).unwrap();
            assert!(
                b.work_browser_ack_assignment(&wb, &ack, &clock(120))
                    .is_err(),
                "suppressed {target} write is not a receiver ack"
            );
            assert!(
                !b.work_browser_assignment_acknowledged(id).unwrap(),
                "ack/audit must roll back together"
            );
            ack_db
                .execute_batch("DROP TRIGGER suppress_receiver_ack")
                .unwrap();
        }
        b.work_browser_reconcile_assignment_receiver(&wb, &service, id, &clock(120))
            .unwrap();
        assert!(b.work_browser_assignment_acknowledged(id).unwrap());
        b = Store::open(&path_b).unwrap();
        assert!(
            b.work_browser_assignment_acknowledged(id).unwrap(),
            "sender acknowledgement survives restart"
        );
        b.work_browser_ack_assignment(&wb, &ack, &clock(120))
            .unwrap();
        if fault.is_none() {
            let recovered = b
                .work_browser_receive_assignment(
                    &wb,
                    &registration,
                    &mut service,
                    &router,
                    &browser,
                    &event,
                    || clock(120),
                )
                .unwrap();
            assert_eq!(recovered.event_sha256(), ack.event_sha256());
            let mut replacement_event = event.clone();
            replacement_event["seq"] = json!(2);
            assert!(
                b.work_browser_receive_assignment(
                    &wb,
                    &registration,
                    &mut service,
                    &router,
                    &browser,
                    &replacement_event,
                    || clock(120),
                )
                .is_err()
            );
        }
        service
            .admit_browser_work(&registration, &router, &browser, &event, 121)
            .unwrap();
        for field in ["turn", "call", "epoch", "deadline"] {
            let mut wrong = event.clone();
            wrong["payload"][field] = match field {
                "epoch" => json!(2),
                "deadline" => json!(29_000_000),
                _ => json!("0".repeat(32)),
            };
            assert!(
                service
                    .admit_browser_work(&registration, &router, &browser, &wrong, 122)
                    .is_err(),
                "original-ID reuse with changed {field}"
            );
        }
        let mut conflicting = event.clone();
        conflicting["payload"]["text"] = json!("open https://example.com/other");
        assert!(
            service
                .admit_browser_work(&registration, &router, &browser, &conflicting, 122)
                .is_err()
        );
        let opened = action(&step(&mut service, &code, &manifest, 130), "browser.open");
        if let Some(case) = fault.filter(|case| case["operation"] == "browser.open") {
            crash_entry(
                case,
                &mut b,
                &path_b,
                &wb,
                &mut service,
                &registration,
                &router,
                &browser,
                id,
                &opened,
                140,
            );
            let ack = serde_json::to_value(&ack).unwrap();
            drop(service);
            drop(router);
            drop(browser);
            drop(shared);
            check_recovered_assignment(&mut env, id, &ack).await;
            return;
        }
        if let Some(case) = fault.filter(|c| c["phase"] == "store_final_window") {
            assert!(local);
            let signer = if case["side"] == "origin" {
                &owner_key
            } else {
                &env.coglet_key
            };
            store_window_controls::check(
                case,
                &path_b,
                &wa,
                &wb,
                signer,
                &mut b,
                &mut service,
                &registration,
                &router,
                &browser,
                id,
                &opened,
            );
            return;
        }
        dispatch(
            &mut b,
            &wb,
            &mut service,
            &registration,
            &router,
            &browser,
            id,
            &opened,
            140,
        );
        receipt(
            &mut service,
            &browser,
            &opened,
            1,
            json!({"tab_id":9,"nav_seq":1,"url":"https://example.com/redirect?q=CANARY","title":"PRIVATE_CANARY","nodes":[],"truncated":false}),
            150,
        );
        let kept = action(&step(&mut service, &code, &manifest, 160), "browser.keep");
        if let Some(stage) = fault.and_then(|f| f["clock_stage"].as_str()) {
            use std::{io::Write, task::Poll};
            let sample = |seconds| WorkClock {
                unix_s: Some(T0 + seconds),
                logical_us: Some(170),
            };
            let mut attempt = b
                .work_browser_prepare_dispatch(
                    &wb,
                    id,
                    kept["id"].as_str().unwrap(),
                    &mut service,
                    &registration,
                    &router,
                    &browser,
                    || sample(if stage == "prepare" { 5 } else { 0 }),
                )
                .unwrap();
            let (mut sender, _receiver) = std::os::unix::net::UnixStream::pair().unwrap();
            if stage != "prepare" {
                let mut samples = 0;
                let result = b
                    .work_browser_poll_dispatch(
                        &wb,
                        &service,
                        &registration,
                        &router,
                        &browser,
                        &mut attempt,
                        || {
                            samples += 1;
                            sample(if samples < 3 {
                                0
                            } else if stage == "expiry" {
                                1000
                            } else {
                                5
                            })
                        },
                        |bytes, check| {
                            let result = check();
                            if stage == "pending" && result.is_ok() {
                                Poll::Pending
                            } else {
                                Poll::Ready(result.and_then(|()| sender.write(&bytes[..1])))
                            }
                        },
                    )
                    .unwrap();
                assert_eq!(result.is_pending(), stage == "pending");
                if stage == "expiry" {
                    assert!(matches!(result, Poll::Ready(Err(_))));
                }
            }
            let db = rusqlite::Connection::open(&path_b).unwrap();
            let high: String = db
                .query_row("SELECT high FROM scoped_memory_clock", [], |r| r.get(0))
                .unwrap();
            assert_eq!(
                high,
                (T0 + if stage == "expiry" { 1000 } else { 5 }).to_string()
            );
            drop(db);
            for reopened in [false, true] {
                if reopened {
                    drop(b);
                    b = Store::open(&path_b).unwrap();
                }
                assert!(
                    b.work_browser_poll_dispatch(
                        &wb,
                        &service,
                        &registration,
                        &router,
                        &browser,
                        &mut attempt,
                        || sample(3),
                        |_, _| panic!("clock rollback reached physical writer")
                    )
                    .is_err()
                );
            }
            return;
        }
        if fault.is_some_and(|c| {
            matches!(
                c["phase"].as_str(),
                Some("before_keep" | "stop_before_keep")
            )
        }) {
            if fault.is_some_and(|c| c["phase"] == "stop_before_keep") {
                let stopped = json!({"source":browser.surface(),"kind":"browser.stopped","seq":2,"logical_time":165,"correlation_id":correlation,"payload":{"reason":"user_toolbar_stop"}});
                drop(service);
                send(&mut browser, "event", stopped, 165);
            } else {
                b.work_browser_fence_local(id, &mut service).unwrap();
                drop(service);
            }
            let mut service = shared.lock().unwrap();
            assert!(
                b.work_browser_prepare_dispatch(
                    &wb,
                    id,
                    kept["id"].as_str().unwrap(),
                    &mut service,
                    &registration,
                    &router,
                    &browser,
                    || clock(170)
                )
                .is_err(),
                "a fence after open must forbid keep entry"
            );
            assert!(
                service
                    .browser_joined_evidence(&registration, id, 170)
                    .is_err()
            );
            return;
        }
        if fault.is_some_and(|c| {
            matches!(
                c["phase"].as_str(),
                Some("keep_poll_fence" | "keep_poll_stop")
            )
        }) {
            use std::io::{Read, Write};
            use std::task::Poll;
            let mut attempt = b
                .work_browser_prepare_dispatch(
                    &wb,
                    id,
                    kept["id"].as_str().unwrap(),
                    &mut service,
                    &registration,
                    &router,
                    &browser,
                    || clock(170),
                )
                .unwrap();
            let (mut sender, mut receiver) = std::os::unix::net::UnixStream::pair().unwrap();
            assert!(matches!(
                b.work_browser_poll_dispatch(
                    &wb,
                    &service,
                    &registration,
                    &router,
                    &browser,
                    &mut attempt,
                    || clock(171),
                    |bytes, recheck| Poll::Ready(
                        recheck().and_then(|()| sender.write(&bytes[..1]))
                    )
                )
                .unwrap(),
                Poll::Ready(Ok(false))
            ));
            let mut byte = [0];
            receiver.read_exact(&mut byte).unwrap();
            if fault.is_some_and(|c| c["phase"] == "keep_poll_stop") {
                let stopped = json!({"source":browser.surface(),"kind":"browser.stopped","seq":2,"logical_time":171,"correlation_id":correlation,"payload":{"reason":"user_toolbar_stop"}});
                drop(service);
                send(&mut browser, "event", stopped, 171);
            } else {
                b.work_browser_fence_local(id, &mut service).unwrap();
                drop(service);
            }
            let service = shared.lock().unwrap();
            assert!(
                b.work_browser_poll_dispatch(
                    &wb,
                    &service,
                    &registration,
                    &router,
                    &browser,
                    &mut attempt,
                    || clock(172),
                    |_, _| panic!("fenced final writer must not send even buffered header bytes")
                )
                .is_err()
            );
            receiver.set_nonblocking(true).unwrap();
            assert_eq!(
                receiver.read(&mut byte).unwrap_err().kind(),
                std::io::ErrorKind::WouldBlock
            );
            return;
        }
        if let Some(case) = fault.filter(|case| case["operation"] == "browser.keep") {
            crash_entry(
                case,
                &mut b,
                &path_b,
                &wb,
                &mut service,
                &registration,
                &router,
                &browser,
                id,
                &kept,
                170,
            );
            let ack = serde_json::to_value(&ack).unwrap();
            drop(service);
            drop(router);
            drop(browser);
            drop(shared);
            check_recovered_assignment(&mut env, id, &ack).await;
            return;
        }
        dispatch(
            &mut b,
            &wb,
            &mut service,
            &registration,
            &router,
            &browser,
            id,
            &kept,
            170,
        );
        if fault.is_some_and(|c| c["phase"] == "late_keep") {
            b.work_router_expire(Some(1000)).unwrap();
            let db = rusqlite::Connection::open(&path_b).unwrap();
            let unknown = faults::terminal(&db, "executor", id);
            assert_eq!(unknown["status"], "failed");
            assert_eq!(unknown["error"]["retryable"], false);
            assert_eq!(unknown["error"]["details"], json!({"effect":"unknown"}));
            // The actual original adapter responds after the unknown terminal.
            receipt(&mut service, &browser, &kept, 2, json!({}), 1002);
            let joined = service
                .browser_joined_evidence(&registration, id, 1004)
                .unwrap();
            b.work_browser_retain_joined(WorkRole::Executor, &wb, &joined, &clock(1004))
                .unwrap();
            assert_eq!(faults::terminal(&db, "executor", id), unknown);
            let audit = b.audit().unwrap();
            assert!(
                audit
                    .iter()
                    .any(|a| a["method"] == "work_browser.joined" && a["outcome"] == "audit_only")
            );
            let result = step(&mut service, &code, &manifest, 1005);
            assert!(
                result["journal"]["actions"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .all(|a| a["capability"] != "intent.complete"
                        || a["args"]["status"] != "succeeded"),
                "late receipt must not yield success"
            );
            b = Store::open(&path_b).unwrap();
            assert_eq!(faults::terminal(&db, "executor", id), unknown);
            assert!(
                b.work_browser_prepare_dispatch(
                    &wb,
                    id,
                    kept["id"].as_str().unwrap(),
                    &mut service,
                    &registration,
                    &router,
                    &browser,
                    || clock(1006)
                )
                .is_err()
            );
            return;
        }
        if fault.is_some_and(|c| c["phase"] == "keep_failed") {
            service.record_surface_accept(&browser, &json!({"id":kept["id"],"correlation_id":kept["correlation_id"],"accepted":true}),180).unwrap();
            service.record_surface_outcome(&browser, &json!({"source":browser.surface(),"kind":"action.outcome","seq":2,"logical_time":181,"correlation_id":kept["correlation_id"],"payload":{"id":kept["id"],"correlation_id":kept["correlation_id"],"status":"failed","error":{"code":"unavailable","message":"PRIVATE_ERROR_CANARY https://example.com/private","retryable":false}}}),181).unwrap();
            let complete = action(
                &step(&mut service, &code, &manifest, 190),
                "intent.complete",
            );
            assert_eq!(complete["args"]["status"], "failed");
            assert_eq!(complete["args"]["summary"], "");
            assert!(!complete["args"].to_string().contains("CANARY"));
            assert!(
                service
                    .browser_joined_evidence(&registration, id, 200)
                    .is_err(),
                "partial open success is not full success"
            );
            assert_eq!(
                b.work_browser_complete(&wb, &complete["args"], || Ok((
                    clock(200),
                    service
                        .browser_work_readiness(&registration, &router, &browser, id, 200)
                        .map_err(|_| coglet_hub::Error::Denied)?
                )))
                .unwrap(),
                "terminal"
            );
            let db = rusqlite::Connection::open(&path_b).unwrap();
            assert_eq!(faults::terminal(&db, "executor", id)["status"], "failed");
            return;
        }
        receipt(&mut service, &browser, &kept, 2, json!({}), 180);
        let complete = action(
            &step(&mut service, &code, &manifest, 190),
            "intent.complete",
        );
        assert_eq!(complete["args"]["summary"], SUMMARY);
        // A fabricated string cannot substitute for the missing opaque join.
        assert!(
            b.work_browser_complete(&wb, &complete["args"], || Ok((
                clock(200),
                service
                    .browser_work_readiness(&registration, &router, &browser, id, 200)
                    .map_err(|_| coglet_hub::Error::Denied)?
            )))
            .is_err()
        );
        let joined = service
            .browser_joined_evidence(&registration, id, 200)
            .unwrap();
        let projection = serde_json::to_string(&joined).unwrap();
        assert!(!projection.contains("CANARY"));
        assert!(!projection.contains("https://"));
        faults::joined_writes(&mut b, &path_b, &wb, &joined);
        b.work_browser_retain_joined(WorkRole::Executor, &wb, &joined, &clock(200))
            .unwrap();
        a.work_browser_retain_joined(WorkRole::Origin, &wa, &joined, &clock(200))
            .unwrap();
        dispatch(
            &mut b,
            &wb,
            &mut service,
            &registration,
            &router,
            &browser,
            id,
            &complete,
            200,
        );
        if fault.is_some_and(|c| c["phase"] == "adapter_complete") {
            adapter_completion::exercise(
                &mut b,
                &path_b,
                &wb,
                &mut service,
                &registration,
                &router,
                &browser,
                &complete,
                fault.unwrap()["mode"].as_str().unwrap(),
            );
            return;
        }
        if fault.is_some_and(|c| c["phase"] == "terminal_recheck") {
            let mut calls = 0;
            assert!(
                b.work_browser_complete(&wb, &complete["args"], || {
                    calls += 1;
                    if calls == 2 {
                        service.fence_browser_work(id).unwrap();
                    }
                    Ok((
                        clock(200),
                        service
                            .browser_work_readiness(&registration, &router, &browser, id, 200)
                            .map_err(|_| coglet_hub::Error::Denied)?,
                    ))
                })
                .is_err()
            );
            assert_eq!(
                calls, 2,
                "test must reach final post-persistence observation"
            );
            let db = rusqlite::Connection::open(&path_b).unwrap();
            let absent: bool = db.query_row("SELECT terminal IS NULL FROM work_router_items WHERE role='executor' AND request=?1",[id],|r|r.get(0)).unwrap();
            assert!(absent, "a final-writer fence rolls back staged success");
            return;
        }
        faults::terminal_writes(&mut b, &path_b, &wb, &complete["args"], || {
            Ok((
                clock(200),
                service
                    .browser_work_readiness(&registration, &router, &browser, id, 200)
                    .map_err(|_| coglet_hub::Error::Denied)?,
            ))
        });
        b.work_adapter_pin_epoch(&AdapterEpoch {
            surface: router.surface().to_owned(),
            role: WorkRole::Executor,
            coglet: wb.target.clone(),
            grant_epoch: 1,
            expires_us: 60_000_000,
            witness: WitnessPin::of(&wb),
        })
        .unwrap();
        let completion_act = json!({"grant_epoch":1,"action":complete});
        assert!(
            b.work_adapter_act(
                router.surface(),
                &wb,
                &completion_act,
                &AdapterNow {
                    adapter_us: Some(200),
                    work: clock(200)
                },
            )
            .is_err(),
            "ordinary legacy admission cannot bypass browser readiness even with joined receipts"
        );
        assert!(
            b.work_adapter_lookup(router.surface(), &completion_act)
                .unwrap()
                .is_none()
        );
        let completion_receipt = b
            .work_browser_adapter_complete(router.surface(), &wb, &completion_act, || {
                Ok((
                    AdapterNow {
                        adapter_us: Some(200),
                        work: clock(200),
                    },
                    service
                        .browser_work_readiness(&registration, &router, &browser, id, 200)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            })
            .unwrap();
        assert!(completion_receipt.accepted && !completion_receipt.replayed);
        assert_eq!(completion_receipt.state.as_deref(), Some("terminal"));
        assert_eq!(
            completion_receipt.receipt["correlation_id"],
            complete["correlation_id"]
        );
        if local {
            // Each callback samples current runtime authority, including after
            // the injected final-observation fence; readiness is never cached.
            let observe = |runtime: &RuntimeService| {
                Ok((
                    clock(205),
                    runtime
                        .browser_work_readiness(&registration, &router, &browser, id, 205)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            };
            local_controls::report_storage(&mut a, &path_a, &wa, id, || observe(&service));
            if fault.is_some_and(|c| c["local_control"] == "report_fence") {
                let mut calls = 0;
                assert!(
                    a.work_browser_local_report(&wa, id, || {
                        calls += 1;
                        if calls == 2 {
                            service.fence_browser_work(id).unwrap();
                        }
                        observe(&service)
                    })
                    .is_err()
                );
                assert_eq!(calls, 2);
                let db = rusqlite::Connection::open(&path_a).unwrap();
                let absent:bool=db.query_row("SELECT terminal IS NULL FROM work_router_items WHERE role='origin' AND request=?1",[id],|r|r.get(0)).unwrap();
                assert!(absent, "final runtime fence rolls back local terminal");
                return;
            }
            assert!(
                a.work_browser_local_report(&wa, id, || observe(&service))
                    .unwrap()
            );
            assert!(
                !a.work_browser_local_report(&wa, id, || observe(&service))
                    .unwrap(),
                "historical report is audit-only"
            );
            assert_eq!(a.peering_inbox_len().unwrap(), 0);
        } else {
            // Same-process opaque import above is the only evidence bridge used here.
            // The ordinary peer report alone carries no snapshot or new evidence field.
            let report_route = json!({"method":"peer.route","correlation_id":"e".repeat(32),"household":la.household,
        "sender":la.remote_router,"receiver":la.local_router,"origin":la.executor,"target":la.origin,
        "actor":la.recv_actor,"capability":"intent.report","deadline":30_000_000,"payload":complete["args"]});
            let report_input = RouteAdmissionInput {
                mutual_enrollment: true,
                transport_peer_hub: la.remote_router.clone(),
                local_router_hub: la.local_router.clone(),
                authority_current: true,
                receiver_logical_now: Some(205),
                limits: PeeringLimits::default(),
            };
            assert_eq!(
                a.peering_admit_route(&report_input, &report_route).unwrap()["method"],
                "peer.accepted"
            );
            assert_eq!(
                a.work_router_ingest_inbox(true).unwrap(),
                Ingested::Report {
                    request: id.into(),
                    terminal: true
                }
            );
        }
        let report = a
            .work_browser_take_report(&wa, id, true, &clock(205), || {
                Ok((
                    clock(205),
                    service
                        .browser_work_readiness(&registration, &router, &browser, id, 205)
                        .map_err(|_| coglet_hub::Error::Denied)?,
                ))
            })
            .unwrap();
        assert_eq!(report, complete["args"]);
        if let Some(mut face) = face_origin.take() {
            if face_mode == "restart-prepared" {
                drop(service);
                face.check_origin_restart(Some(&report)).await;
                return;
            }
            if face_mode == "generic-report" {
                face.check_unjoined_report(&report);
                assert!(!a.work_browser_report_acknowledged(id).unwrap());
                return;
            }
            // lost-link deliberately drops the retained local report delivery;
            // it proves finite no-report failure, NOT a reliable socket channel.
            if matches!(face_mode, "timeout" | "queued-timeout" | "lost-link") {
                if face_mode == "queued-timeout" {
                    let event = json!({"source":face.router.surface(),"kind":"intent.report","seq":1,"logical_time":207,"correlation_id":face.request_action["correlation_id"],"payload":report});
                    a.work_browser_poll_report(
                        &wa,
                        id,
                        || {
                            Ok((
                                clock(207),
                                service
                                    .browser_work_readiness(
                                        &registration,
                                        &router,
                                        &browser,
                                        id,
                                        207,
                                    )
                                    .map_err(|_| coglet_hub::Error::Denied)?,
                            ))
                        },
                        |_| {
                            face.shared.lock().unwrap().admit_browser_report(
                                &face.router,
                                &event,
                                207,
                            )
                        },
                    )
                    .unwrap()
                    .unwrap();
                }
                face.check_timeout(&report);
                assert!(!a.work_browser_report_acknowledged(id).unwrap());
                return;
            }
            if face_mode.starts_with("delivery-report-") {
                face.check_delivery_fence(
                    &report,
                    &mut a,
                    &wa,
                    &service,
                    &registration,
                    &router,
                    &browser,
                );
                return;
            }
            let saved = face.check_terminal(
                &report,
                &mut a,
                &wa,
                &path_a,
                &service,
                &registration,
                &router,
                &browser,
                || {
                    Ok((
                        clock(206),
                        service
                            .browser_work_readiness(&registration, &router, &browser, id, 206)
                            .map_err(|_| coglet_hub::Error::Denied)?,
                    ))
                },
            );
            drop(service);
            drop(router);
            drop(browser);
            drop(shared);
            if !matches!(face_mode, "denied-before-write" | "denied-after-deadline") {
                face.check_recovery(saved).await;
            }
            return;
        }
        if fault.is_some_and(|c| c["phase"] == "report_recheck") {
            let mut calls = 0;
            assert!(
                a.work_browser_poll_report(
                    &wa,
                    id,
                    || {
                        calls += 1;
                        if calls == 2 {
                            service.fence_browser_work(id).unwrap();
                        }
                        Ok((
                            clock(206),
                            service
                                .browser_work_readiness(&registration, &router, &browser, id, 206)
                                .map_err(|_| coglet_hub::Error::Denied)?,
                        ))
                    },
                    |_| panic!("disclosure fenced at final writer")
                )
                .is_err()
            );
            assert_eq!(calls, 2);
            let db = rusqlite::Connection::open(&path_a).unwrap();
            assert_eq!(
                faults::terminal(&db, "origin", id),
                report,
                "immutable receipt remains historical evidence only"
            );
            return;
        }
        let competing = rusqlite::Connection::open(&path_a).unwrap();
        competing.busy_timeout(Duration::ZERO).unwrap();
        let published = a
            .work_browser_poll_report(
                &wa,
                id,
                || {
                    let error = competing
                        .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                        .unwrap_err();
                    assert_eq!(
                        error.sqlite_error_code(),
                        Some(rusqlite::ErrorCode::DatabaseBusy)
                    );
                    Ok((
                        clock(206),
                        service
                            .browser_work_readiness(&registration, &router, &browser, id, 206)
                            .map_err(|_| coglet_hub::Error::Denied)?,
                    ))
                },
                |body| {
                    let error = competing
                        .execute("UPDATE peering_kill_state SET killed=1 WHERE id=1", [])
                        .unwrap_err();
                    assert_eq!(
                        error.sqlite_error_code(),
                        Some(rusqlite::ErrorCode::DatabaseBusy)
                    );
                    cbor(body).unwrap()
                },
            )
            .unwrap();
        let published: Value = coglet_types::decode_profile(&published)
            .unwrap()
            .deserialized()
            .unwrap();
        assert_eq!(published["summary"], SUMMARY);
        assert!(!published.to_string().contains("CANARY"));
        // Generic public preparation (used by drive::dispatch) must refuse even
        // before Stop, because it owns no current joined runtime publication guard.
        assert!(
            b.work_router_begin_dispatch(
                WorkRole::Executor,
                id,
                coglet_hub::work_router::MsgKind::Report,
                true,
                Some(0),
                true,
                &clock(206)
            )
            .is_err()
        );
        let mut cancel = complete["args"].clone();
        cancel.as_object_mut().unwrap().remove("status");
        cancel.as_object_mut().unwrap().remove("summary");
        a.work_router_cancel(&wa, &cancel, &clock(207)).unwrap();
        assert!(
            a.work_browser_poll_report(
                &wa,
                id,
                || panic!("ordinary origin cancel must fence before observing runtime"),
                |_| panic!("cancelled success publication")
            )
            .is_err()
        );
        let cancel_plan = a
            .work_router_begin_dispatch(
                WorkRole::Origin,
                id,
                coglet_hub::work_router::MsgKind::Cancel,
                true,
                Some(0),
                true,
                &clock(207),
            )
            .unwrap()
            .unwrap();
        a.work_router_poll_dispatch(
            WorkRole::Origin,
            id,
            &cancel_plan,
            Some(0),
            || clock(207),
            || (),
        )
        .unwrap();
        let cancel_route = cancel_plan.route;
        assert_eq!(cancel_route["payload"], cancel);
        assert_eq!(
            b.peering_admit_route(&input, &cancel_route).unwrap()["method"],
            "peer.accepted"
        );
        assert_eq!(
            b.work_router_ingest_inbox(true).unwrap(),
            Ingested::Cancel(id.into())
        );
        assert!(
            b.work_browser_complete(&wb, &complete["args"], || Ok((
                clock(208),
                service
                    .browser_work_readiness(&registration, &router, &browser, id, 208)
                    .map_err(|_| coglet_hub::Error::Denied)?
            )))
            .is_err(),
            "ordinary executor cancel fences terminal retry publication"
        );
        // A later local fence invalidates current readiness, not historical evidence.
        b.work_browser_fence_local(id, &mut service).unwrap();
        assert!(
            b.work_router_begin_dispatch(
                WorkRole::Executor,
                id,
                coglet_hub::work_router::MsgKind::Report,
                true,
                Some(0),
                true,
                &clock(210)
            )
            .is_err()
        );
        assert!(
            a.work_browser_poll_report(
                &wa,
                id,
                || Ok((
                    clock(210),
                    service
                        .browser_work_readiness(&registration, &router, &browser, id, 210)
                        .map_err(|_| coglet_hub::Error::Denied)?
                )),
                |_| panic!("fenced report must never be published")
            )
            .is_err()
        );
        assert!(
            service
                .browser_work_readiness(&registration, &router, &browser, id, 210)
                .is_err()
        );
        assert!(
            service
                .browser_joined_evidence(&registration, id, 210)
                .is_ok()
        );
    } // Retire the synchronous runtime guard before async registration sampling.
    let mut missing = request.clone();
    missing["request"] = json!("4".repeat(32));
    a.work_router_admit_request(&wa, &missing, &clock(220))
        .unwrap();
    let mut missing_route = route.clone();
    missing_route["correlation_id"] = missing["request"].clone();
    missing_route["payload"] = missing.clone();
    assert_eq!(
        b.peering_admit_route(&input, &missing_route).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        b.work_router_ingest_inbox(true).unwrap(),
        Ingested::Rejected,
        "no origin binding agreement, no executor admission"
    );
    assert_eq!(
        b.work_router_state(WorkRole::Executor, missing["request"].as_str().unwrap())
            .unwrap(),
        None
    );
    let mut delayed = request.clone();
    delayed["request"] = json!("5".repeat(32));
    a.work_router_admit_request(&wa, &delayed, &clock(220))
        .unwrap();
    let delayed_pin = a
        .work_browser_request_pin(&wa, delayed["request"].as_str().unwrap(), &clock(220))
        .unwrap();
    let mut replacement = pin.clone();
    replacement.generation = 2;
    let replacement = env
        .handler
        .as_ref()
        .unwrap()
        .authenticate_browser_registration(&replacement)
        .await
        .unwrap();
    b.work_browser_pin_registration(&lb, &wb, &replacement, &clock(220))
        .unwrap();
    assert!(
        b.work_browser_pin_origin_request(&lb, &wb, &delayed_pin, &clock(220))
            .is_err(),
        "a delayed original generation must never be rebound at the executor"
    );
}
