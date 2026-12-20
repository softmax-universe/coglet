//! Shared signed-install, session, dispatch and recovery fixtures.
use super::*;

pub(super) const INTENT: &str = include_str!("../../../../../spec/catalogs/intent.catalog.v2.json");
pub(super) const BROWSER: &str =
    include_str!("../../../../../apps/softmax-mac/Resources/Catalogs/browser.catalog.v1.json");
pub(super) const OPS: &[&str] = &[
    "intent.assign",
    "intent.complete",
    "browser.open",
    "browser.keep",
    "browser.stopped",
];
pub(super) fn clock(now: u64) -> WorkClock {
    WorkClock {
        unix_s: Some(T0),
        logical_us: Some(now),
    }
}
#[track_caller]
pub(super) fn send(s: &mut SurfaceSession, kind: &str, body: Value, now: u64) {
    let status = s.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), now);
    if status != 0 {
        let diagnostics: Vec<_> = std::iter::from_fn(|| s.pop()).collect();
        panic!("{kind} status {status}: {diagnostics:?}");
    }
}
pub(super) fn session_with_grants(
    service: Arc<Mutex<RuntimeService>>,
    source: &str,
    target: &str,
    raw: &str,
    ops: &[&str],
    grants: &[&str],
) -> SurfaceSession {
    session_with_grants_epoch(service, source, target, raw, ops, grants, 1)
}
pub(super) fn session_with_grants_epoch(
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
pub(super) fn witness(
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
pub(super) fn peer(store: &mut Store, link: &WorkLink) {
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
pub(super) fn step(service: &mut RuntimeService, code: &[u8], manifest: &Value, now: u64) -> Value {
    step_granted(service, code, manifest, now, OPS)
}
pub(super) fn step_granted(
    service: &mut RuntimeService,
    code: &[u8],
    manifest: &Value,
    now: u64,
    grants: &[&str],
) -> Value {
    try_step_granted(service, code, manifest, now, grants).expect("admitted ordinary wake")
}
pub(super) fn try_step_granted(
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
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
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
pub(super) fn action(result: &Value, operation: &str) -> Value {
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
pub(super) fn receipt(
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
pub(super) fn dispatch(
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
pub(super) fn crash_entry(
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
pub(super) async fn check_recovered_assignment(env: &mut Env, request: &str, receipt: &Value) {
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
