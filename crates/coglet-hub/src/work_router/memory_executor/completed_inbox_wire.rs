//! Actual authenticated Session + production factory/fence; scripted peer only,
//! not receiving runtime/native/private-service qualification.
use super::*;
use coglet_proto::transport::{ALPN, OperationHandler, RequestContext, Role, Session};
use std::{future::Future, pin::Pin};
struct Peer {
    message: Value,
    seen: Mutex<Vec<Value>>,
}
impl OperationHandler for Peer {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(request.clone());
            let id = &request["correlation_id"];
            let result = match request["method"].as_str().unwrap() {
                "hub.inbox" => {
                    assert_eq!(request["params"]["message"], self.message);
                    json!({"operation_id":id,"state":"queued","step":null,"error":null})
                }
                "hub.receipt" => {
                    json!({"operation_id":self.message["id"],"state":"applied","step":0,"error":null})
                }
                "manage.read" => {
                    let mut line = self.message.clone();
                    line["index"] = json!(7);
                    let text = format!("{}\n", serde_json::to_string(&line).unwrap());
                    assert_eq!(request["params"]["offset"], 0);
                    json!({"text":text,"next_offset":text.len(),"eof":true,"step":0,"snapshot_hash":"0".repeat(64)})
                }
                _ => panic!("unexpected request {request}"),
            };
            json!({"type":"reply","correlation_id":id,"result":result})
        })
    }
}
struct Servers(
    Vec<tokio::task::JoinHandle<std::result::Result<(), coglet_proto::transport::TransportError>>>,
);
impl Drop for Servers {
    fn drop(&mut self) {
        for t in &self.0 {
            t.abort();
        }
    }
}
pub(super) async fn exercise(env: &Env, pin: CompletedMemoryDelivery) {
    let hub = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(env.b.hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
        .clear_ip_transports()
        .bind_addr("127.0.0.1:0")
        .unwrap()
        .secret_key(env.b.device_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let root = tempfile::tempdir().unwrap();
    let kernel = crate::Kernel::open(root.path(), hub.id(), Arc::new(|| Some(100))).unwrap();
    kernel.open_window(Duration::from_secs(60)).await.unwrap();
    let invite = kernel
        .invite(device.id(), Duration::from_secs(60), vec![])
        .await
        .unwrap();
    let (outgoing, incoming) = tokio::join!(device.connect(hub.addr(), ALPN), async {
        hub.accept().await.unwrap().await.unwrap()
    });
    let ds = Session::new(outgoing.unwrap(), device.id(), Role::Device).unwrap();
    let hs = Session::new(incoming, hub.id(), Role::Hub).unwrap();
    let mut servers = Servers(vec![tokio::spawn(hs.clone().serve(Arc::new(kernel)))]);
    let enrolled=ds.request(json!({"method":"hub.enroll","target":null,"correlation_id":"1".repeat(32),"timeout_ms":5000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
    assert_eq!(enrolled["type"], "reply");
    let peer = Arc::new(Peer {
        message: pin.message.clone(),
        seen: Mutex::new(vec![]),
    });
    servers.0.push(tokio::spawn(ds.serve(peer.clone())));
    let message = pin.message.clone();
    let path = env.b.path.clone();
    let session = hs.clone();
    let config = CompletedMemoryDelivery {
        execution: WitnessPin::of(&pin.execution).witness().unwrap(),
        receiver: std::array::from_fn(|i| WitnessPin::of(&pin.receiver[i]).witness().unwrap()),
        adapter: pin.adapter.clone(),
        request: pin.request.clone(),
        expected: pin.expected.clone(),
        message: pin.message.clone(),
        mode: pin.mode,
        max_inbox_bytes: pin.max_inbox_bytes,
    };
    let make = move || {
        completed_memory_inbox(
            Store::open(path).unwrap(),
            session,
            config,
            Duration::from_secs(5),
            || adapter::AdapterNow {
                adapter_us: Some(100),
                work: NOW,
            },
        )
    };
    let inbox = tokio::task::spawn_blocking(make).await.unwrap().unwrap();
    inbox.deliver().await.unwrap();
    inbox.retain_inbox_line().await.unwrap();
    let load = || -> Vec<u8> {
        let db = rusqlite::Connection::open(&env.b.path).unwrap();
        db.query_row(
            "SELECT line FROM work_memory_delivery_results_v1 WHERE request=?1",
            [&inbox.fence.pin.request],
            |r| r.get(0),
        )
        .unwrap()
    };
    let line = load();
    let mut expected = message.clone();
    expected["index"] = json!(7);
    assert_eq!(serde_json::from_slice::<Value>(&line).unwrap(), expected);
    // Fresh Store owner, same ORIGINAL binding, no second append.
    let path = env.b.path.clone();
    let reopened = tokio::task::spawn_blocking(move || {
        completed_memory_inbox(
            Store::open(path).unwrap(),
            hs,
            pin,
            Duration::from_secs(5),
            || adapter::AdapterNow {
                adapter_us: Some(100),
                work: NOW,
            },
        )
    })
    .await
    .unwrap()
    .unwrap();
    reopened.retain_inbox_line().await.unwrap();
    assert_eq!(load(), line);
    // A late revoke after transport completion cannot release bytes publicly,
    // and even retained-id retries must recheck current authority.
    let db = rusqlite::Connection::open(&env.b.path).unwrap();
    // Acquire actual decoded bytes before the independent revocation. The
    // public API never exposes them; exercise its internal retention continuation.
    let decoded = reopened
        .channel
        .inbox_line(message["id"].as_str().unwrap())
        .await
        .unwrap();
    assert_eq!(decoded.as_deref(), Some(line.as_slice()));
    // Four abandoned async waiters retain all shared slots in real blocking
    // workers. One is observed in SQLite's busy handler, the others may wait for
    // the same fence owner. Writer release, not a sleep, permits retirement.
    static WAITING: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
    WAITING.store(false, std::sync::atomic::Ordering::SeqCst);
    reopened
        .fence
        .owner
        .lock()
        .unwrap()
        .store
        .db
        .busy_handler(Some(|_| {
            WAITING.store(true, std::sync::atomic::Ordering::SeqCst);
            std::thread::yield_now();
            true
        }))
        .unwrap();
    db.execute_batch("BEGIN IMMEDIATE;").unwrap();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(10);
    let mut waiters: Vec<_> = (0..4)
        .map(|_| Box::pin(reopened.retain_decoded(decoded.clone(), deadline)))
        .collect();
    std::future::poll_fn(|cx| {
        for waiter in &mut waiters {
            assert!(waiter.as_mut().poll(cx).is_pending());
        }
        std::task::Poll::Ready(())
    })
    .await;
    tokio::time::timeout(Duration::from_secs(5), async {
        while !WAITING.load(std::sync::atomic::Ordering::SeqCst) {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("actual worker contends on independent SQLite writer");
    assert!(reopened.channel.reserve_worker().is_err());
    drop(waiters);
    assert!(
        reopened.channel.reserve_worker().is_err(),
        "abandoning waiters must not free worker slots"
    );
    db.execute(
        "UPDATE work_router_items SET cancel=1 WHERE role='executor'",
        [],
    )
    .unwrap();
    db.execute_batch("COMMIT;").unwrap();
    let mut permits = Vec::new();
    tokio::time::timeout(Duration::from_secs(5), async {
        while permits.len() < 4 {
            if let Ok(p) = reopened.channel.reserve_worker() {
                permits.push(p);
            } else {
                tokio::task::yield_now().await;
            }
        }
    })
    .await
    .expect("all abandoned workers and their owned private buffers retire");
    drop(permits);
    assert!(
        reopened
            .fence
            .failed
            .load(std::sync::atomic::Ordering::Acquire)
    );
    assert!(reopened.retain_decoded(decoded, deadline).await.is_err());
    assert!(reopened.retain_inbox_line().await.is_err());
    assert_eq!(load(), line);
    assert_eq!(
        peer.seen
            .lock()
            .unwrap()
            .iter()
            .filter(|r| r["method"] == "hub.inbox")
            .count(),
        1
    );
    drop(servers);
    device.close().await;
    hub.close().await;
}
