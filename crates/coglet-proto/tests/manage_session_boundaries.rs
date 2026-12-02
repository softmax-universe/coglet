//! Current-protocol replacements for the raw Git Session security cases.
//! Signed raw patch reception is NOT executable admission, durable apply, or
//! daemon recovery. Tail disclosure/revocation is qualified by the runtime tail
//! target; retired published-code fetching has no new-wire equivalent.
use coglet_proto::{
    manage_patch::{Patch, code_tree_hash},
    transport::{
        ALPN, ManageError, ManageStream, OperationHandler, RequestContext, Role, Session,
        TransportError,
    },
    wire::{read_frame, write_frame},
};
use iroh::{
    Endpoint, SecretKey,
    endpoint::{Connection, presets},
};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    future::Future,
    pin::Pin,
    sync::{
        Arc,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    time::Duration,
};
use tokio::sync::Semaphore;

struct TestRoot(std::path::PathBuf);
impl TestRoot {
    fn new() -> Self {
        let path = std::env::temp_dir().join(format!(
            "manage-boundaries-{}",
            SecretKey::generate().public()
        ));
        std::fs::create_dir(&path).unwrap();
        Self(path)
    }
    fn path(&self) -> &std::path::Path {
        &self.0
    }
}
impl Drop for TestRoot {
    fn drop(&mut self) {
        std::fs::remove_dir_all(&self.0).unwrap();
    }
}
struct Receiver {
    root: TestRoot,
    deny: AtomicBool,
    hold: AtomicBool,
    entered: Semaphore,
    finished: Semaphore,
    release: Semaphore,
    unary_calls: AtomicUsize,
    manage_calls: AtomicUsize,
}
struct Finished<'a>(&'a Semaphore);
impl Drop for Finished<'_> {
    fn drop(&mut self) {
        self.0.add_permits(1);
    }
}
impl OperationHandler for Receiver {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            if request["method"] == "hub.enroll" {
                return json!({"type":"reply","correlation_id":request["correlation_id"],"result":{
                    "selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}});
            }
            self.unary_calls.fetch_add(1, Ordering::SeqCst);
            panic!("streaming management must never use unary dispatch")
        })
    }
    fn handle_manage<'a>(
        &'a self,
        _: RequestContext,
        request: Value,
        mut stream: ManageStream<'a>,
    ) -> Pin<Box<dyn Future<Output = Result<Value, ManageError>> + Send + 'a>> {
        Box::pin(async move {
            self.manage_calls.fetch_add(1, Ordering::SeqCst);
            if request["method"] != "manage.patch" {
                return Err(ManageError::Rejected("permission_denied"));
            }
            let authorize = || {
                if self.deny.load(Ordering::SeqCst) {
                    Err(TransportError("test denial".into()))
                } else {
                    Ok(())
                }
            };
            let patch = stream
                .receive_patch(self.root.path(), &authorize)
                .await
                .inspect_err(|e| eprintln!("raw manage receiver: {e:?}"))?;
            assert_eq!(patch.value()["generation"], 1);
            let _finished = Finished(&self.finished);
            self.entered.add_permits(1);
            if self.hold.load(Ordering::SeqCst) {
                self.release.acquire().await.unwrap().forget();
            }
            // No durable application exists in this raw transport fixture. A
            // queued patch is not wire success: retain explicit non-application.
            Ok(
                json!({"type":"error","correlation_id":request["correlation_id"],"error":{
                "code":"unavailable","message":"verified raw patch; no application","retryable":true}}),
            )
        })
    }
}
struct Fixture {
    hub: Endpoint,
    device: Endpoint,
    connection: Connection,
    device_connection: Connection,
    session: Session,
    receiver: Arc<Receiver>,
    tasks: Vec<tokio::task::JoinHandle<Result<(), TransportError>>>,
    request: Value,
    bytes: Vec<u8>,
}
impl Fixture {
    async fn new() -> Self {
        Self::new_raw(false).await
    }
    async fn new_raw(raw: bool) -> Self {
        let key = SecretKey::generate();
        let hub = Endpoint::builder(presets::Minimal)
            .secret_key(key.clone())
            .alpns(vec![ALPN.to_vec()])
            .bind()
            .await
            .unwrap();
        let device = Endpoint::builder(presets::Minimal).bind().await.unwrap();
        let h = hub.clone();
        let incoming = tokio::spawn(async move { h.accept().await.unwrap().await.unwrap() });
        let dc = device.connect(hub.addr(), ALPN).await.unwrap();
        let hc = incoming.await.unwrap();
        let hs = Session::new(hc.clone(), hub.id(), Role::Hub).unwrap();
        let ds = Session::new(dc.clone(), device.id(), Role::Device).unwrap();
        let receiver = Arc::new(Receiver {
            root: TestRoot::new(),
            deny: AtomicBool::new(false),
            hold: AtomicBool::new(false),
            entered: Semaphore::new(0),
            finished: Semaphore::new(0),
            release: Semaphore::new(0),
            unary_calls: AtomicUsize::new(0),
            manage_calls: AtomicUsize::new(0),
        });
        let serving_hub = tokio::spawn(hs.clone().serve(receiver.clone()));
        let enrolled = ds.request(json!({"method":"hub.enroll","target":null,"correlation_id":"ab".repeat(16),"timeout_ms":5000,
            "params":{"offer":{"versions":["2.0"]},"invite":null}})).await.unwrap();
        assert_eq!(enrolled["result"]["selection"]["version"], "2.0");
        let serving_device = if raw {
            tokio::spawn(async { Ok(()) })
        } else {
            tokio::spawn(ds.serve(receiver.clone()))
        };
        let target = format!("coglet:{}", SecretKey::generate().public());
        let files = BTreeMap::from([
            ("bin/step.wasm".into(), "0061736d01000000".into()),
            ("payload".into(), hex::encode(vec![7; 80000])),
        ]);
        let mut value = json!({"revision":code_tree_hash(&files).unwrap(),"generation":1,"files":[
            {"path":"bin/step.wasm","bytes":files["bin/step.wasm"]},{"path":"payload","bytes":files["payload"]}],"signature":"00".repeat(64)});
        let patch = Patch::from_value(value.clone()).unwrap();
        value["signature"] = json!(hex::encode(
            key.sign(&patch.preimage(&hub.id().to_string(), &target).unwrap())
                .to_bytes()
        ));
        let bytes = coglet_proto::wire::encode(&value).unwrap();
        let request = json!({"method":"manage.patch","target":target,"context":{"actor":format!("hub:{}",hub.id())},
            "correlation_id":"cd".repeat(16),"timeout_ms":5000,"params":{"size":bytes.len(),"sha256":hex::encode(Sha256::digest(&bytes))}});
        Self {
            hub,
            device,
            connection: hc,
            device_connection: dc,
            session: hs,
            receiver,
            tasks: vec![serving_hub, serving_device],
            request,
            bytes,
        }
    }
    fn empty(&self) {
        assert_eq!(
            std::fs::read_dir(self.receiver.root.path())
                .unwrap()
                .count(),
            0,
            "no retained raw quarantine"
        );
        assert_eq!(self.receiver.unary_calls.load(Ordering::SeqCst), 0);
    }
    async fn wait_empty_after_reset(&self) {
        // A peer observes RESET before the receiver task necessarily drops its
        // cancelled receive future and BundleSink. No sweep/removal/retry of the
        // request here: require natural cleanup of this original transfer.
        tokio::time::timeout(Duration::from_secs(5), async {
            while std::fs::read_dir(self.receiver.root.path())
                .unwrap()
                .count()
                != 0
            {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("cancelled original transfer releases quarantine");
        self.empty();
    }
    async fn close(self) {
        for task in self.tasks {
            task.abort();
            let _ = task.await;
        }
        self.device.close().await;
        self.hub.close().await;
    }
}

#[tokio::test]
async fn tail_retains_early_typed_refusal_when_credit_is_stopped() {
    let f = Fixture::new_raw(true).await;
    let (issued, stopped) = tokio::sync::oneshot::channel();
    let raw = f.device_connection.clone();
    let peer = tokio::spawn(async move {
        let (mut send, mut recv) = raw.accept_bi().await.unwrap();
        let req = read_frame(&mut recv).await.unwrap();
        let reply = json!({"type":"error","correlation_id":req["correlation_id"],"error":{"code":"permission_denied","message":"scope denied","retryable":false}});
        write_frame(&mut send, &reply).await.unwrap();
        send.finish().unwrap();
        recv.stop(1u32.into()).unwrap();
        issued.send(()).unwrap();
        // Keep the response stream alive until the caller has read its FIN.
        let _ = send.stopped().await;
    });
    let req = json!({"method":"manage.tail_log","target":f.request["target"],"context":f.request["context"],"correlation_id":"ef".repeat(16),"timeout_ms":1000,"params":{"from_offset":0}});
    let result = f
        .session
        .tail_log_authorized(req, || async {
            stopped.await.unwrap();
            // Deliberate bounded credit delay after actual peer STOP, not an
            // authority timeout or runtime grace change.
            tokio::time::sleep(Duration::from_millis(50)).await;
            Ok(())
        })
        .await
        .expect("completed typed refusal survives request-side STOP");
    assert!(result.chunks.is_empty());
    assert_eq!(result.terminal["error"]["code"], "permission_denied");
    peer.await.unwrap();
    f.close().await;
}

#[tokio::test]
async fn raw_patch_oversize_is_typed_before_handler_and_other_bad_fields_still_reset() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let f = Fixture::new().await;
        for size in [coglet_proto::manage_patch::MAX_PATCH + 1, u64::MAX] {
            let mut request = f.request.clone();
            request["params"]["size"] = json!(size);
            let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
            write_frame(&mut send, &request).await.unwrap();
            // Deliberately keep input open. Refusal needs neither upload nor FIN.
            let reply = read_frame(&mut recv).await.unwrap();
            assert_eq!(reply["type"], "error");
            assert_eq!(reply["correlation_id"], request["correlation_id"]);
            assert_eq!(reply["error"]["code"], "resource_exhausted");
            assert!(recv.read(&mut [0]).await.unwrap().is_none());
            assert_eq!(f.receiver.manage_calls.load(Ordering::SeqCst), 0);
            f.empty();
        }
        for mutation in 0..5 {
            let mut request = f.request.clone();
            request["params"]["size"] = json!(u64::MAX);
            match mutation {
                0 => request["params"]["sha256"] = json!("bad"),
                1 => request["target"] = json!("bad"),
                2 => request["params"]["extra"] = json!(true),
                3 => request["timeout_ms"] = Value::Null,
                _ => request["params"]["size"] = json!("67108865"),
            }
            let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
            write_frame(&mut send, &request).await.unwrap();
            send.finish().unwrap();
            assert!(matches!(recv.read(&mut [0]).await,
                Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner()==1));
            assert_eq!(f.receiver.manage_calls.load(Ordering::SeqCst), 0);
            f.empty();
        }
        // Exact cap remains a legal declaration: first response must be credit,
        // not an over-cap refusal. No large input allocation is needed to prove it.
        let mut request = f.request.clone();
        request["params"]["size"] = json!(coglet_proto::manage_patch::MAX_PATCH);
        let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
        write_frame(&mut send, &request).await.unwrap();
        let credit = read_frame(&mut recv).await.unwrap();
        assert_eq!(credit["type"], "credit");
        assert!(credit["bytes"].as_u64().unwrap() <= 65536);
        assert_eq!(f.receiver.manage_calls.load(Ordering::SeqCst), 1);
        send.reset(1u32.into()).unwrap();
        drop(recv);
        // A valid bounded upload still reaches the ordinary receiver afterwards.
        assert_eq!(
            f.session
                .patch(f.request.clone(), &mut f.bytes.as_slice())
                .await
                .unwrap()["error"]["code"],
            "unavailable"
        );
        assert_eq!(f.receiver.manage_calls.load(Ordering::SeqCst), 2);
        f.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn signed_patch_dispatch_requires_fin_and_rejects_missing_fin_or_trailing_frames() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let f = Fixture::new().await;
        assert_eq!(f.session.patch(f.request.clone(), &mut f.bytes.as_slice()).await.unwrap()["error"]["code"],"unavailable");
        f.empty();
        f.receiver.entered.acquire().await.unwrap().forget();
        let (mut send,mut recv) = f.connection.open_bi().await.unwrap();
        write_frame(&mut send,&f.request).await.unwrap();
        coglet_proto::transfer::send_chunks(&mut send,&mut recv,f.request["correlation_id"].as_str().unwrap(),f.bytes.len() as u64,&mut f.bytes.as_slice()).await.unwrap();
        assert!(tokio::time::timeout(Duration::from_millis(50),read_frame(&mut recv)).await.is_err(),"no handler success before input FIN");
        assert!(f.receiver.entered.try_acquire().is_err(),"no decoded candidate before FIN");
        send.finish().unwrap();
        assert_eq!(read_frame(&mut recv).await.unwrap()["error"]["code"],"unavailable");
        assert!(recv.read(&mut [0]).await.unwrap().is_none());
        f.empty();
        for trailing in [false,true] {
            let mut req = f.request.clone();
            req["timeout_ms"] = json!(500);
            let (mut send,mut recv) = f.connection.open_bi().await.unwrap();
            write_frame(&mut send,&req).await.unwrap();
            coglet_proto::transfer::send_chunks(&mut send,&mut recv,req["correlation_id"].as_str().unwrap(),f.bytes.len() as u64,&mut f.bytes.as_slice()).await.unwrap();
            if trailing {
                write_frame(&mut send,&json!({"type":"end","correlation_id":req["correlation_id"]})).await.unwrap();
                send.finish().unwrap();
            }
            assert!(matches!(recv.read(&mut [0]).await,Err(iroh::endpoint::ReadError::Reset(code)) if code.into_inner()==1));
            f.wait_empty_after_reset().await;
        }
        f.close().await;
    }).await.unwrap();
}

#[tokio::test]
async fn signed_patch_post_fin_handler_holds_shared_slots_and_deadline_releases_them() {
    tokio::time::timeout(Duration::from_secs(30), async {
        let f = Fixture::new().await;
        f.receiver.hold.store(true, Ordering::SeqCst);
        let mut jobs = Vec::new();
        for index in 0..2 {
            let session = f.session.clone();
            let bytes = f.bytes.clone();
            let mut req = f.request.clone();
            req["correlation_id"] = json!(format!("{:032x}", index + 1));
            jobs.push(tokio::spawn(async move {
                session.patch(req, &mut bytes.as_slice()).await
            }));
        }
        f.receiver.entered.acquire_many(2).await.unwrap().forget();
        f.empty(); // patch bytes decoded, but operation/permits still belong to handler
        assert!(
            f.session
                .patch(f.request.clone(), &mut tokio::io::empty())
                .await
                .is_err(),
            "client slots retained through handler completion"
        );
        let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
        write_frame(&mut send, &f.request).await.unwrap();
        assert_eq!(
            read_frame(&mut recv).await.unwrap()["error"]["code"],
            "resource_exhausted",
            "receiver slots retained too"
        );
        assert_eq!(send.stopped().await.unwrap().unwrap().into_inner(), 1);
        f.receiver.release.add_permits(2);
        for job in jobs {
            assert_eq!(job.await.unwrap().unwrap()["error"]["code"], "unavailable");
        }
        f.receiver.finished.acquire_many(2).await.unwrap().forget();
        // Transfer gets its full budget; it is observed post-FIN handling that
        // waits until the original request deadline, not an inflated RPC clock.
        let session = f.session.clone();
        let bytes = f.bytes.clone();
        let req = f.request.clone();
        let deadline_job =
            tokio::spawn(async move { session.patch(req, &mut bytes.as_slice()).await });
        f.receiver.entered.acquire().await.unwrap().forget();
        assert!(deadline_job.await.unwrap().is_err());
        // Observe the receiver's own cancellation, not just client timeout.
        f.receiver.finished.acquire().await.unwrap().forget();
        f.empty();
        // One replacement would miss a leaked permit: the shared budget is two.
        // Require BOTH replacements to reach the held post-FIN boundary together.
        let mut replacements = Vec::new();
        for index in 7..9 {
            let session = f.session.clone();
            let bytes = f.bytes.clone();
            let mut req = f.request.clone();
            req["correlation_id"] = json!(format!("{index:032x}"));
            replacements.push(tokio::spawn(async move {
                session.patch(req, &mut bytes.as_slice()).await
            }));
        }
        tokio::time::timeout(Duration::from_secs(5), f.receiver.entered.acquire_many(2))
            .await
            .expect("deadline must release BOTH client and receiver slots")
            .unwrap()
            .forget();
        f.receiver.release.add_permits(2);
        for replacement in replacements {
            assert_eq!(
                replacement.await.unwrap().unwrap()["error"]["code"],
                "unavailable"
            );
        }
        f.empty();
        f.close().await;
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn streaming_management_denial_never_calls_unary_handler_or_polls_source() {
    tokio::time::timeout(Duration::from_secs(15),async {
        let f=Fixture::new().await;
        f.receiver.deny.store(true,Ordering::SeqCst);
        // Empty source would fail transfer if polled: pre-credit denial must be
        // returned as its original typed response, not a source/read failure.
        assert_eq!(f.session.patch(f.request.clone(),&mut tokio::io::empty()).await.unwrap()["error"]["code"],"permission_denied");
        let req=json!({"method":"manage.tail_log","target":f.request["target"],"context":f.request["context"],
            "correlation_id":"ef".repeat(16),"timeout_ms":1000,"params":{"from_offset":0}});
        let (mut send,mut recv)=f.connection.open_bi().await.unwrap();
        write_frame(&mut send,&req).await.unwrap();
        assert_eq!(read_frame(&mut recv).await.unwrap()["error"]["code"],"permission_denied");
        assert_eq!(send.stopped().await.unwrap().unwrap().into_inner(),1);
        f.empty();
        f.close().await;
    }).await.unwrap();
}
