use coglet_llm::{
    Call, Completion, Gateway, Provider, Route,
    driver::{Receiver, StepTarget},
    handoff::ProviderHandoff,
    recovery::RequestState,
};
use coglet_runtime::{LocalReceiver, Result, RuntimeService};
use serde_json::{Value, json};
use std::{
    cell::Cell,
    collections::BTreeMap,
    path::Path,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant},
};

struct Link<'a>(LocalReceiver<'a>);
impl Receiver for Link<'_> {
    fn authorize(&mut self, coglet: &str) -> Result<()> {
        self.0.authorize(coglet)
    }
    fn deliver(&mut self, message: &Value) -> Result<()> {
        self.0
            .deliver(message)
            .inspect_err(|error| eprintln!("deliver: {error}; {message}"))
    }
    fn inbox_line(&mut self, id: &str) -> Result<Option<Vec<u8>>> {
        self.0.inbox_line(id)
    }
}

fn setup() -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|case| case["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|path, _| !path.starts_with("/data/"));
    setup
}
fn open(path: &Path, setup: &Value) -> RuntimeService {
    let mut service = RuntimeService::open(path, setup, 16).unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    service.managed_start().unwrap();
    service
        .enqueue(setup["inputs"]["events"][0].clone())
        .unwrap();
    let mut script = setup["guest_script"].clone();
    script["calls"] = json!([{"op":"llm","argument":record(1)["llm_requests"][0],"result":0}]);
    let committed = service
        .run_next(
            &setup["inputs"],
            &mut coglet_runtime::MockEngine::new(script),
        )
        .unwrap()
        .unwrap();
    assert_eq!(committed["journal"]["status"], "committed");
    assert_eq!(
        committed["journal"]["llm_requests"],
        record(1)["llm_requests"]
    );
    service
}
fn gateway(path: &Path) -> Gateway {
    Gateway::open(
        path,
        BTreeMap::from([(
            "small".into(),
            Route {
                provider: "test".into(),
                ceiling: 10,
            },
        )]),
    )
    .unwrap()
}
fn record(id: u64) -> Value {
    json!({"status":"committed","llm_requests":[{"id":format!("{id:032x}"),"correlation_id":"c".repeat(32),
        "capability":"llm.complete","model":"small","input":{"prompt":"synthetic"}}]})
}
fn bind(
    gateway: &mut Gateway,
    setup: &Value,
    router: &str,
    receiver: &mut impl Receiver,
    id: u64,
) -> Result<()> {
    gateway
        .bind_step(
            &StepTarget {
                coglet: setup["manifest"]["id"].as_str().unwrap(),
                router,
                target: "local-runtime",
                trace: &"d".repeat(32),
                step: id,
                seq_floor: 0,
            },
            &record(id),
            receiver,
        )
        .map(|_| ())
}
fn answer(call: &Call) -> Completion {
    Completion {
        reply: json!({"request_id":call.request["id"],"status":"succeeded","output":{"text":"hello λ"}}),
        cost: 7,
    }
}
struct Immediate(usize);
impl Provider for Immediate {
    fn complete(&mut self, call: &Call) -> coglet_llm::Result<Completion> {
        self.0 += 1;
        Ok(answer(call))
    }
}

#[test]
fn local_receiver_exact_inbox_dedup_and_gateway_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let path = dir.path().join("runtime.wal");
    let db = dir.path().join("gateway.db");
    let mut service = open(&path, &setup);
    let mut gateway = gateway(&db);
    let coglet = setup["manifest"]["id"].as_str().unwrap();
    gateway.set_budget(coglet, 100).unwrap();
    let router = format!("hub:{}", "1".repeat(64));
    let current = |_: &str| Ok(());
    let mut provider = Immediate(0);
    let mut receiver = Link(service.local_receiver(&router, &current));
    assert!(receiver.authorize("wrong-runtime").is_err());
    bind(&mut gateway, &setup, &router, &mut receiver, 1).unwrap();
    let report = gateway.pump(100, &mut receiver, &mut provider).unwrap();
    assert_eq!(report.confirmed, [format!("{:032x}", 1)], "{report:?}");
    let state = gateway
        .request_state(coglet, &format!("{:032x}", 1))
        .unwrap()
        .unwrap()
        .state;
    let RequestState::ConfirmedInbox { line, .. } = state else {
        panic!("not confirmed")
    };
    let message: Value = serde_json::from_slice(&line).unwrap();
    assert_eq!(message["index"], 0);
    assert_eq!(message["event"]["kind"], "llm.reply");
    assert_eq!(
        message["event"]["payload"]["request_id"],
        format!("{:032x}", 1)
    );
    assert_eq!(message["event"]["correlation_id"], "c".repeat(32));
    assert!(line.ends_with(b"\n"));
    let id = message["id"].as_str().unwrap();
    let mut original = message.clone();
    original.as_object_mut().unwrap().remove("index");
    let mut spoofed = original.clone();
    spoofed["sender"] = json!(format!("hub:{}", "2".repeat(64)));
    spoofed["event"]["source"] = spoofed["sender"].clone();
    assert_eq!(receiver.deliver(&spoofed).unwrap_err(), "permission_denied");
    receiver.deliver(&original).unwrap();
    assert_eq!(receiver.inbox_line(id).unwrap(), Some(line.clone()));
    let mut changed = original.clone();
    changed["event"]["payload"]["output"]["text"] = json!("changed");
    assert_eq!(receiver.deliver(&changed).unwrap_err(), "conflict");
    drop(receiver);
    assert_eq!(service.queued(), 1);
    drop(service);
    drop(gateway);
    let mut service = RuntimeService::open(&path, &setup, 16).unwrap();
    let mut gateway = self::gateway(&db);
    let mut receiver = Link(service.local_receiver(&router, &current));
    receiver.deliver(&original).unwrap();
    assert_eq!(receiver.inbox_line(id).unwrap(), Some(line.clone()));
    gateway.pump(101, &mut receiver, &mut provider).unwrap();
    assert_eq!(provider.0, 1);
    drop(receiver);
    assert_eq!(service.queued(), 1);
    service.managed_start().unwrap();
    let mut engine = coglet_runtime::MockEngine::new(setup["guest_script"].clone());
    let result = service
        .run_next(&setup["inputs"], &mut engine)
        .unwrap()
        .unwrap();
    let events = result["journal"]["events"].as_array().unwrap();
    assert_eq!(events.len(), 1);
    assert_eq!(events[0]["kind"], "runtime.inbox");
    assert_eq!(events[0]["payload"], json!({"index":0,"id":id}));
    assert_eq!(events[0]["correlation_id"], "c".repeat(32));
    assert_eq!(
        hex::decode(
            result["journal"]["output_files"]["/data/inbox.jsonl"]
                .as_str()
                .unwrap()
        )
        .unwrap(),
        line
    );
    assert_eq!(service.queued(), 0);
}

#[test]
fn local_receiver_revoked_apply_callback_cannot_append_or_wake() {
    revoked_apply(0);
    revoked_apply(1);
    revoked_apply(2);
}

#[test]
fn local_receiver_readback_rechecks_current_authority_and_pinned_source() {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let mut service = open(&dir.path().join("runtime.wal"), &setup);
    let router = format!("hub:{}", "1".repeat(64));
    let id = "2".repeat(32);
    let message = json!({"id":id,"sender":router,"event":{"source":router,"kind":"test.message",
        "seq":1,"logical_time":0,"payload":{},"correlation_id":"c".repeat(32)}});
    let allowed = |_: &str| Ok(());
    service
        .local_receiver(&router, &allowed)
        .deliver(&message)
        .unwrap();
    let count = Cell::new(0);
    let revoked_after_read = |target: &str| {
        assert_eq!(target, setup["manifest"]["id"].as_str().unwrap());
        count.set(count.get() + 1);
        if count.get() == 1 {
            Ok(())
        } else {
            Err("permission_denied".into())
        }
    };
    assert_eq!(
        service
            .local_receiver(&router, &revoked_after_read)
            .inbox_line(&id)
            .unwrap_err(),
        "permission_denied"
    );
    assert_eq!(count.get(), 2);
    let other = format!("hub:{}", "3".repeat(64));
    assert_eq!(
        service
            .local_receiver(&other, &allowed)
            .inbox_line(&id)
            .unwrap_err(),
        "permission_denied"
    );
    let mut spoofed = message.clone();
    spoofed["event"]["source"] = json!(other);
    assert_eq!(
        service
            .local_receiver(&router, &allowed)
            .deliver(&spoofed)
            .unwrap_err(),
        "permission_denied"
    );
    assert_eq!(service.queued(), 1);
}

fn revoked_apply(allowed_checks: usize) {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let path = dir.path().join("runtime.wal");
    let mut service = open(&path, &setup);
    let router = format!("hub:{}", "1".repeat(64));
    let count = Cell::new(0);
    let current = |_: &str| {
        count.set(count.get() + 1);
        if count.get() <= allowed_checks {
            Ok(())
        } else {
            Err("permission_denied".into())
        }
    };
    let message = json!({"id":"2".repeat(32),"sender":router,"event":{"source":router,"kind":"test.message",
        "seq":1,"logical_time":0,"payload":{},"correlation_id":"c".repeat(32)}});
    assert_eq!(
        service
            .local_receiver(&router, &current)
            .deliver(&message)
            .unwrap_err(),
        "permission_denied"
    );
    assert!(count.get() > allowed_checks);
    assert_eq!(service.queued(), 0);
    drop(service);
    let mut service = RuntimeService::open(&path, &setup, 16).unwrap();
    let allowed = |_: &str| Ok(());
    let mut receiver = service.local_receiver(&router, &allowed);
    assert_eq!(
        receiver
            .inbox_line(message["id"].as_str().unwrap())
            .unwrap(),
        None
    );
    if allowed_checks == 0 {
        receiver.deliver(&message).unwrap();
    } else {
        assert_eq!(receiver.deliver(&message).unwrap_err(), "permission_denied");
    }
    let denied = |_: &str| Err("permission_denied".into());
    assert!(
        service
            .local_receiver(&router, &denied)
            .inbox_line("unknown")
            .is_err()
    );
}

struct Blocking {
    entered: mpsc::SyncSender<()>,
    resume: mpsc::Receiver<()>,
    hits: Arc<AtomicUsize>,
    before_io: bool,
}
impl Provider for Blocking {
    fn complete(&mut self, _: &Call) -> coglet_llm::Result<Completion> {
        panic!("scoped required")
    }
    fn complete_scoped(
        &mut self,
        call: &Call,
        check: &mut dyn FnMut() -> coglet_llm::Result<()>,
    ) -> coglet_llm::Result<Completion> {
        if !self.before_io {
            check()?;
            self.hits.fetch_add(1, Ordering::SeqCst);
        }
        self.entered.send(()).unwrap();
        self.resume.recv().unwrap();
        if self.before_io {
            check()?;
            self.hits.fetch_add(1, Ordering::SeqCst);
        }
        Ok(answer(call))
    }
}

fn blocked_stop(before_io: bool) {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let path = dir.path().join("runtime.wal");
    let db = dir.path().join("gateway.db");
    let mut service = open(&path, &setup);
    let mut gateway = gateway(&db);
    let coglet = setup["manifest"]["id"].as_str().unwrap();
    gateway.set_budget(coglet, 100).unwrap();
    let router = format!("hub:{}", "1".repeat(64));
    let active = Arc::new(AtomicBool::new(true));
    let current = |_: &str| {
        if active.load(Ordering::SeqCst) {
            Ok(())
        } else {
            Err("permission_denied".into())
        }
    };
    let owned = active.clone();
    let (entered, waiting) = mpsc::sync_channel(1);
    let (resume, blocked) = mpsc::sync_channel(1);
    let hits = Arc::new(AtomicUsize::new(0));
    let mut provider = ProviderHandoff::new(
        Blocking {
            entered,
            resume: blocked,
            hits: hits.clone(),
            before_io,
        },
        1,
        Arc::new(move |_| {
            if owned.load(Ordering::SeqCst) {
                Ok(())
            } else {
                Err("permission_denied".into())
            }
        }),
    )
    .unwrap();
    let mut receiver = Link(service.local_receiver(&router, &current));
    bind(&mut gateway, &setup, &router, &mut receiver, 1).unwrap();
    let report = gateway.pump(100, &mut receiver, &mut provider).unwrap();
    assert_eq!(report.uncertain, [format!("{:032x}", 1)]);
    assert!(report.confirmed.is_empty());
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    active.store(false, Ordering::SeqCst);
    let start = Instant::now();
    assert!(receiver.authorize(coglet).is_err());
    assert_eq!(
        bind(&mut gateway, &setup, &router, &mut receiver, 2).unwrap_err(),
        "permission_denied"
    );
    let report = gateway.pump(101, &mut receiver, &mut provider).unwrap();
    assert!(report.dispatched.is_empty());
    assert!(
        start.elapsed() < Duration::from_secs(1),
        "Stop blocked behind provider"
    );
    drop(receiver);
    drop(service);
    drop(gateway);
    let mut service = RuntimeService::open(&path, &setup, 16).unwrap();
    let mut gateway = self::gateway(&db);
    let mut receiver = Link(service.local_receiver(&router, &current));
    gateway.pump(102, &mut receiver, &mut provider).unwrap();
    assert!(matches!(
        gateway
            .request_state(coglet, &format!("{:032x}", 1))
            .unwrap()
            .unwrap()
            .state,
        RequestState::Uncertain
    ));
    resume.send(()).unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    let outcome = loop {
        if let Some(outcome) = provider.try_recv().unwrap() {
            break outcome;
        }
        assert!(Instant::now() < deadline);
        std::thread::sleep(Duration::from_millis(1));
    };
    assert_eq!(hits.load(Ordering::SeqCst), usize::from(!before_io));
    if before_io {
        assert!(outcome.completion.is_err());
    } else {
        gateway
            .reconcile(
                &outcome.call.coglet,
                outcome.call.request["id"].as_str().unwrap(),
                outcome.completion.unwrap(),
            )
            .unwrap();
        assert_eq!(gateway.ledger(coglet).unwrap().spent, 7);
    }
    let report = gateway.pump(103, &mut receiver, &mut provider).unwrap();
    assert!(report.dispatched.is_empty());
    assert!(report.confirmed.is_empty());
    drop(receiver);
    assert_eq!(service.queued(), 0);
    drop(gateway);
    let mut gateway = self::gateway(&db);
    let mut receiver = Link(service.local_receiver(&router, &|_| Ok(())));
    let report = gateway.pump(104, &mut receiver, &mut provider).unwrap();
    assert!(report.dispatched.is_empty());
    if before_io {
        assert_eq!(report.uncertain, [format!("{:032x}", 1)]);
    } else {
        assert_eq!(report.confirmed, [format!("{:032x}", 1)]);
    }
    assert_eq!(
        hits.load(Ordering::SeqCst),
        usize::from(!before_io),
        "reopen resent uncertain claim"
    );
    drop(receiver);
    assert_eq!(service.queued(), usize::from(!before_io));
}

#[test]
fn local_receiver_blocked_provider_stop_retains_late_completion_without_resend() {
    blocked_stop(false);
}

#[test]
fn local_receiver_worker_rechecks_owned_authority_after_blocking_lookup() {
    blocked_stop(true);
}
