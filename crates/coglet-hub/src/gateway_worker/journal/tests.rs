use super::*;
use crate::Kernel;
use coglet_proto::transport::{ALPN, OperationHandler, RequestContext, Role};
use iroh::{Endpoint, endpoint::presets};
use std::{
    pin::Pin,
    sync::{Mutex, atomic::AtomicUsize},
};

struct Peer {
    records: Mutex<Vec<Value>>,
    mode: AtomicUsize,
    seen: Mutex<Vec<Value>>,
    entered: tokio::sync::Notify,
    release: tokio::sync::Notify,
}
impl OperationHandler for Peer {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(request.clone());
            let mode = self.mode.load(Ordering::SeqCst);
            if mode == 5 {
                self.entered.notify_one();
                self.release.notified().await;
            }
            let path = request["params"]["path"].as_str().unwrap();
            let step: usize = path.strip_prefix("@step/").unwrap().parse().unwrap();
            let records = self.records.lock().unwrap();
            let Some(record) = records.get(step) else {
                return json!({"type":"error","correlation_id":request["correlation_id"],"error":{"code":"not_found","message":"absent","retryable":false}});
            };
            let text = serde_json::to_string(record).unwrap();
            let offset = request["params"]["offset"].as_u64().unwrap() as usize;
            let end = (offset + 1024).min(text.len());
            let (page, next, eof) = match mode {
                1 => ("".to_owned(), offset, false),
                2 => (text[offset..end].to_owned(), end + 1, end == text.len()),
                3 => ("x".repeat(65537), offset + 65537, true),
                4 => ("{".to_owned(), 1, true),
                _ => (text[offset..end].to_owned(), end, end == text.len()),
            };
            json!({"type":"reply","correlation_id":request["correlation_id"],"result":{"text":page,"next_offset":next,"eof":eof,"step":step,"snapshot_hash":"0".repeat(64)}})
        })
    }
}
struct Fixture {
    _root: tempfile::TempDir,
    hub: Endpoint,
    device: Endpoint,
    service: Arc<Service>,
    local: Session,
    _remote: Session,
    peer: Arc<Peer>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    settings: Settings,
}
impl Drop for Fixture {
    fn drop(&mut self) {
        for task in &self.tasks {
            task.abort();
        }
    }
}
fn records() -> (Settings, Vec<Value>) {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "llm")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["version"] = json!("1.0");
    let mut settings = super::super::tests::settings();
    settings.origin =
        GatewayOriginPin::from_setup(&setup, setup["inputs"]["trace_id"].as_str().unwrap().into())
            .unwrap();
    let mut runtime = coglet_runtime::Runtime::from_fixture(&setup).unwrap();
    let record = runtime
        .step(
            &setup["inputs"],
            &mut coglet_runtime::MockEngine::new(setup["guest_script"].clone()),
        )
        .unwrap()["journal"]
        .clone();
    assert_eq!(record["status"], "committed");
    assert!(!record["llm_requests"].as_array().unwrap().is_empty());
    (settings, vec![record])
}
impl Fixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let make = || async {
            Endpoint::builder(presets::Minimal)
                .clear_ip_transports()
                .bind_addr("127.0.0.1:0")
                .unwrap()
                .alpns(vec![ALPN.to_vec()])
                .bind()
                .await
                .unwrap()
        };
        let hub = make().await;
        let device = make().await;
        let kernel = Kernel::open(root.path(), hub.id(), Arc::new(|| Some(10))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(device.id(), Duration::from_secs(60), vec![])
            .await
            .unwrap();
        let service = Arc::new(Service::unprovisioned(kernel.clone()));
        let (outgoing, incoming) = tokio::join!(device.connect(hub.addr(), ALPN), async {
            hub.accept().await.unwrap().await.unwrap()
        });
        let remote = Session::new(outgoing.unwrap(), device.id(), Role::Device).unwrap();
        let local = Session::new(incoming, hub.id(), Role::Hub).unwrap();
        let serving = local.clone();
        let server = tokio::spawn(async move {
            let _ = serving.serve(Arc::new(kernel)).await;
        });
        let enrolled = remote.request(json!({"method":"hub.enroll","target":null,"correlation_id":"11".repeat(16),"timeout_ms":5000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
        assert_eq!(enrolled["type"], "reply");
        service.attach(local.clone()).unwrap();
        let (mut settings, records) = records();
        settings.device = device.id().to_string();
        let peer = Arc::new(Peer {
            records: Mutex::new(records),
            mode: AtomicUsize::new(0),
            seen: Mutex::new(vec![]),
            entered: tokio::sync::Notify::new(),
            release: tokio::sync::Notify::new(),
        });
        let p = peer.clone();
        let r = remote.clone();
        let client = tokio::spawn(async move {
            let _ = r.serve(p).await;
        });
        Self {
            _root: root,
            hub,
            device,
            service,
            local,
            _remote: remote,
            peer,
            tasks: vec![server, client],
            settings,
        }
    }
    fn journal(&self) -> Journal {
        Journal::new(
            &self.service,
            self.local.clone(),
            self.settings.origin.clone(),
            Arc::new(AtomicBool::new(false)),
        )
        .unwrap()
    }
}
async fn read(journal: Journal, settings: Settings) -> (Journal, Result<Option<AcquiredStep>>) {
    let handle = tokio::runtime::Handle::current();
    tokio::task::spawn_blocking(move || {
        let result = journal.read_checked(&handle, &settings, || Ok(()));
        (journal, result)
    })
    .await
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_journal_acquires_actual_request_and_retries_before_durable_accept() {
    let f = Fixture::new().await;
    let (j, step) = read(f.journal(), f.settings.clone()).await;
    let step = step.unwrap().unwrap();
    assert_eq!(step.step(), 0);
    assert_eq!(step.record(), &f.peer.records.lock().unwrap()[0]);
    assert!(
        f.peer.seen.lock().unwrap().len() > 1,
        "actual multipage acquisition"
    );
    assert_eq!(j.next, 0, "acquisition is not durable consumer acceptance");
    let original = step.record().clone();
    drop(step); // Represents consumer transaction refusal: no accept.
    let (mut j, repeated) = read(j, f.settings.clone()).await;
    let repeated = repeated.unwrap().unwrap();
    assert_eq!(repeated.record(), &original);
    let request = original["llm_requests"][0].clone();
    struct Receiver;
    impl coglet_llm::driver::Receiver for Receiver {
        fn authorize(&mut self, _: &str) -> Result<()> {
            Ok(())
        }
        fn deliver(&mut self, _: &Value) -> Result<()> {
            panic!("no provider/reply delivery")
        }
        fn inbox_line(&mut self, _: &str) -> Result<Option<Vec<u8>>> {
            panic!("no provider/reply delivery")
        }
    }
    let path = f._root.path().join("source-ledger.db");
    let routes = BTreeMap::from([(
        request["model"].as_str().unwrap().into(),
        Route {
            provider: "synthetic".into(),
            ceiling: 1,
        },
    )]);
    let target = StepTarget {
        coglet: &f.settings.origin.coglet,
        router: &f.settings.actor,
        target: &f.settings.device,
        trace: &f.settings.origin.trace_id,
        step: 0,
        seq_floor: 0,
    };
    let mut gateway = Gateway::open(&path, routes.clone()).unwrap();
    assert_eq!(
        gateway
            .bind_step(&target, repeated.record(), &mut Receiver)
            .unwrap(),
        vec![request["id"].as_str().unwrap()]
    );
    j.accept(repeated).unwrap();
    assert_eq!(j.next, 1);
    assert_eq!(j.previous, original["record_hash"]);
    let (_, absent) = read(j, f.settings.clone()).await;
    assert!(absent.unwrap().is_none());
    drop(gateway);
    // Real SQLite reopen + fresh source owner re-acquires exactly step zero.
    let mut gateway = Gateway::open(&path, routes).unwrap();
    let (mut restarted, step) = read(f.journal(), f.settings.clone()).await;
    let step = step.unwrap().unwrap();
    gateway
        .bind_step(&target, step.record(), &mut Receiver)
        .unwrap();
    restarted.stop.store(true, Ordering::SeqCst);
    assert_eq!(restarted.accept(step).err().unwrap(), ACQUISITION_CANCELLED);
    assert_eq!(
        restarted.next, 0,
        "post-bind cancellation is not acceptance"
    );
    // The original binding is still recoverable, not erased or reallocated.
    let (mut restarted, step) = read(f.journal(), f.settings.clone()).await;
    let step = step.unwrap().unwrap();
    gateway
        .bind_step(&target, step.record(), &mut Receiver)
        .unwrap();
    restarted.accept(step).unwrap();
    let sql = rusqlite::Connection::open(path).unwrap();
    assert_eq!(
        sql.query_row("SELECT count(*) FROM driver_bindings", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        sql.query_row("SELECT count(*) FROM requests", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        0,
        "binding does not authorize provider admission"
    );
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_journal_rejects_malformed_pages_origin_and_self_hashed_chain() {
    let f = Fixture::new().await;
    for mode in 1..=4 {
        f.peer.mode.store(mode, Ordering::SeqCst);
        let (j, result) = read(f.journal(), f.settings.clone()).await;
        assert!(result.is_err(), "page mode {mode}");
        assert_eq!(j.next, 0);
    }
    f.peer.mode.store(0, Ordering::SeqCst);
    let original = f.peer.records.lock().unwrap()[0].clone();
    for field in [
        "trace_id",
        "coglet",
        "code_hash",
        "manifest_hash",
        "previous",
        "step",
    ] {
        let mut wrong = original.clone();
        wrong[field] = match field {
            "step" => json!(1),
            "coglet" => json!(format!("coglet:{}", "f".repeat(64))),
            "trace_id" => json!("f".repeat(32)),
            _ => json!("f".repeat(64)),
        };
        let mut unhashed = wrong.clone();
        unhashed.as_object_mut().unwrap().remove("record_hash");
        wrong["record_hash"] = json!(coglet_runtime::digest(
            &coglet_runtime::cbor(&unhashed).unwrap()
        ));
        f.peer.records.lock().unwrap()[0] = wrong;
        let (j, result) = read(f.journal(), f.settings.clone()).await;
        assert!(result.is_err(), "self-hashed {field}");
        assert_eq!(j.next, 0);
    }
    f.peer.records.lock().unwrap()[0] = original;
    let (_, valid) = read(f.journal(), f.settings.clone()).await;
    assert!(
        valid.unwrap().is_some(),
        "authorized positive after all refusals"
    );
    let mut foreign = f.settings.clone();
    foreign.origin.code_tree_hash = "f".repeat(64);
    let (_, result) = read(f.journal(), foreign).await;
    assert!(result.is_err());
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_journal_pending_poll_and_decoded_accept_refuse_retired_source() {
    let f = Fixture::new().await;
    let (mut j, acquired) = read(f.journal(), f.settings.clone()).await;
    let acquired = acquired.unwrap().unwrap();
    f.service.attach(f.local.clone()).unwrap(); // Same TLS/token still retires pin.
    assert!(j.accept(acquired).is_err());
    assert_eq!(j.next, 0);
    assert!(
        Journal::new(
            &f.service,
            f._remote.clone(),
            f.settings.origin.clone(),
            Arc::new(AtomicBool::new(false))
        )
        .is_err()
    );
    f.peer.mode.store(5, Ordering::SeqCst);
    let j = f.journal();
    let request = json!({"method":"manage.read","target":f.settings.origin.coglet,"correlation_id":"ab".repeat(16),"timeout_ms":5000,"context":{"actor":f.settings.actor},"params":{"path":"@step/0","offset":0,"limit":65536}});
    let pending = j.request(request, Instant::now() + Duration::from_secs(5));
    tokio::pin!(pending);
    tokio::select! {
        _ = &mut pending => panic!("peer must actually pause the operation"),
        _ = f.peer.entered.notified() => {}
    }
    f.service.attach(f.local.clone()).unwrap();
    f.peer.release.notify_one();
    assert_eq!(
        pending.await.unwrap_err(),
        "gateway connection lost or replaced"
    );
    let before = f.peer.seen.lock().unwrap().len();
    assert!(j.check(Instant::now() + Duration::from_secs(1)).is_err());
    assert_eq!(f.peer.seen.lock().unwrap().len(), before);
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_journal_pending_read_cancellation_is_not_cursor_acceptance() {
    let f = Fixture::new().await;
    let j = f.journal();
    f.peer.mode.store(5, Ordering::SeqCst);
    let request = json!({"method":"manage.read","target":f.settings.origin.coglet,"correlation_id":"ab".repeat(16),"timeout_ms":5000,"context":{"actor":f.settings.actor},"params":{"path":"@step/0","offset":0,"limit":65536}});
    let pending = j.request(request, Instant::now() + Duration::from_secs(3));
    tokio::pin!(pending);
    tokio::select! {
        _ = &mut pending => panic!("peer must actually hold the read"),
        _ = f.peer.entered.notified() => {}
    }
    j.stop.store(true, Ordering::SeqCst);
    // No transport wake: the owned page deadline must release shutdown itself.
    assert_eq!(pending.await.err().unwrap(), ACQUISITION_CANCELLED);
    assert_eq!(j.next, 0);
    assert_eq!(f.peer.seen.lock().unwrap().len(), 1);
    f.peer.release.notify_one();
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_journal_cancel_deadline_and_consumer_failure_never_advance() {
    let f = Fixture::new().await;
    let j = f.journal();
    assert!(j.check(Instant::now()).is_err());
    j.stop.store(true, Ordering::SeqCst);
    let (j, result) = read(j, f.settings.clone()).await;
    assert_eq!(result.err().unwrap(), "gateway acquisition cancelled");
    assert_eq!(j.next, 0);
    assert!(f.peer.seen.lock().unwrap().is_empty());
    let j = f.journal();
    let handle = tokio::runtime::Handle::current();
    let s = f.settings.clone();
    let (j, result) = tokio::task::spawn_blocking(move || {
        let result = j.read_checked(&handle, &s, || Err("readiness refused: unavailable".into()));
        (j, result)
    })
    .await
    .unwrap();
    assert_eq!(result.err().unwrap(), "readiness refused: unavailable");
    assert_eq!(j.next, 0);
    assert!(f.peer.seen.lock().unwrap().is_empty());
    let (j, result) = read(j, f.settings.clone()).await;
    assert!(result.unwrap().is_some());
    assert_eq!(j.next, 0);
    f.device.close().await;
    f.hub.close().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn authenticated_journal_waits_out_a_briefly_busy_session_registry() {
    let f = Fixture::new().await;
    let stop = AtomicBool::new(false);
    let device = f.device.id().to_string();
    // Another Hub task holds the registry until `run` returns, or only for a moment.
    let held = |momentary: bool, run: &dyn Fn()| {
        std::thread::scope(|scope| {
            let (held_tx, held_rx) = std::sync::mpsc::sync_channel(1);
            let (done_tx, done_rx) = std::sync::mpsc::sync_channel::<()>(1);
            let service = &f.service;
            scope.spawn(move || {
                service.while_sessions_held(|| {
                    held_tx.send(()).unwrap();
                    let limit = Duration::from_millis(if momentary { 100 } else { 10_000 });
                    let _ = done_rx.recv_timeout(limit);
                });
            });
            held_rx.recv().unwrap();
            run();
            let _ = done_tx.send(());
        });
    };
    let busy = |run: &dyn Fn()| held(false, run);
    let briefly_busy = |run: &dyn Fn()| held(true, run);
    // The fence for provider effects still refuses at once.
    busy(&|| assert!(f.service.pin_gateway_session(&device).is_err()));
    briefly_busy(&|| drop(f.journal()));
    let j = f.journal();
    briefly_busy(&|| j.check(Instant::now() + Duration::from_secs(3)).unwrap());
    // A deadline ends the wait, and is not reported as a lost connection.
    busy(&|| {
        assert_eq!(
            j.check(Instant::now() + Duration::from_millis(10))
                .unwrap_err(),
            "gateway read deadline"
        )
    });
    // So does a stop that arrives in the middle of the wait.
    busy(&|| {
        std::thread::scope(|scope| {
            scope.spawn(|| {
                std::thread::sleep(Duration::from_millis(50));
                stop.store(true, Ordering::SeqCst);
            });
            let control = Control {
                deadline: Instant::now() + Duration::from_secs(5),
                cancelled: &stop,
            };
            assert_eq!(
                f.service
                    .pin_gateway_session_waiting(&device, &control)
                    .err(),
                Some(coglet_llm::pool_http::Error::Cancelled)
            );
        });
    });
    f.device.close().await;
    f.hub.close().await;
}
