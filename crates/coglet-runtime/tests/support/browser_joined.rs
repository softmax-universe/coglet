//! Normal-library local custody composition. Real signed install, compiled guest,
//! negotiated SurfaceSessions and opaque receipt import. Browser responses and
//! authenticated peering ingress are trusted-host fixtures, NOT native enrollment,
//! a remote evidence transport, provider disclosure or the full L3 fault matrix.
#![cfg(all(feature = "private-ownership-foundation", feature = "native-engine"))]
use super::*;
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
fn send(s: &mut SurfaceSession, kind: &str, body: Value, now: u64) {
    assert_eq!(
        s.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now),
        0,
        "{kind}"
    );
}
fn session(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    target: &str,
    raw: &str,
    ops: &[&str],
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
        if present {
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
        json!({"epoch":1,"entries":[{"coglet":target,"operations":ops,"resources":resources,"expires":30_000_000}],"correlation_id":"c".repeat(32)}),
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
    authority.open_window(Duration::from_secs(30)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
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
    inputs["grants"] = json!(OPS);
    service
        .run_next(&inputs, &mut engine)
        .unwrap()
        .expect("admitted ordinary wake")
}
fn action(result: &Value, operation: &str) -> Value {
    // Journal output is actual compiled guest output, not pre-seeded pending actions.
    let actions = result["journal"]["actions"]
        .as_array()
        .expect("step actions");
    assert_eq!(actions.len(), 1, "{result}");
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
                    |bytes| Poll::Ready(sender.write(&bytes[..bytes.len().min(17)]))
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
async fn signed_compiled_browser_joins_opaque_store_custody() {
    run_compiled_browser_case(None).await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
#[ignore = "requires compiled browser consumer; ordinary Store/runtime crash boundary fixture"]
async fn compiled_browser_operation_entry_crash_cases() {
    let cases: Value = serde_json::from_str(include_str!("browser_entry_crashes.json")).unwrap();
    for case in cases.as_array().unwrap() {
        run_compiled_browser_case(Some(case)).await;
    }
}
async fn run_compiled_browser_case(fault: Option<&Value>) {
    let code = std::fs::read(
        std::env::var_os("COGLET_BROWSER_WORK_WASM").expect("compiled artifact required"),
    )
    .unwrap();
    let mut env = Env::new(235, Options::default()).await.unwrap();
    let owner_key = key(235, 6);
    let owner = format!("coglet:{}", owner_key.public());
    let source = format!("surface:{}", key(235, 5).public());
    let pin = BrowserBinding {
        role: "browser-work/v1".into(),
        browser_executor: env.coglet.clone(),
        wasm_sha256: digest(&code),
        browser_adapter: format!("surface:{}", key(235, 4).public()),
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
    let shared = env
        .handler
        .as_ref()
        .unwrap()
        .share_service(&env.coglet)
        .unwrap();
    let router = session(
        shared.clone(),
        &source,
        &env.coglet,
        INTENT,
        &["intent.assign", "intent.complete"],
    );
    let browser = session(
        shared.clone(),
        &pin.browser_adapter,
        &env.coglet,
        BROWSER,
        &["browser.open", "browser.keep", "browser.stopped"],
    );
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
    let hub_a = key(235, 7).public();
    let path_a = env.root.join("origin.sqlite");
    let wa = witness(
        &path_a,
        &owner_key,
        hub_a,
        key(235, 8).public(),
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
    peer(&mut a, &la);
    peer(&mut b, &lb);
    a.work_browser_pin_registration(&la, &wa, &registration, &clock(110))
        .unwrap();
    // Receiver pin is deliberately withheld until the negative route control.
    let request = json!({"request":"1".repeat(32),"owner":owner,"executor":env.coglet,"turn":"2".repeat(32),"call":"3".repeat(32),"epoch":1,"deadline":30_000_000,"kind":"do","app":"browser","text":"open https://example.com/"});
    let id = request["request"].as_str().unwrap();
    a.work_router_admit_request(&wa, &request, &clock(110))
        .unwrap();
    // Authenticated ingress fixture: real route admission and inbox claim, but
    // no claim that this direct local call exercises a remote transport.
    let route = json!({"method":"peer.route","correlation_id":id,"household":la.household,"sender":la.local_router,"receiver":la.remote_router,"origin":la.origin,"target":la.executor,"actor":la.send_actor,"capability":"intent.request","deadline":30_000_000,"payload":request});
    assert!(
        coglet_hub::peering::validate_capability_payload("intent.request", &request).is_err(),
        "public legacy validator must not upgrade from payload kind"
    );
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: la.local_router.clone(),
        local_router_hub: la.remote_router.clone(),
        authority_current: true,
        receiver_logical_now: Some(110),
        limits: PeeringLimits::default(),
    };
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
    {
        let mut service = shared.lock().unwrap();
        service.managed_start().unwrap();
        service
            .install_browser_work_boundary(&registration)
            .unwrap();
        assert!(
            b.work_router_assign_for(&wb, id, true, &clock(120))
                .is_err(),
            "generic assignment cannot bypass runtime readiness"
        );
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
        let event = json!({"source":source,"kind":"intent.assign","seq":1,"logical_time":120,"payload":assigned,"correlation_id":id});
        assert!(
            service.browser_assignment_receipt(id).is_err(),
            "sender assignment transition is not a receiver acknowledgement"
        );
        service
            .admit_browser_work(&registration, &router, &browser, &event, 120)
            .unwrap();
        let ack = service.browser_assignment_receipt(id).unwrap();
        assert_eq!(ack.binding(), &pin);
        assert_eq!(ack.event_sha256(), digest(&cbor(&event).unwrap()));
        assert_eq!(ack.request_digest(), digest(&cbor(&request).unwrap()));
        assert_eq!(ack.correlation(), id);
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
        b.work_browser_ack_assignment(&wb, &ack, &clock(120))
            .unwrap();
        assert!(b.work_browser_assignment_acknowledged(id).unwrap());
        b = Store::open(&path_b).unwrap();
        assert!(
            b.work_browser_assignment_acknowledged(id).unwrap(),
            "sender acknowledgement survives restart"
        );
        b.work_browser_ack_assignment(&wb, &ack, &clock(120))
            .unwrap();
        service
            .admit_browser_work(&registration, &router, &browser, &event, 121)
            .unwrap();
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
