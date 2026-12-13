use super::*;
use crate::Kernel;
use coglet_proto::authority::{Authority, Grant, Scope};
use coglet_proto::signing;
use coglet_proto::transport::{ALPN, Role};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::sync::Arc;

struct Env {
    _dir: tempfile::TempDir,
    store: Store,
    remote: BrowserRemote,
    hub: iroh::EndpointId,
    device: iroh::EndpointId,
    origin: String,
    executor: String,
}
fn grant(coglet: &SecretKey) -> Grant {
    Grant {
        method: "hub.inbox".into(),
        target: Some(format!("coglet:{}", coglet.public())),
        generation: 5,
        expires: u64::MAX,
    }
}
fn enroll(
    a: &Authority,
    hub: iroh::EndpointId,
    device: iroh::EndpointId,
    coglet: &SecretKey,
) -> (String, WitnessPin) {
    let target = format!("coglet:{}", coglet.public());
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    a.provision_scope(hub, &scope, &grant(coglet)).unwrap();
    let st = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),
        "generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let sig = coglet.sign(&signing::preimage("delegation", &st).unwrap());
    a.accept_delegation(
        hub,
        device,
        &target,
        &json!({"statement":st,"signer":coglet.public().to_string(),
        "signature":hex::encode(sig.to_bytes())}),
        || Some(10),
    )
    .unwrap();
    let pin = WitnessPin {
        hub: hub.to_string(),
        device: device.to_string(),
        target: target.clone(),
        actor: scope.actor,
        ticket: None,
        method: "hub.inbox".into(),
        generation: 5,
        expires: u64::MAX,
        delegation_generation: 4,
    };
    (target, pin)
}
impl Env {
    fn new(hub: iroh::EndpointId, device: iroh::EndpointId) -> Self {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kernel.db");
        let store = Store::open(&path).unwrap();
        let a = Authority::open(&path).unwrap();
        let (origin_key, executor_key) = (SecretKey::generate(), SecretKey::generate());
        a.open_window(Duration::from_secs(60)).unwrap();
        let invite = a
            .issue_invite(
                hub,
                Duration::from_secs(60),
                vec![grant(&origin_key), grant(&executor_key)],
            )
            .unwrap();
        a.enroll(hub, Some(&invite)).unwrap();
        let (origin, op) = enroll(&a, hub, device, &origin_key);
        let (executor, ep) = enroll(&a, hub, device, &executor_key);
        let surface = |c: char| format!("surface:{}", c.to_string().repeat(64));
        let binding = BrowserBinding {
            role: "browser-work/v1".into(),
            browser_executor: executor.clone(),
            wasm_sha256: "c".repeat(64),
            browser_adapter: surface('d'),
            intent_catalog_sha256: coglet_types_current::browser_work::INTENT_PIN.into(),
            browser_catalog_sha256: coglet_types_current::browser_work::BROWSER_PIN.into(),
            generation: 1,
        };
        let settings = BrowserRemoteSettings {
            household: "7".repeat(32),
            origin: op,
            executor: ep,
            binding,
            origin_surface: surface('e'),
            executor_surface: surface('f'),
            origin_wasm_sha256: "9".repeat(64),
        };
        Self {
            _dir: dir,
            store,
            remote: BrowserRemote::new(settings).unwrap(),
            hub,
            device,
            origin,
            executor,
        }
    }
    fn call(
        &mut self,
        session: &Session,
        target: &str,
        operation: &str,
        body: Value,
    ) -> Result<Value> {
        let wire = json!({"method":"hub.browser_work","target":target,"correlation_id":"a".repeat(32),
            "params":{"operation":operation,"body":body}});
        self.remote
            .operation(&mut self.store, session, &wire, Some(100))
    }
    fn open(&mut self, session: &Session) -> Result<Value> {
        let registration = json!({"revision":"e".repeat(64),"code_generation":1,"delegation_generation":4,
            "router":self.hub.to_string(),"device":self.device.to_string()});
        let settings = &self.remote.settings;
        let body = json!({"clock":1000,"registration":registration,"binding":settings.binding,
            "sources":[settings.origin_surface, settings.executor_surface]});
        self.call(session, &self.origin.clone(), "open", body)
    }
    fn request_act(&self, epoch: u64, executor: &str) -> Value {
        let args = json!({"request":"1".repeat(32),"owner":self.origin,"executor":executor,"turn":"2".repeat(32),
            "call":"3".repeat(32),"epoch":1,"deadline":20_000_000u64,"kind":"do","app":"browser",
            "text":"open https://example.com/"});
        json!({"grant_epoch":epoch,"action":{"coglet":self.origin,"id":args["request"],"capability":"intent.request",
            "args":args,"deadline":10_000_000u64,"correlation_id":"5".repeat(32)}})
    }
}

async fn connect(
    hub: &Endpoint,
    device: &Endpoint,
    kernel: &Kernel,
    invite: Option<String>,
) -> (Session, Session) {
    let (outgoing, incoming) = tokio::time::timeout(Duration::from_secs(5), async {
        tokio::join!(device.connect(hub.addr(), ALPN), async {
            hub.accept().await.unwrap().await.unwrap()
        })
    })
    .await
    .expect("source fixture QUIC connection deadline");
    let remote = Session::new(outgoing.unwrap(), device.id(), Role::Device).unwrap();
    let local = Session::new(incoming, hub.id(), Role::Hub).unwrap();
    let serving = local.clone();
    let kernel = Arc::new(kernel.clone());
    tokio::spawn(async move {
        let _ = serving.serve(kernel).await;
    });
    let reply = remote
        .request(json!({"method":"hub.enroll","target":null,
        "correlation_id":"b".repeat(32),"timeout_ms":5000,
        "params":{"invite":invite,"offer":{"versions":["2.0"]}}}))
        .await
        .unwrap();
    assert_eq!(reply["type"], "reply");
    (local, remote)
}

#[tokio::test]
async fn remote_browser_store_chain_fences_each_poll_and_rejects_wrong_owner_tuple_or_missing_ack()
{
    let endpoint = || {
        Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
    };
    let hub = endpoint().await.unwrap();
    let device = endpoint().await.unwrap();
    let mut env = Env::new(hub.id(), device.id());
    let kernel = Kernel::open(env._dir.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device.id(), Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let (session, _peer) = connect(&hub, &device, &kernel, Some(invite)).await;
    let act = env.request_act(1, &env.executor.clone());
    let body = |lifetime: &str| json!({"owner_lifetime":lifetime,"clock":1000,"act":act});
    let o = env.origin.clone();
    // Missing/lost lease is unavailable; nothing is admitted.
    assert!(matches!(
        env.call(&session, &o, "intent.request", body("x")),
        Err(Error::Unavailable)
    ));
    let epochs = env.open(&session).unwrap()["epochs"].clone();
    assert_eq!(epochs, json!([1, 1]));
    // Source regression: a valid request waits on the canonical writer past
    // its action deadline. The physical assignment must never be returned.
    let mut delayed = act.clone();
    delayed["action"]["id"] = json!("8".repeat(32));
    delayed["action"]["args"]["request"] = delayed["action"]["id"].clone();
    delayed["action"]["deadline"] = json!(100_000u64);
    let blocker = rusqlite::Connection::open(env._dir.path().join("kernel.db")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(200));
        blocker.execute_batch("COMMIT").unwrap();
    });
    let result = env.call(
        &session,
        &o,
        "intent.request",
        json!({"owner_lifetime":"a".repeat(32),"clock":1000,"act":delayed}),
    );
    release.join().unwrap();
    assert!(
        result.as_ref().map_or(true, |r| r["event"].is_null()),
        "{result:?}"
    );
    assert_ne!(
        env.store
            .work_router_state(WorkRole::Executor, &"8".repeat(32))
            .unwrap()
            .as_deref(),
        Some("assigned")
    );
    assert!(
        !env.store
            .work_adapter_action(&o, &"8".repeat(32))
            .unwrap()
            .is_some_and(|a| a.accepted),
        "writer wait must not retain a stale accepted origin request"
    );
    // A second concurrent open cannot replace the live lease.
    assert!(matches!(env.open(&session), Err(Error::Denied)));
    let lease = "a".repeat(32);
    // Wrong lifetime (lost link/replaced owner) is unavailable.
    assert!(matches!(
        env.call(&session, &o, "intent.request", body("b")),
        Err(Error::Unavailable)
    ));
    // Executor mismatch (original tuple) and reversed target are denied.
    let wrong = env.request_act(1, &o);
    assert!(
        env.call(
            &session,
            &o,
            "intent.request",
            json!({"owner_lifetime":lease,"clock":1000,"act":wrong})
        )
        .is_err()
    );
    let e = env.executor.clone();
    assert!(matches!(
        env.call(&session, &e, "intent.request", body(&lease)),
        Err(Error::Denied)
    ));
    // Wrong grant epoch (binding replacement) is denied.
    let stale = env.request_act(9, &e);
    assert!(
        env.call(
            &session,
            &o,
            "intent.request",
            json!({"owner_lifetime":lease,"clock":1000,"act":stale})
        )
        .is_err()
    );
    let (reconnected, _new_peer) = connect(&hub, &device, &kernel, None).await;
    assert_ne!(
        session.channel_binding().unwrap(),
        reconnected.channel_binding().unwrap()
    );
    assert!(matches!(
        env.call(&reconnected, &o, "intent.request", body(&lease)),
        Err(Error::Unavailable)
    ));
    let reply = env
        .call(&session, &o, "intent.request", body(&lease))
        .unwrap();
    assert_eq!(reply["accept"]["accepted"], true);
    assert_eq!(reply["event"]["kind"], "intent.assign");
    assert_eq!(reply["event"]["payload"], act["action"]["args"]);
    // Source regression: a browser original on a different configured pair's
    // household is not cancellable merely because it shares this Witness.
    let cancel_act = json!({"grant_epoch":1,"action":{"coglet":o,"id":"9".repeat(32),
        "capability":"intent.cancel","args":tuple(&act["action"]["args"]).unwrap(),
        "deadline":10_000_000u64,"correlation_id":"5".repeat(32)}});
    let household = env.remote.settings.household.clone();
    env.remote.settings.household = "6".repeat(32);
    assert!(matches!(
        env.call(
            &session,
            &o,
            "intent.cancel",
            json!({"owner_lifetime":lease,"clock":1000,"act":cancel_act})
        ),
        Err(Error::Denied)
    ));
    env.remote.settings.household = household;
    assert!(
        !env.store
            .db
            .query_row(
                "SELECT cancel FROM work_router_items WHERE role='origin' AND request=?1",
                [&"1".repeat(32)],
                |r| r.get::<_, bool>(0),
            )
            .unwrap()
    );
    // The matching pair still cannot cancel using a clock sampled before a
    // writer wait that outlives its owner lease.
    {
        let blocker = rusqlite::Connection::open(env._dir.path().join("kernel.db")).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let live_until = env.remote.lease.as_ref().unwrap().until;
        env.remote.lease.as_mut().unwrap().until = Instant::now() + Duration::from_millis(150);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            blocker.execute_batch("COMMIT").unwrap();
        });
        assert!(
            env.call(
                &session,
                &o,
                "intent.cancel",
                json!({"owner_lifetime":lease,"clock":1000,"act":cancel_act})
            )
            .is_err()
        );
        release.join().unwrap();
        env.remote.lease.as_mut().unwrap().until = live_until;
        assert!(
            !env.store
                .db
                .query_row(
                    "SELECT cancel FROM work_router_items WHERE role='origin' AND request=?1",
                    [&"1".repeat(32)],
                    |r| r.get::<_, bool>(0),
                )
                .unwrap()
        );
    }
    let args = &act["action"]["args"];
    let binding = env.remote.settings.binding.clone();
    let evidence = json!({"request_digest":digest(args).unwrap(),
        "correlation_id":act["action"]["correlation_id"],"binding":binding,"revision":"e".repeat(64),
        "code_generation":1,"delegation_generation":4,
        "open_arguments_sha256":digest(&json!({"url":"https://example.com/",
            "task_label":coglet_types_current::browser_work::TASK_LABEL})).unwrap(),
        "open":{"action_id":"4".repeat(32),"grant_epoch":1},
        "keep":{"action_id":"8".repeat(32),"grant_epoch":1}});
    // No started result: complete before an authenticated assignment ACK is denied.
    let mut report = tuple(&act["action"]["args"]).unwrap();
    report["status"] = json!("succeeded");
    report["summary"] = json!("Opened the requested page.");
    let complete = json!({"grant_epoch":1,"action":{"coglet":e,"id":"6".repeat(32),
        "capability":"intent.complete","args":report,"deadline":20_000_000u64,
        "correlation_id":"5".repeat(32)}});
    assert!(
        env.call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":complete,
        "evidence":evidence})
        )
        .is_err(),
        "valid evidence is still refused before the authenticated assignment ACK"
    );
    let args = &act["action"]["args"];
    let event = &reply["event"];
    let receipt = json!({"tuple":tuple(args).unwrap(),"request_digest":digest(args).unwrap(),
        "correlation":event["correlation_id"],"event_sha256":digest(event).unwrap(),
        "source":event["source"],"grant_epoch":1,"registration":{
            "binding":env.remote.settings.binding,"revision":"e".repeat(64),"code_generation":1,
            "delegation_generation":4,"history_digest":"8".repeat(64),
            "router":env.hub.to_string(),"device":env.device.to_string()}});
    let request = args["request"].clone();
    let key = |ordinal| json!({"request":request,"kind":"effect","cursor":"4".repeat(32),"ordinal":ordinal});
    let begin = |ordinal| json!({"owner_lifetime":lease,"clock":1000,"poll":key(ordinal),"digest":digest(args).unwrap()});
    let resolve = |ordinal| json!({"owner_lifetime":lease,"clock":1000,"poll":key(ordinal),"progress":"pending"});
    assert_eq!(
        env.call(&session, &o, "poll.begin", begin(1)).unwrap()["refused"],
        key(1)
    );
    for bad in [json!("PRIVATE https://example.com"), json!({"nested":"x"})] {
        let mut private = receipt.clone();
        private["registration"]["history_digest"] = bad;
        assert!(
            env.call(
                &session,
                &e,
                "intent.assign.ack",
                json!({"owner_lifetime":lease,"clock":1000,"receipt":private}),
            )
            .is_err(),
            "non-digest history_digest must not be retained"
        );
    }
    // Source regression: a trusted Unix clock exhausted during a writer wait
    // cannot retain an ACK using its still-valid RPC-entry Authority sample.
    {
        let blocker = rusqlite::Connection::open(env._dir.path().join("kernel.db")).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1100));
            blocker.execute_batch("COMMIT").unwrap();
        });
        let wire = json!({"method":"hub.browser_work","target":e,"correlation_id":"a".repeat(32),
            "params":{"operation":"intent.assign.ack","body":{
                "owner_lifetime":lease,"clock":1000,"receipt":receipt}}});
        assert!(
            env.remote
                .operation(&mut env.store, &session, &wire, Some(u64::MAX - 1))
                .is_err()
        );
        release.join().unwrap();
        assert!(
            !env.store
                .work_browser_assignment_acknowledged(args["request"].as_str().unwrap())
                .unwrap()
        );
    }
    // Source regression: the owner lease lapses while the first-delivery ACK
    // waits on the canonical writer, so the lease is judged inside the writer
    // and the late receipt stays audit-only (never retained as an ordinary ACK).
    {
        let blocker = rusqlite::Connection::open(env._dir.path().join("kernel.db")).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let live_until = env.remote.lease.as_ref().unwrap().until;
        env.remote.lease.as_mut().unwrap().until = Instant::now() + Duration::from_millis(150);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            blocker.execute_batch("COMMIT").unwrap();
        });
        let late = env.call(
            &session,
            &e,
            "intent.assign.ack",
            json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt}),
        );
        release.join().unwrap();
        env.remote.lease.as_mut().unwrap().until = live_until;
        assert!(late.is_err(), "ACK after lease lapse in writer is refused");
        assert!(
            !env.store
                .work_browser_assignment_acknowledged(args["request"].as_str().unwrap())
                .unwrap(),
            "late ACK must not be retained"
        );
    }
    env.call(
        &session,
        &e,
        "intent.assign.ack",
        json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt}),
    )
    .unwrap();
    assert_eq!(
        env.call(&session, &o, "poll.begin", begin(2)).unwrap()["refused"],
        key(2)
    );
    env.call(&session, &o, "poll.begin", begin(1)).unwrap();
    assert_eq!(
        env.call(&session, &o, "poll.begin", begin(1)).unwrap()["refused"],
        key(1)
    );
    assert!(env.call(&session, &o, "poll.resolve", resolve(2)).is_err());
    assert!(
        env.call(&reconnected, &o, "poll.resolve", resolve(1))
            .is_err()
    );
    // Race from a second SQLite connection, including after Store reopen.
    let path = env._dir.path().join("kernel.db");
    let reopened = Store::open(&path).unwrap();
    let cancel = || {
        reopened.db.execute(
            "UPDATE work_router_items SET cancel=1 WHERE request=?1",
            [request.as_str().unwrap()],
        )
    };
    assert!(cancel().is_err());
    let advance = || {
        reopened.db.execute(
            "UPDATE scoped_memory_clock SET high='999999' WHERE id=1",
            [],
        )
    };
    assert!(advance().is_err());
    assert!(
        Authority::open(&path)
            .unwrap()
            .revoke_peer(env.hub)
            .is_err()
    );
    env.call(&session, &o, "poll.resolve", resolve(1)).unwrap();
    reopened
        .db
        .execute("UPDATE scoped_memory_clock SET high=high WHERE id=1", [])
        .unwrap();
    env.call(&session, &o, "poll.begin", begin(2)).unwrap();
    // Lease expiry and process restart preserve the uncertain hold.
    let saved = env.remote.lease.take();
    assert!(env.open(&reconnected).is_err());
    assert!(cancel().is_err());
    env.remote.lease = saved;
    let mut done = resolve(2);
    done["progress"] = json!("complete");
    env.call(&session, &o, "poll.resolve", done).unwrap();

    let mut keep = begin(1);
    keep["poll"]["cursor"] = json!("8".repeat(32));
    let mut wrong = keep.clone();
    wrong["digest"] = json!("0".repeat(64));
    assert_eq!(
        env.call(&session, &o, "poll.begin", wrong).unwrap()["refused"],
        keep["poll"]
    );
    env.call(&session, &o, "poll.begin", keep.clone()).unwrap();
    let mut done = resolve(1);
    done["poll"] = keep["poll"].clone();
    done["progress"] = json!("complete");
    // A receipt after the owner lifetime lapsed releases the hold but is
    // audit-only: it is recorded as failed progress, never as success.
    // Source regression: the lease lapses while the resolution waits on the
    // canonical writer, so the lease must be judged inside the writer.
    let blocker = rusqlite::Connection::open(env._dir.path().join("kernel.db")).unwrap();
    blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
    let live_until = env.remote.lease.as_ref().unwrap().until;
    env.remote.lease.as_mut().unwrap().until =
        std::time::Instant::now() + Duration::from_millis(150);
    let release = std::thread::spawn(move || {
        std::thread::sleep(Duration::from_millis(400));
        blocker.execute_batch("COMMIT").unwrap();
    });
    env.call(&session, &o, "poll.resolve", done).unwrap();
    release.join().unwrap();
    env.remote.lease.as_mut().unwrap().until = live_until;
    let (held, finished): (i64, i64) = env
        .store
        .db
        .query_row(
            "SELECT held,finished FROM work_browser_polls ORDER BY rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!((held, finished), (0, 2));
    // Fixture: the remainder of this scenario needs this poll's success marker.
    env.store
        .db
        .execute(
            "UPDATE work_browser_polls SET finished=1 WHERE finished=2",
            [],
        )
        .unwrap();

    // A resolve on a LIVE lease after the original deadline is also audit-only.
    // Fixture: reopen the keep poll as unfinished so it can be polled again.
    env.store
        .db
        .execute(
            "UPDATE work_browser_polls SET finished=0 WHERE cursor=?1",
            [keep["poll"]["cursor"].as_str().unwrap()],
        )
        .unwrap();
    let mut late_poll = begin(2);
    late_poll["poll"]["cursor"] = keep["poll"]["cursor"].clone();
    env.call(&session, &o, "poll.begin", late_poll.clone())
        .unwrap();
    let mut late = resolve(2);
    late["poll"] = late_poll["poll"].clone();
    late["progress"] = json!("complete");
    late["clock"] = json!(20_000_001u64);
    env.call(&session, &o, "poll.resolve", late).unwrap();
    let (held, finished): (i64, i64) = env
        .store
        .db
        .query_row(
            "SELECT held,finished FROM work_browser_polls ORDER BY rowid DESC LIMIT 1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        (held, finished),
        (0, 2),
        "late live resolve is failed progress"
    );
    env.store
        .db
        .execute(
            "UPDATE work_browser_polls SET finished=1 WHERE finished=2",
            [],
        )
        .unwrap();

    let (pin, registration) =
        browser::retained_pin(&env.store.db, WorkRole::Executor, request.as_str().unwrap())
            .unwrap();
    let check_evidence = |value| {
        let projection = BrowserCompletionEvidence::decode(value).map_err(|_| Error::Denied)?;
        browser::agreement::check_completion_evidence(
            args,
            act["action"]["correlation_id"].as_str().unwrap(),
            &pin,
            &registration,
            &projection,
        )
    };
    assert!(check_evidence(evidence.clone()).is_ok());
    for (pointer, wrong) in [
        ("/request_digest", json!("b".repeat(64))),
        ("/correlation_id", json!("7".repeat(32))),
        ("/binding/generation", json!(2)),
        ("/revision", json!("f".repeat(64))),
        ("/code_generation", json!(2)),
        ("/delegation_generation", json!(3)),
        ("/open_arguments_sha256", json!("c".repeat(64))),
        ("/keep/grant_epoch", json!(5)),
        ("/keep/action_id", evidence["open"]["action_id"].clone()),
        ("/open", json!([evidence["open"]["action_id"], 1])),
    ] {
        let mut changed = evidence.clone();
        *changed.pointer_mut(pointer).unwrap() = wrong;
        assert!(check_evidence(changed).is_err(), "{pointer}");
    }
    for field in [
        "url",
        "dom",
        "snapshot",
        "tab_id",
        "arguments_sha256",
        "error",
    ] {
        let mut changed = evidence.clone();
        changed["open"][field] = json!("private");
        assert!(check_evidence(changed).is_err(), "{field}");
    }
    let mut complete = complete;
    complete["action"]["args"]["summary"] = json!(coglet_types_current::browser_work::SUMMARY);
    // An expired completion envelope is refused before evidence is retained.
    let mut expired = complete.clone();
    expired["action"]["deadline"] = json!(1u64);
    assert!(
        env.call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":expired,"evidence":evidence})
        )
        .is_err()
    );
    // Source regression: the lease lapses while the evidence transaction waits
    // on the canonical writer; nothing durable may be admitted after it.
    {
        let blocker = rusqlite::Connection::open(env._dir.path().join("kernel.db")).unwrap();
        blocker.execute_batch("BEGIN IMMEDIATE").unwrap();
        let live_until = env.remote.lease.as_ref().unwrap().until;
        env.remote.lease.as_mut().unwrap().until = Instant::now() + Duration::from_millis(150);
        let release = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(400));
            blocker.execute_batch("COMMIT").unwrap();
        });
        let late = env.call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":complete,"evidence":evidence}),
        );
        release.join().unwrap();
        env.remote.lease.as_mut().unwrap().until = live_until;
        assert!(late.is_err());
        for t in ["work_browser_receipts", "work_browser_operations"] {
            let n: i64 = env
                .store
                .db
                .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
                .unwrap();
            assert_eq!(n, 0, "no {t} after lease lapse");
        }
    }
    // After an effect poll began, a failure without the fixed effect-unknown
    // marker cannot become the original's terminal.
    {
        let mut bare = complete.clone();
        bare["action"]["args"]["status"] = json!("failed");
        bare["action"]["args"]["summary"] = json!("");
        bare["action"]["args"]["error"] = json!({"code":"unavailable",
            "message":"Browser work did not complete.","retryable":false});
        assert!(
            env.call(
                &session,
                &e,
                "intent.complete",
                json!({"owner_lifetime":lease,"clock":1000,"act":bare,"evidence":null})
            )
            .is_err(),
            "uncertain effect must keep its unknown marker"
        );
    }
    let count = |t: &str| -> i64 {
        env.store
            .db
            .query_row(&format!("SELECT COUNT(*) FROM {t}"), [], |r| r.get(0))
            .unwrap()
    };
    assert_eq!(
        count("work_browser_receipts"),
        0,
        "expired envelope retains no evidence"
    );
    assert_eq!(count("work_browser_operations"), 0);
    // Changed correlation, changed immutable Work deadline, or private success text is
    // refused before evidence or the rejected envelope is written.
    for (pointer, wrong) in [
        ("/action/correlation_id", json!("7".repeat(32))),
        ("/action/args/deadline", json!(19_000_000u64)),
        (
            "/action/args/summary",
            json!("opened https://example.com/private"),
        ),
    ] {
        let mut changed = complete.clone();
        *changed.pointer_mut(pointer).unwrap() = wrong;
        assert!(
            env.call(
                &session,
                &e,
                "intent.complete",
                json!({"owner_lifetime":lease,"clock":1000,"act":changed,"evidence":evidence})
            )
            .is_err(),
            "{pointer}"
        );
    }
    let rejected: i64 = env
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM work_adapter_actions WHERE envelope LIKE '%private%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(rejected, 0, "rejected private text is never persisted");
    // Original tuple mismatch (deadline) is refused before evidence is retained.
    let mut moved = complete.clone();
    moved["action"]["args"]["deadline"] = json!(args["deadline"].as_u64().unwrap() + 1);
    assert!(
        env.call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":moved,"evidence":evidence})
        )
        .is_err()
    );
    let retained: i64 = env
        .store
        .db
        .query_row("SELECT COUNT(*) FROM work_browser_receipts", [], |r| {
            r.get(0)
        })
        .unwrap();
    assert_eq!(retained, 0, "mismatched tuple retains no evidence");
    let origin_before: (String, String) = env
        .store
        .db
        .query_row(
            "SELECT body, state FROM work_router_items WHERE role='origin'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    let reply = env
        .call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,
        "clock":1000,"act":complete,"evidence":evidence}),
        )
        .unwrap();
    let event = &reply["event"];
    assert_eq!(event["kind"], "intent.report");
    // Retained report delivery is uncertain admission, never permission to
    // redeliver the same report.
    let retry = env
        .call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":complete,"evidence":evidence}),
        )
        .unwrap();
    assert!(
        retry["event"].is_null(),
        "retained report is not redelivered"
    );
    // Simulate a transient failure of the origin join after the executor
    // terminal committed: the identical retry finishes the join, nothing else.
    let executor_terminal: String = env
        .store
        .db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role='executor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    env.store
        .db
        .execute_batch(
            "DROP TRIGGER work_router_items_immutable;
             DROP TRIGGER work_browser_deliveries_d;
             DELETE FROM work_browser_deliveries WHERE role='origin';",
        )
        .unwrap();
    env.store
        .db
        .execute(
            "UPDATE work_router_items SET terminal=NULL, terminal_digest=NULL, body=?1, state=?2, remote_terminal=0 WHERE role='origin'",
            [&origin_before.0, &origin_before.1],
        )
        .unwrap();
    // A fresh action id is NOT the accepted completion: recovery never mints a
    // second accepted completion for the same original.
    let mut fresh = complete.clone();
    fresh["action"]["id"] = json!("7".repeat(32));
    assert!(
        env.call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":fresh,"evidence":evidence}),
        )
        .is_err()
    );
    let resumed = env
        .call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":complete,"evidence":evidence}),
        )
        .unwrap();
    assert_eq!(resumed["event"]["kind"], "intent.report");
    // The synthetic pre-delivery failure removed the first retained event, so
    // the receiver acknowledges the one event actually retained by the resume.
    let event = &resumed["event"];
    let after: String = env
        .store
        .db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role='executor'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(after, executor_terminal, "no second executor terminal");
    let mut provider = begin(1);
    provider["poll"]["kind"] = json!("provider");
    assert_eq!(
        env.call(&session, &o, "poll.begin", provider.clone())
            .unwrap()["refused"],
        provider["poll"]
    );
    let receipt = json!({"tuple":tuple(&event["payload"]).unwrap(),"request_digest":digest(args).unwrap(),
        "request_action":request,"correlation":event["correlation_id"],"report_sha256":digest(&event["payload"]).unwrap(),
        "event_sha256":digest(event).unwrap(),"source":event["source"],"grant_epoch":1,
        "receiver":o,"receiver_revision":"a".repeat(64),"receiver_code_generation":1,
        "receiver_wasm_sha256":"9".repeat(64),"binding":binding});
    for (field, wrong) in [
        ("source", json!(format!("surface:{}", "f".repeat(64)))),
        ("grant_epoch", json!(4)),
        ("correlation", json!("7".repeat(32))),
        ("event_sha256", json!("b".repeat(64))),
    ] {
        let mut changed = receipt.clone();
        changed[field] = wrong;
        assert!(
            env.call(
                &session,
                &o,
                "intent.report.ack",
                json!({"owner_lifetime":lease,"clock":1000,"receipt":changed})
            )
            .is_err(),
            "{field}"
        );
    }
    assert!(
        env.call(
            &session,
            &e,
            "intent.assign.ack",
            json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt})
        )
        .is_err()
    );
    env.call(
        &session,
        &o,
        "intent.report.ack",
        json!({"owner_lifetime":lease,"clock":1000,"receipt":receipt}),
    )
    .unwrap();
    // A lost completion reply may be reconciled after the receiver ACK, but
    // must not deliver the already admitted report to the compiled Face again.
    let replay = env
        .call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":complete,"evidence":evidence}),
        )
        .unwrap();
    assert!(replay["event"].is_null());
    assert_eq!(replay["seq"], reply["seq"]);
    env.call(&session, &o, "poll.begin", provider.clone())
        .unwrap();
    assert!(cancel().is_err());
    let mut done = resolve(1);
    done["poll"] = provider["poll"].clone();
    // An acknowledged pre-entry failure quiesces custody but burns the cursor.
    done["progress"] = json!("failed");
    env.call(&session, &o, "poll.resolve", done).unwrap();
    provider["poll"]["ordinal"] = json!(2);
    assert_eq!(
        env.call(&session, &o, "poll.begin", provider.clone())
            .unwrap()["refused"],
        provider["poll"]
    );
    assert_eq!(cancel().unwrap(), 2);
    assert_eq!(advance().unwrap(), 1);
}

#[tokio::test]
async fn remote_lease_lapse_settles_originals_unknown_and_late_receipts_are_audit_only() {
    let endpoint = || {
        Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
    };
    let hub = endpoint().await.unwrap();
    let device = endpoint().await.unwrap();
    let mut env = Env::new(hub.id(), device.id());
    let kernel = Kernel::open(env._dir.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device.id(), Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let (session, _peer) = connect(&hub, &device, &kernel, Some(invite)).await;
    let (o, e) = (env.origin.clone(), env.executor.clone());
    let act = env.request_act(1, &e);
    env.open(&session).unwrap();
    let lease = "a".repeat(32);
    env.call(
        &session,
        &o,
        "intent.request",
        json!({"owner_lifetime":lease,"clock":1000,"act":act}),
    )
    .unwrap();
    // The Mini lost the link: its lease lapses with the original unfinished.
    env.remote.lease.as_mut().unwrap().until = Instant::now() - Duration::from_secs(1);
    let late = || json!({"owner_lifetime":lease,"clock":1000,"act":act});
    assert!(matches!(
        env.call(&session, &o, "intent.request", late()),
        Err(Error::Unavailable)
    ));
    assert!(env.remote.lease.is_none());
    // Both roles are settled failed/nonretryable/effect-unknown and fenced.
    let rows: Vec<(String, i64, String)> = {
        let mut q = env
            .store
            .db
            .prepare("SELECT role,cancel,terminal FROM work_router_items ORDER BY role")
            .unwrap();
        q.query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?)))
            .unwrap()
            .collect::<std::result::Result<_, _>>()
            .unwrap()
    };
    assert_eq!(rows.len(), 2);
    for (_, cancel, terminal) in rows {
        let t: Value = serde_json::from_str(&terminal).unwrap();
        assert_eq!(cancel, 1);
        assert_eq!(t["status"], "failed");
        assert_eq!(t["error"]["retryable"], false);
        assert_eq!(t["error"]["details"]["effect"], "unknown");
    }
    // A late completion from the lapsed owner can never settle the original.
    let mut report = tuple(&act["action"]["args"]).unwrap();
    report["status"] = json!("succeeded");
    report["summary"] = json!("Opened the requested page.");
    let complete = json!({"grant_epoch":1,"action":{"coglet":e,"id":"6".repeat(32),
        "capability":"intent.complete","args":report,"deadline":20_000_000u64,
        "correlation_id":"5".repeat(32)}});
    assert!(
        env.call(
            &session,
            &e,
            "intent.complete",
            json!({"owner_lifetime":lease,"clock":1000,"act":complete,"evidence":null})
        )
        .is_err()
    );
    // The late receipt is recorded audit-only; terminals/fences are untouched.
    let audited: i64 = env
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE record LIKE '%browser_remote.late%audit_only%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert!(audited >= 1, "late receipt must leave an audit-only record");
    // A mismatched tuple is NOT recorded as a late receipt of the original.
    let before = audited;
    let mut forged = act.clone();
    forged["action"]["args"]["turn"] = json!("forged-turn");
    let _ = env.call(
        &session,
        &o,
        "intent.request",
        json!({"owner_lifetime":lease,"clock":1000,"act":forged}),
    );
    let after: i64 = env
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM audit WHERE record LIKE '%browser_remote.late%audit_only%'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(
        before, after,
        "mismatched tuple must not be audited as the original"
    );
    let unchanged: i64 = env
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM work_router_items WHERE json_extract(terminal,'$.status')='failed' AND cancel=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unchanged, 2);
}

#[test]
fn fixed_failure_vocabulary_refuses_private_text_and_extra_fields() {
    use super::browser_remote::fixed_failure;
    let ok = json!({"status":"failed","summary":"","error":{"code":"unavailable",
        "message":"Browser work did not complete.","retryable":false,
        "details":{"effect":"unknown"}}});
    assert!(fixed_failure(&ok));
    let mut bad = ok.clone();
    bad["error"]["message"] = json!("PRIVATE https://example.com/private");
    assert!(!fixed_failure(&bad));
    let mut retry = ok.clone();
    retry["error"]["retryable"] = json!(true);
    assert!(!fixed_failure(&retry));
    let mut detail = ok.clone();
    detail["error"]["details"] = json!({"effect":"unknown","url":"https://x"});
    assert!(!fixed_failure(&detail));
    let mut extra = ok.clone();
    extra["error"]["url"] = json!("https://x");
    assert!(!fixed_failure(&extra));
    let mut win = ok;
    win["status"] = json!("succeeded");
    assert!(!fixed_failure(&win));
}

#[tokio::test]
async fn hub_restart_open_settles_orphaned_originals_unknown() {
    let endpoint = || {
        Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
    };
    let hub = endpoint().await.unwrap();
    let device = endpoint().await.unwrap();
    let mut env = Env::new(hub.id(), device.id());
    let kernel = Kernel::open(env._dir.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device.id(), Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let (session, _peer) = connect(&hub, &device, &kernel, Some(invite)).await;
    let (o, e) = (env.origin.clone(), env.executor.clone());
    let act = env.request_act(1, &e);
    env.open(&session).unwrap();
    let lease = "a".repeat(32);
    env.call(
        &session,
        &o,
        "intent.request",
        json!({"owner_lifetime":lease,"clock":1000,"act":act}),
    )
    .unwrap();
    // Hub restart: the in-memory lease is gone; the Store still holds the original.
    env.remote.lease = None;
    env.open(&session).unwrap();
    let unknown: i64 = env
        .store
        .db
        .query_row(
            "SELECT COUNT(*) FROM work_router_items WHERE json_extract(terminal,'$.error.details.effect')='unknown' AND cancel=1",
            [],
            |r| r.get(0),
        )
        .unwrap();
    assert_eq!(unknown, 2);
}

#[test]
fn closed_completion_refuses_free_text_code_and_extra_fields() {
    let tuple = json!({"request":"r","owner":"o","executor":"e","turn":"t","call":"c","epoch":1,"deadline":9});
    let failure = |code: &str| {
        let mut a = tuple.clone();
        a["status"] = json!("failed");
        a["summary"] = json!("");
        a["error"] =
            json!({"code":code,"message":"Browser work did not complete.","retryable":false});
        a
    };
    assert!(super::closed_completion(&failure("unavailable")));
    assert!(!super::closed_completion(&failure(
        "https://example.com/private"
    )));
    let mut extra = failure("unavailable");
    extra["url"] = json!("https://example.com/");
    assert!(!super::closed_completion(&extra));
}

#[tokio::test]
async fn routine_owner_lifetime_churn_does_not_exhaust_epoch_capacity() {
    let endpoint = || {
        Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
    };
    let hub = endpoint().await.unwrap();
    let device = endpoint().await.unwrap();
    let mut env = Env::new(hub.id(), device.id());
    let kernel = Kernel::open(env._dir.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device.id(), Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let (session, _peer) = connect(&hub, &device, &kernel, Some(invite)).await;
    // 600 lifetimes = 1200 pins: the former 1024 Store-wide cap (512 lifetimes)
    // would have refused routine 30 s lease churn here.
    for _ in 0..600 {
        env.remote.lease = None;
        env.open(&session).unwrap();
    }
}

#[tokio::test]
async fn replayed_request_returns_the_one_reserved_outcome_sequence() {
    let endpoint = || {
        Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
    };
    let hub = endpoint().await.unwrap();
    let device = endpoint().await.unwrap();
    let mut env = Env::new(hub.id(), device.id());
    let kernel = Kernel::open(env._dir.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device.id(), Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let (session, _peer) = connect(&hub, &device, &kernel, Some(invite)).await;
    let (o, e) = (env.origin.clone(), env.executor.clone());
    let act = env.request_act(1, &e);
    env.open(&session).unwrap();
    let lease = "a".repeat(32);
    let body = json!({"owner_lifetime":lease,"clock":1000,"act":act});
    let first = env
        .call(&session, &o, "intent.request", body.clone())
        .unwrap();
    let again = env.call(&session, &o, "intent.request", body).unwrap();
    assert!(first["seq"].is_u64());
    assert_eq!(first["seq"], again["seq"]);
    assert!(again["event"].is_null(), "a replay never redispatches");
}
