//! Session eligibility/negotiation tests over real iroh. No enrollment grants
//! are provisioned here: the handler only records dispatch and typed replies.
use coglet_proto::{
    transport::{ALPN, OperationHandler, RequestContext, Role, Session},
    wire::{read_frame, write_frame},
};
use iroh::{
    Endpoint,
    endpoint::{Connection, presets},
};
use serde_json::{Value, json};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
    time::Duration,
};
struct Handler {
    entered: tokio::sync::Semaphore,
    release: tokio::sync::Semaphore,
    enrollment_calls: AtomicUsize,
    other_calls: AtomicUsize,
}
impl OperationHandler for Handler {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            let result = match request["method"].as_str().unwrap() {
                "hub.enroll" => {
                    self.enrollment_calls.fetch_add(1, Ordering::SeqCst);
                    self.entered.add_permits(1);
                    self.release.acquire().await.unwrap().forget();
                    let versions = request["params"]["offer"]["versions"].as_array().unwrap();
                    let selected = if versions.contains(&json!("2.1")) {
                        "2.1"
                    } else {
                        "2.0"
                    };
                    json!({"selection":{"version":selected},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()})
                }
                "hub.browser_work" => {
                    self.other_calls.fetch_add(1, Ordering::SeqCst);
                    let poll = &request["params"]["body"]["poll"];
                    match request["params"]["operation"].as_str().unwrap() {
                        "poll.begin" => {
                            json!({"poll":poll,"unix":10,"expires":70,"clock":5,"deadline":65})
                        }
                        "poll.resolve" => json!({"resolved":poll}),
                        _ => json!({}),
                    }
                }
                "presence.get" | "presence.set" => {
                    self.other_calls.fetch_add(1, Ordering::SeqCst);
                    json!({"cogent":request["params"]["cogent"],"attention":format!("coglet:{}","11".repeat(32)),"present":[],"limit":4,"revision":0})
                }
                "manage.read" => {
                    self.other_calls.fetch_add(1, Ordering::SeqCst);
                    json!({"step":0,"snapshot_hash":"00".repeat(32),"text":"canonical manage","next_offset":16,"eof":true})
                }
                _ => {
                    self.other_calls.fetch_add(1, Ordering::SeqCst);
                    json!({})
                }
            };
            json!({"type":"reply","correlation_id":request["correlation_id"],"result":result})
        })
    }
}
struct Pair {
    hub: Endpoint,
    device: Endpoint,
    raw: Connection,
    client: Session,
    router: Session,
    handler: Arc<Handler>,
    serving: tokio::task::JoinHandle<Result<(), coglet_proto::transport::TransportError>>,
    serving_device: tokio::task::JoinHandle<Result<(), coglet_proto::transport::TransportError>>,
}
impl Pair {
    async fn new() -> Self {
        let hub = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let device = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let listening = hub.clone();
        let accepted =
            tokio::spawn(async move { listening.accept().await.unwrap().await.unwrap() });
        let raw = device.connect(hub.addr(), ALPN).await.unwrap();
        let server = Session::with_clock(
            accepted.await.unwrap(),
            hub.id(),
            Role::Hub,
            Arc::new(|| Some(1803513599)),
        )
        .unwrap();
        let client = Session::new(raw.clone(), device.id(), Role::Device).unwrap();
        let handler = Arc::new(Handler {
            entered: tokio::sync::Semaphore::new(0),
            release: tokio::sync::Semaphore::new(0),
            enrollment_calls: AtomicUsize::new(0),
            other_calls: AtomicUsize::new(0),
        });
        let serving = tokio::spawn(server.clone().serve(handler.clone()));
        let serving_device = tokio::spawn(client.clone().serve(handler.clone()));
        Self {
            hub,
            device,
            raw,
            client,
            router: server,
            handler,
            serving,
            serving_device,
        }
    }
    async fn raw_request(&self, request: Value) -> Value {
        let (mut send, mut recv) = self.raw.open_bi().await.unwrap();
        write_frame(&mut send, &request).await.unwrap();
        send.finish().unwrap();
        tokio::time::timeout(Duration::from_secs(5), read_frame(&mut recv))
            .await
            .unwrap()
            .unwrap()
    }
    async fn close(self) {
        self.serving.abort();
        self.serving_device.abort();
        let _ = self.serving.await;
        let _ = self.serving_device.await;
        self.device.close().await;
        self.hub.close().await;
    }
}
fn enroll(id: &str, versions: Value) -> Value {
    json!({"correlation_id":id.repeat(16),"method":"hub.enroll","target":null,"params":{"invite":null,"offer":{"versions":versions}},"timeout_ms":5000})
}
#[tokio::test]
async fn enrollment_excludes_overlaps_and_preselection_request_without_fin() {
    let pair = Pair::new().await;
    let client = pair.client.clone();
    let first =
        tokio::spawn(async move { client.request(enroll("01", json!(["2.0"]))).await.unwrap() });
    pair.handler.entered.acquire().await.unwrap().forget();
    // Complete non-enrollment frame arrives while enrollment is blocked; leave
    // the input direction OPEN. It must be refused before enrollment completes.
    let (mut send, mut recv) = pair.raw.open_bi().await.unwrap();
    let health = json!({"correlation_id":"02".repeat(16),"method":"hub.health","target":null,"params":{"device":pair.device.id().to_string(),"uptime_ms":1,"queue_depth":0,"available_bytes":1000,"coglets":[]},"timeout_ms":5000});
    write_frame(&mut send, &health).await.unwrap();
    assert_eq!(
        tokio::time::timeout(Duration::from_secs(5), read_frame(&mut recv))
            .await
            .unwrap()
            .unwrap()["error"]["code"],
        "unauthenticated"
    );
    let overlapping = pair.raw_request(enroll("03", json!(["2.1"]))).await;
    assert_eq!(overlapping["error"]["code"], "resource_exhausted");
    assert_eq!(pair.handler.enrollment_calls.load(Ordering::SeqCst), 1);
    assert_eq!(pair.handler.other_calls.load(Ordering::SeqCst), 0);
    pair.handler.release.add_permits(1);
    assert_eq!(
        first.await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    assert_eq!(
        pair.raw_request(enroll("04", json!(["2.0", "2.1"]))).await["error"]["code"],
        "unsupported_version"
    );
    let presence = json!({"correlation_id":"05".repeat(16),"method":"presence.get","target":null,"context":{"actor":format!("hub:{}",pair.hub.id())},"params":{"cogent":format!("hub:{}",pair.hub.id())},"timeout_ms":5000});
    assert_eq!(
        pair.raw_request(presence.clone()).await["error"]["code"],
        "unsupported_version"
    );
    assert!(pair.client.request(presence).await.is_err());
    let read = json!({"correlation_id":"06".repeat(16),"method":"debug.read","target":format!("coglet:{}","11".repeat(32)),"context":{"actor":format!("hub:{}",pair.hub.id())},"params":{"path":"/logs/stdout","offset":0,"limit":64},"timeout_ms":5000});
    // Device->router is not the correct direction even after alias normalization.
    assert_eq!(
        pair.raw_request(read).await["error"]["code"],
        "permission_denied"
    );
    assert_eq!(pair.handler.other_calls.load(Ordering::SeqCst), 0);
    pair.close().await;
}
#[tokio::test]
async fn remote_browser_owner_cannot_use_reverse_actions_or_action_shaped_events() {
    let pair = Pair::new().await;
    pair.handler.release.add_permits(1);
    pair.client
        .request(enroll("31", json!(["2.1"])))
        .await
        .unwrap();
    let target = format!("coglet:{}", "11".repeat(32));
    let action = json!({"coglet":target,"id":"32".repeat(16),"capability":"intent.request",
        "deadline":1000,"correlation_id":"33".repeat(16),"args":{}});
    let reverse = json!({"correlation_id":"34".repeat(16),"method":"hub.actions",
        "target":target,"timeout_ms":5000,"context":{"actor":target},"params":{"action":action}});
    assert!(pair.client.request(reverse.clone()).await.is_err());
    assert_eq!(
        pair.raw_request(reverse).await["error"]["code"],
        "permission_denied"
    );
    let disguised = json!({"correlation_id":"35".repeat(16),"method":"hub.events",
        "target":target,"timeout_ms":5000,"params":{"offset":0,"events":[action]}});
    assert!(pair.client.request(disguised.clone()).await.is_err());
    let (mut send, mut recv) = pair.raw.open_bi().await.unwrap();
    write_frame(&mut send, &disguised).await.unwrap();
    send.finish().unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(5), read_frame(&mut recv))
            .await
            .unwrap()
            .is_err()
    );
    assert_eq!(pair.handler.other_calls.load(Ordering::SeqCst), 0);
    pair.close().await;
}

#[tokio::test]
async fn hub_browser_work_poll_begin_and_resolve_round_trip_over_iroh() {
    let pair = Pair::new().await;
    pair.handler.release.add_permits(1);
    pair.client
        .request(enroll("41", json!(["2.1"])))
        .await
        .unwrap();
    let target = format!("coglet:{}", "11".repeat(32));
    let poll =
        json!({"request":"22".repeat(16),"kind":"effect","cursor":"33".repeat(16),"ordinal":1});
    let work = |id: &str, operation: &str, body: Value| {
        json!({"correlation_id":id.repeat(16),"method":"hub.browser_work","target":target,
            "timeout_ms":5000,"params":{"operation":operation,"body":body}})
    };
    let begin = work(
        "42",
        "poll.begin",
        json!({"owner_lifetime":"44".repeat(16),"clock":5,"poll":poll,"digest":"aa".repeat(32)}),
    );
    let reply = pair.client.request(begin).await.unwrap();
    assert_eq!(reply["result"]["poll"], poll);
    let resolve = work(
        "43",
        "poll.resolve",
        json!({"owner_lifetime":"44".repeat(16),"clock":6,"poll":poll,"progress":"pending"}),
    );
    let reply = pair.client.request(resolve).await.unwrap();
    assert_eq!(reply["result"]["resolved"], poll);
    // Closed wire: an unknown operation is refused by the server session,
    // before handler admission (raw stream bypasses the typed client check).
    let before = pair.handler.other_calls.load(Ordering::SeqCst);
    let (mut send, mut recv) = pair.raw.open_bi().await.unwrap();
    write_frame(&mut send, &work("45", "poll.replay", json!({})))
        .await
        .unwrap();
    send.finish().unwrap();
    let refused = tokio::time::timeout(Duration::from_secs(5), read_frame(&mut recv))
        .await
        .unwrap();
    assert!(refused.map_or(true, |frame| frame.get("error").is_some()));
    assert_eq!(pair.handler.other_calls.load(Ordering::SeqCst), before);
    pair.close().await;
}

#[tokio::test]
async fn greatest_supported_selection_allows_typed_device_presence_on_21() {
    let pair = Pair::new().await;
    pair.handler.release.add_permits(1);
    assert_eq!(
        pair.client
            .request(enroll("11", json!(["2.0", "2.1"])))
            .await
            .unwrap()["result"]["selection"]["version"],
        "2.1"
    );
    let presence = json!({"correlation_id":"12".repeat(16),"method":"presence.get","target":null,"context":{"actor":format!("hub:{}",pair.hub.id())},"params":{"cogent":format!("hub:{}",pair.hub.id())},"timeout_ms":5000});
    assert_eq!(
        pair.client.request(presence).await.unwrap()["result"]["limit"],
        4
    );
    assert_eq!(pair.handler.other_calls.load(Ordering::SeqCst), 1);
    let forwarded = json!({"correlation_id":"13".repeat(16),"method":"presence.request","target":null,"context":{"actor":format!("hub:{}",pair.hub.id())},"params":{"cogent":format!("hub:{}",pair.hub.id()),"coglet":format!("coglet:{}","11".repeat(32)),"urgency":"low","reason":"forwarded request"},"timeout_ms":5000});
    assert_eq!(
        pair.router.request(forwarded).await.unwrap()["result"],
        json!({})
    );
    let alias = json!({"correlation_id":"14".repeat(16),"method":"debug.read","target":format!("coglet:{}","11".repeat(32)),"context":{"actor":format!("hub:{}",pair.hub.id())},"params":{"path":"/logs/stdout","offset":0,"limit":64},"timeout_ms":5000});
    assert_eq!(
        pair.router.request(alias).await.unwrap()["result"]["text"],
        "canonical manage"
    );
    assert_eq!(pair.handler.other_calls.load(Ordering::SeqCst), 3);
    pair.close().await;
}
