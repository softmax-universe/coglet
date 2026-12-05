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
        .secret_key(env.b.hub_key.clone())
        .alpns(vec![ALPN.to_vec()])
        .bind()
        .await
        .unwrap();
    let device = Endpoint::builder(presets::Minimal)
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
    inbox.deliver(&message).await.unwrap();
    let id = message["id"].as_str().unwrap();
    let line = inbox.inbox_line(id).await.unwrap().unwrap();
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
    assert_eq!(reopened.inbox_line(id).await.unwrap().unwrap(), line);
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
