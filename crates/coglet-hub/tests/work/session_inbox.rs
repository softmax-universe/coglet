//! Encrypted-session adapter proof only. Scripted receiver receipts are not
//! runtime custody, Authority, native execution or shipping-host qualification.
use coglet_hub::{
    Kernel,
    session_inbox::{InboxError, SessionInbox},
};
use coglet_proto::{
    authority::Scope,
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
};
use iroh::{Endpoint, endpoint::presets};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{Arc, Mutex},
    time::Duration,
};

struct Peer {
    seen: Mutex<Vec<Value>>,
    inbox: Mutex<Vec<u8>>,
    queued: bool,
    malformed_page: bool,
}
impl OperationHandler for Peer {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            self.seen.lock().unwrap().push(request.clone());
            let id = request["correlation_id"].clone();
            let result = match request["method"].as_str().unwrap() {
                "hub.inbox" => {
                    let mut m = request["params"]["message"].clone();
                    m["index"] = json!(7);
                    let mut b = serde_json::to_vec(&m).unwrap();
                    b.push(b'\n');
                    *self.inbox.lock().unwrap() = b;
                    json!({"operation_id":id,"state":"queued","step":null,"error":null})
                }
                "hub.receipt" => {
                    json!({"operation_id":request["params"]["operation_id"],"state":if self.queued {"queued"} else {"applied"},"step":if self.queued {Value::Null} else {json!(0)},"error":null})
                }
                "manage.read" => {
                    let b = self.inbox.lock().unwrap();
                    let off = request["params"]["offset"].as_u64().unwrap() as usize;
                    let n = (off + 17).min(b.len());
                    // Fixture content is ASCII; ordinary offset is byte based.
                    json!({"text":std::str::from_utf8(&b[off..n]).unwrap(),"next_offset":if self.malformed_page {off} else {n},"eof":n==b.len(),"step":0,"snapshot_hash":"0".repeat(64)})
                }
                _ => panic!("unexpected request {request}"),
            };
            json!({"type":"reply","correlation_id":id,"result":result})
        })
    }
}
#[path = "../session_inbox/fenced.rs"]
mod fenced;

struct Pair {
    hub: Endpoint,
    device: Endpoint,
    session: Session,
    raw: iroh::endpoint::Connection,
    peer: Arc<Peer>,
    tasks: Vec<
        tokio::task::JoinHandle<std::result::Result<(), coglet_proto::transport::TransportError>>,
    >,
    _root: tempfile::TempDir,
}
impl Pair {
    async fn new(queued: bool, malformed_page: bool) -> Self {
        Self::build(queued, malformed_page, true).await
    }
    async fn build(queued: bool, malformed_page: bool, reverse: bool) -> Self {
        let hub = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .clear_ip_transports()
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
            .await
            .unwrap();
        let device = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .clear_ip_transports()
            .bind_addr(std::net::SocketAddr::from(([127, 0, 0, 1], 0)))
            .unwrap()
            .bind()
            .await
            .unwrap();
        let root = tempfile::tempdir().unwrap();
        let kernel = Kernel::open(root.path(), hub.id(), Arc::new(|| Some(10))).unwrap();
        kernel.open_window(Duration::from_secs(60)).await.unwrap();
        let invite = kernel
            .invite(device.id(), Duration::from_secs(60), vec![])
            .await
            .unwrap();
        let (outgoing, incoming) = tokio::join!(device.connect(hub.addr(), ALPN), async {
            hub.accept().await.unwrap().await.unwrap()
        });
        let raw = outgoing.unwrap();
        let ds = Session::new(raw.clone(), device.id(), Role::Device).unwrap();
        let hs = Session::new(incoming, hub.id(), Role::Hub).unwrap();
        let serving = tokio::spawn(hs.clone().serve(Arc::new(kernel)));
        let reply=ds.request(json!({"method":"hub.enroll","target":null,"correlation_id":"1".repeat(32),"timeout_ms":5000,"params":{"invite":invite,"offer":{"versions":["2.0"]}}})).await.unwrap();
        assert_eq!(reply["type"], "reply", "{reply}");
        let peer = Arc::new(Peer {
            seen: Mutex::new(vec![]),
            inbox: Mutex::new(vec![]),
            queued,
            malformed_page,
        });
        let mut tasks = vec![serving];
        if reverse {
            tasks.push(tokio::spawn(ds.serve(peer.clone())));
        }
        Self {
            hub,
            device,
            session: hs,
            raw,
            peer,
            tasks,
            _root: root,
        }
    }
    fn adapter(&self, ticket: Option<String>, timeout: Duration, max: usize) -> SessionInbox {
        SessionInbox::new(
            self.session.clone(),
            self.device.id(),
            format!("coglet:{}", "2".repeat(64)),
            Scope {
                actor: format!("hub:{}", self.hub.id()),
                ticket,
            },
            timeout,
            max,
        )
        .unwrap()
    }
    fn message(&self) -> Value {
        let actor = format!("hub:{}", self.hub.id());
        json!({"id":"3".repeat(32),"sender":actor,"event":{"source":actor,"seq":1,"logical_time":0,"kind":"llm.reply","payload":{},"correlation_id":"4".repeat(32)}})
    }
    async fn close(mut self) {
        for t in self.tasks.drain(..) {
            t.abort();
            let _ = t.await;
        }
        self.device.close().await;
        self.hub.close().await;
    }
}
impl Drop for Pair {
    fn drop(&mut self) {
        for t in &self.tasks {
            t.abort();
        }
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_inbox_reconciles_original_scope_and_reads_exact_allocated_line() {
    for ticket in [None, Some("5".repeat(32))] {
        let p = Pair::new(false, false).await;
        let adapter = p.adapter(ticket.clone(), Duration::from_secs(5), 65536);
        let message = p.message();
        adapter.deliver(&message).await.unwrap();
        let line = adapter
            .inbox_line(message["id"].as_str().unwrap())
            .await
            .unwrap()
            .unwrap();
        let decoded: Value = serde_json::from_slice(&line).unwrap();
        assert_eq!(decoded["index"], 7);
        assert_eq!(line, *p.peer.inbox.lock().unwrap());
        let seen = p.peer.seen.lock().unwrap().clone();
        assert_eq!(
            seen.iter().filter(|r| r["method"] == "hub.inbox").count(),
            1
        );
        assert_eq!(seen[0]["correlation_id"], message["id"]);
        assert!(seen[0].get("context").is_none());
        assert_eq!(seen[0]["params"]["actor"], message["sender"]);
        for r in &seen[1..] {
            assert_eq!(r["context"]["actor"], message["sender"]);
            assert_eq!(r["target"], seen[0]["target"]);
        }
        if let Some(t) = ticket {
            assert_eq!(seen[0]["params"]["ticket"], t);
            assert_eq!(seen[1]["context"]["ticket"], t);
        } else {
            assert!(seen[0]["params"].get("ticket").is_none());
            for r in &seen[1..] {
                assert!(r["context"].get("ticket").is_none());
            }
        }
        assert_eq!(seen[1]["params"]["operation_id"], message["id"]);
        assert!(seen.iter().filter(|r| r["method"] == "manage.read").count() > 1);
        p.close().await;
    }
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_inbox_queued_timeout_never_resends_append() {
    let p = Pair::new(true, false).await;
    let a = p.adapter(None, Duration::from_millis(150), 65536);
    assert_eq!(a.deliver(&p.message()).await, Err(InboxError::Deadline));
    let seen = p.peer.seen.lock().unwrap().clone();
    assert_eq!(
        seen.iter().filter(|r| r["method"] == "hub.inbox").count(),
        1
    );
    assert!(seen.iter().any(|r| r["method"] == "hub.receipt"));
    p.close().await;
}
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn session_inbox_refuses_bad_pages_bounds_and_unindexed_scope_mismatch() {
    let p = Pair::new(false, true).await;
    let a = p.adapter(None, Duration::from_secs(5), 65536);
    let mut wrong = p.message();
    wrong["sender"] = json!(format!("hub:{}", "a".repeat(64)));
    assert_eq!(a.deliver(&wrong).await, Err(InboxError::Invalid));
    let mut indexed = p.message();
    indexed["index"] = json!(9);
    assert_eq!(a.deliver(&indexed).await, Err(InboxError::Invalid));
    assert!(p.peer.seen.lock().unwrap().is_empty());
    a.deliver(&p.message()).await.unwrap();
    assert_eq!(
        a.inbox_line(&"3".repeat(32)).await,
        Err(InboxError::Conflict)
    );
    assert!(
        SessionInbox::new(
            p.session.clone(),
            p.hub.id(),
            format!("coglet:{}", "2".repeat(64)),
            Scope {
                actor: format!("hub:{}", p.hub.id()),
                ticket: None
            },
            Duration::from_secs(5),
            1
        )
        .is_err()
    );
    p.close().await;
    let p = Pair::new(false, false).await;
    let a = p.adapter(None, Duration::from_secs(5), 1);
    a.deliver(&p.message()).await.unwrap();
    assert_eq!(a.inbox_line(&"3".repeat(32)).await, Err(InboxError::Full));
    p.close().await;
}
