use super::*;
use coglet_proto::transport::{PublicationRefused, ReplyPublication};
use std::{future::Future, pin::Pin};

struct Held {
    inner: Arc<dyn ReplyPublication>,
    arrived: mpsc::Sender<()>,
    release: Mutex<mpsc::Receiver<()>>,
}
impl ReplyPublication for Held {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> Result<(), PublicationRefused>,
    ) -> Result<(), PublicationRefused> {
        self.arrived.send(()).unwrap();
        self.release
            .lock()
            .unwrap()
            .recv_timeout(Duration::from_secs(5))
            .unwrap();
        self.inner.with_poll(poll)
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        self.inner.cancelled()
    }
}
struct Handler {
    kernel: Kernel,
    arrived: mpsc::Sender<()>,
    release: Arc<Mutex<Option<mpsc::Receiver<()>>>>,
}
impl OperationHandler for Handler {
    fn handle<'a>(
        &'a self,
        c: RequestContext,
        r: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.kernel.handle(c, r)
    }
    fn publication(
        &self,
        c: &RequestContext,
        r: &Value,
        v: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        self.kernel.publication(c, r, v).map(|inner| {
            Arc::new(Held {
                inner,
                arrived: self.arrived.clone(),
                release: Mutex::new(self.release.lock().unwrap().take().unwrap()),
            }) as Arc<dyn ReplyPublication>
        })
    }
}

#[tokio::test]
async fn real_transport_held_before_actual_poll_cannot_publish_expired_token() {
    tokio::time::timeout(Duration::from_secs(20), async {
        let p=provider(200, token_reply(),None);
        let dir=tempfile::tempdir().unwrap();
        let (script,_)=aws(dir.path());
        let hub=Endpoint::builder(presets::Minimal).bind_addr("127.0.0.1:0").unwrap().alpns(vec![ALPN.to_vec()]).bind().await.unwrap();
        let device=Endpoint::builder(presets::Minimal).bind_addr("127.0.0.1:0").unwrap().bind().await.unwrap();
        let clock=Arc::new(AtomicU64::new(1));
        let c=clock.clone();
        std::fs::create_dir_all(dir.path().join("hub")).unwrap();
        let kernel=Kernel::open(dir.path().join("hub"),hub.id(),Arc::new(move||Some(c.load(Ordering::SeqCst)))).unwrap()
            .with_realtime(minter(&script,&p.endpoint));
        kernel.open_window(Duration::from_secs(30)).await.unwrap();
        let invite=kernel.invite(device.id(),Duration::from_secs(30),vec![grant(1,1000)]).await.unwrap();
        let (arrived_tx,arrived)=mpsc::channel();
        let (release,rx)=mpsc::channel();
        let handler=Arc::new(Handler{kernel,arrived:arrived_tx,release:Arc::new(Mutex::new(Some(rx)))});
        let serving={let(h,k)=(hub.clone(),handler.clone());tokio::spawn(async move{
            let conn=h.accept().await.unwrap().await.unwrap();
            Session::new(conn,h.id(),Role::Hub).unwrap().serve(k).await
        })};
        let conn=device.connect(hub.addr(),ALPN).await.unwrap();
        let session=Session::new(conn,device.id(),Role::Device).unwrap();
        let enroll=json!({"method":"hub.enroll","target":null,"timeout_ms":2000,"correlation_id":"aa".repeat(16),
            "params":{"offer":{"versions":["2.2"]},"invite":invite}});
        assert_eq!(session.request(enroll).await.unwrap()["type"],"reply");
        let result=tokio::spawn(async move{session.request(request("openai_realtime",1)).await});
        tokio::task::spawn_blocking(move||arrived.recv_timeout(Duration::from_secs(5)).unwrap()).await.unwrap();
        clock.store(61,Ordering::SeqCst); // Grant remains valid, actual write not yet polled.
        release.send(()).unwrap();
        assert!(result.await.unwrap().is_err(),"transport must reset without publishing token frame");
        assert_eq!(p.seen.lock().unwrap().len(),1);
        serving.abort();let _=serving.await;
        device.close().await;hub.close().await;
    }).await.unwrap();
}

#[tokio::test]
async fn publication_poll_holds_existing_revocation_writer_serialization() {
    let p = provider(200, token_reply(), None);
    let tmp = tempfile::tempdir().unwrap();
    let (script, _) = aws(tmp.path());
    let f = Arc::new(fixture(Some(minter(&script, &p.endpoint)), vec![grant(1, 1000)]).await);
    let c = RequestContext {
        invocation: Default::default(),
        peer: f.device,
        local: f.hub,
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
    };
    let r = request("openai_realtime", 1);
    let reply = f.kernel.handle(c.clone(), r.clone()).await;
    let publication = f.kernel.publication(&c, &r, &reply).unwrap();
    let (arrived_tx, arrived) = mpsc::channel();
    let (release, rx) = mpsc::channel();
    let poll = {
        let p = publication.clone();
        tokio::task::spawn_blocking(move || {
            p.with_poll(&mut || {
                arrived_tx.send(()).unwrap();
                rx.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(())
            })
        })
    };
    tokio::task::spawn_blocking(move || arrived.recv_timeout(Duration::from_secs(5)).unwrap())
        .await
        .unwrap();
    let revoke = {
        let f = f.clone();
        tokio::spawn(async move { f.kernel.revoke_peer(f.device).await })
    };
    tokio::time::sleep(Duration::from_millis(25)).await;
    assert!(
        !revoke.is_finished(),
        "revocation cannot commit inside an actual poll critical section"
    );
    release.send(()).unwrap();
    poll.await.unwrap().unwrap();
    revoke.await.unwrap().unwrap();
    assert!(
        publication
            .with_poll(&mut || panic!("post-revoke poll"))
            .is_err()
    );
    tokio::time::timeout(Duration::from_secs(1), publication.cancelled())
        .await
        .unwrap();
}
