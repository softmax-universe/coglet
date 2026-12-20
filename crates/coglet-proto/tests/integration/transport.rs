use coglet_proto::transport::{ALPN, OperationHandler, RequestContext, Role, Session};
use iroh::{Endpoint, endpoint::presets};
use serde_json::{Value, json};
use std::{future::Future, pin::Pin, sync::Arc};

#[tokio::test]
async fn unknown_and_removed_methods_return_typed_failure_without_dispatch() {
    use coglet_proto::wire::{read_frame, write_frame};
    use std::sync::atomic::{AtomicUsize, Ordering};
    struct NeverDispatch(AtomicUsize);
    impl OperationHandler for NeverDispatch {
        fn handle<'a>(
            &'a self,
            _: RequestContext,
            _: Value,
        ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
            self.0.fetch_add(1, Ordering::SeqCst);
            Box::pin(async { panic!("unknown method dispatched") })
        }
    }
    tokio::time::timeout(std::time::Duration::from_secs(15), async {
        let hub = Endpoint::builder(presets::Minimal)
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let device = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let accept = {
            let hub = hub.clone();
            tokio::spawn(async move { hub.accept().await.unwrap().await.unwrap() })
        };
        let connection = device.connect(hub.addr(), ALPN).await.unwrap();
        let receiver = Session::with_clock(
            accept.await.unwrap(),
            hub.id(),
            Role::Hub,
            Arc::new(|| Some(coglet_proto::manage_names::ALIAS_CUTOFF_UNIX_SECONDS)),
        )
        .unwrap();
        let handler = Arc::new(NeverDispatch(AtomicUsize::new(0)));
        let serving = tokio::spawn(receiver.serve(handler.clone()));
        for method in [
            "unknown.method",
            "git.push",
            "git.fetch",
            "git.status",
            "debug.read",
            "debug.step",
            "debug.patch",
        ] {
            let request = json!({"method":method,"correlation_id":"ab".repeat(16),
                "target":format!("coglet:{}",device.id()),"timeout_ms":1000,"params":{},
                "context":{"actor":format!("hub:{}",hub.id())}});
            let (mut send, mut recv) = connection.open_bi().await.unwrap();
            write_frame(&mut send, &request).await.unwrap();
            send.finish().unwrap();
            let reply = read_frame(&mut recv).await.unwrap();
            assert_eq!(reply["correlation_id"], request["correlation_id"]);
            assert_eq!(
                reply["error"]["code"], "invalid_argument",
                "{method}: {reply}"
            );
            assert_eq!(reply["error"]["retryable"], false);
            assert!(recv.read(&mut [0]).await.unwrap().is_none());
        }
        // Bad envelope fields still reset, rather than manufacturing a reply.
        for bad in [
            json!({"extra":true}),
            json!({"correlation_id":"bad"}),
            json!({"timeout_ms":0}),
            json!({"params":[]}),
        ] {
            let mut request = json!({"method":"unknown.method","correlation_id":"ab".repeat(16),
                "target":null,"timeout_ms":1000,"params":{}});
            request
                .as_object_mut()
                .unwrap()
                .extend(bad.as_object().unwrap().clone());
            let (mut send, mut recv) = connection.open_bi().await.unwrap();
            write_frame(&mut send, &request).await.unwrap();
            send.finish().unwrap();
            assert!(read_frame(&mut recv).await.is_err());
        }
        assert_eq!(handler.0.load(Ordering::SeqCst), 0);
        device.close().await;
        hub.close().await;
        serving.abort();
    })
    .await
    .unwrap();
}

struct Handler;
struct ForgedEnrollment;
impl OperationHandler for ForgedEnrollment {
    fn handle<'a>(
        &'a self,
        _: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply", "correlation_id":request["correlation_id"],"result":{"selection":{"version":"2.0"},"device":"00".repeat(32),"hub":"00".repeat(32)}})
        })
    }
}

#[tokio::test]
async fn rejects_enrollment_identity_substitution() {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let hub = Endpoint::builder(presets::Minimal).alpns(vec![ALPN.to_vec()]).bind().await.unwrap();
        let device = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let h = hub.clone();
        let serving = tokio::spawn(async move {
            let connection = h.accept().await.unwrap().await.unwrap();
            Session::new(connection, h.id(), Role::Hub).unwrap().serve(Arc::new(ForgedEnrollment)).await
        });
        let connection = device.connect(hub.addr(), ALPN).await.unwrap();
        let session = Session::new(connection, device.id(), Role::Device).unwrap();
        let request = json!({"method":"hub.enroll","correlation_id":"cd".repeat(16),"target":null,"timeout_ms":1000,"params":{"offer":{"versions":["2.0"]},"invite":null}});
        assert!(session.request(request).await.is_err());
        device.close().await; hub.close().await; serving.abort();
    }).await.unwrap();
}
impl OperationHandler for Handler {
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            assert!(!context.peer.to_string().is_empty());
            let result = if request["method"] == "hub.enroll" {
                json!({"selection":{"version":"2.0"},"device": context.peer.to_string(),"hub":context.local.to_string()})
            } else if request["method"] == "hub.status" {
                json!({"state":"stopped","live_tree":null,"generation":null,"step":0,"pending":0,"error":null})
            } else {
                json!({})
            };
            json!({"type":"reply", "correlation_id":request["correlation_id"],"result": result})
        })
    }
}

#[tokio::test]
async fn real_encrypted_connection_negotiates_then_carries_reverse_operation() {
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        let hub = Endpoint::builder(presets::Minimal).alpns(vec![ALPN.to_vec()]).bind().await.unwrap();
        let device = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let hub_for_accept = hub.clone();
        let accept = tokio::spawn(async move {
            let connection = hub_for_accept.accept().await.unwrap().await.unwrap();
            Session::new(connection, hub_for_accept.id(), Role::Hub).unwrap()
        });
        let connection = device.connect(hub.addr(), ALPN).await.unwrap();
        let device_session = Session::new(connection, device.id(), Role::Device).unwrap();
        let hub_session = accept.await.unwrap();
        assert_eq!(hub_session.peer(), device.id());
        assert_eq!(device_session.peer(), hub.id());
        let hub_serve = tokio::spawn(hub_session.clone().serve(Arc::new(Handler)));
        let device_serve = tokio::spawn(device_session.clone().serve(Arc::new(Handler)));
        let health = json!({"method":"hub.health","correlation_id":"ab".repeat(16),"target":null,"timeout_ms":1000,"params":{"device":device.id().to_string(),"uptime_ms":0,"queue_depth":0,"available_bytes":0,"coglets":[]}});
        assert_eq!(device_session.request(health.clone()).await.unwrap()["error"]["code"], "unauthenticated");
        let enroll = json!({"method":"hub.enroll","correlation_id":"cd".repeat(16),"target":null,"timeout_ms":1000,"params":{"offer":{"versions":["2.0"]},"invite":null}});
        let reply = device_session.request(enroll).await.unwrap();
        assert_eq!(reply["result"]["selection"]["version"], "2.0");
        assert_eq!(device_session.request(health.clone()).await.unwrap()["type"], "reply");
        // The accepted connection opens a new stream back to the dialer; no inbound device listener.
        let status = json!({"method":"hub.status","correlation_id":"ef".repeat(16),"target":format!("coglet:{}",device.id()),"timeout_ms":1000,"params":{},"context":{"actor":format!("hub:{}",hub.id())}});
        assert_eq!(hub_session.request(status).await.unwrap()["result"]["state"], "stopped");
        // Health is device -> hub only, even though either endpoint can open streams.
        assert!(hub_session.request(health).await.is_err());
        device.close().await;
        hub.close().await;
        hub_serve.abort(); device_serve.abort();
    }).await.unwrap();
}
