//! ADR-0038 manage.read unary reply publication fence, over the REAL encrypted
//! iroh `Session -> DeviceHandler -> Authority -> runtime WAL` path. The
//! `Held` wrapper delegates every handler call and the real receiver
//! publication; it only parks `enter` (and optionally ignores cancellation) so a
//! reply can be HELD between handler return and transport write while local
//! administration changes ownership. It never grants anything itself.
//! Not the full ADR acceptance: no streaming/log/status surfaces or router saga.
use super::*;
use coglet_proto::{
    private_ownership::{Preparation, Terms},
    signing,
    transport::{ALPN, PublicationRefused, ReplyPublication, Role, Session},
};
use iroh::{Endpoint, SecretKey, endpoint::presets};
use std::sync::atomic::AtomicUsize;
use std::time::Duration;

struct Enrollment;
impl OperationHandler for Enrollment {
    fn handle<'a>(
        &'a self,
        ctx: RequestContext,
        req: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            json!({"type":"reply","correlation_id":req["correlation_id"],"result":{"selection":{"version":"2.0"},"device":ctx.peer.to_string(),"hub":ctx.local.to_string()}})
        })
    }
}

#[derive(Default)]
struct Gate {
    hold: AtomicBool,
    released: Mutex<bool>,
    cv: std::sync::Condvar,
    entered: AtomicUsize,
    pending: AtomicUsize,
}
impl Gate {
    fn release(&self) {
        *self.released.lock().unwrap() = true;
        self.cv.notify_all();
    }
}

struct Held {
    inner: Arc<DeviceHandler>,
    gate: Arc<Gate>,
    honor_cancel: bool,
}
impl OperationHandler for Held {
    fn handle<'a>(
        &'a self,
        context: RequestContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        self.inner.handle(context, request)
    }
    fn publication(
        &self,
        context: &RequestContext,
        request: &Value,
        reply: &Value,
    ) -> Option<Arc<dyn ReplyPublication>> {
        let inner = self.inner.publication(context, request, reply)?;
        Some(Arc::new(HeldPublication {
            inner,
            gate: self.gate.clone(),
            honor_cancel: self.honor_cancel,
        }))
    }
}
struct HeldPublication {
    inner: Arc<dyn ReplyPublication>,
    gate: Arc<Gate>,
    honor_cancel: bool,
}
impl ReplyPublication for HeldPublication {
    fn with_poll(
        &self,
        poll: &mut dyn FnMut() -> std::result::Result<(), PublicationRefused>,
    ) -> std::result::Result<(), PublicationRefused> {
        if !self.gate.hold.load(Ordering::SeqCst) {
            return self.inner.with_poll(poll);
        }
        self.gate.entered.fetch_add(1, Ordering::SeqCst);
        let released = self.gate.released.lock().unwrap();
        let (released, _) = self
            .gate
            .cv
            .wait_timeout_while(released, Duration::from_secs(20), |r| !*r)
            .unwrap();
        if !*released {
            return Err(PublicationRefused);
        }
        drop(released);
        self.inner.with_poll(poll)
    }
    fn pending(&self) {
        self.gate.pending.fetch_add(1, Ordering::SeqCst);
    }
    fn cancelled(&self) -> Pin<Box<dyn Future<Output = ()> + Send + '_>> {
        if self.honor_cancel {
            self.inner.cancelled()
        } else {
            Box::pin(std::future::pending())
        }
    }
}

fn read(target: &str, path: &str, actor: &str, id: u64) -> Value {
    json!({"method":"manage.read","target":target,"correlation_id":format!("{id:032x}"),
        "params":{"path":path,"offset":0,"limit":4096},
        "context":{"actor":actor},"timeout_ms":10000})
}

struct Fixture {
    connection: iroh::endpoint::Connection,
    _root: tempfile::TempDir,
    hub: Endpoint,
    device: Endpoint,
    hub_key: SecretKey,
    device_key: SecretKey,
    hub_session: Session,
    handler: Arc<DeviceHandler>,
    gate: Arc<Gate>,
    coglet: String,
    source: String,
    path: String,
    owner: String,
    revoked: String,
    tasks: Vec<
        tokio::task::JoinHandle<std::result::Result<(), coglet_proto::transport::TransportError>>,
    >,
}

impl Fixture {
    async fn finish(self) {
        for task in &self.tasks {
            task.abort();
        }
        drop(self.handler);
        self.hub.close().await;
        self.device.close().await;
    }
    async fn wait_entered(&self, n: usize) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while self.gate.entered.load(Ordering::SeqCst) < n {
            assert!(std::time::Instant::now() < until, "reply never held");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
    async fn wait_idle(&self) {
        let until = std::time::Instant::now() + Duration::from_secs(10);
        while self.handler.active_private_publications(&self.coglet) != 0 {
            assert!(std::time::Instant::now() < until, "registration leaked");
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    }
}

async fn fixture(honor_cancel: bool) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    static NEXT: AtomicUsize = AtomicUsize::new(0);
    let serial = NEXT.fetch_add(1, Ordering::SeqCst);
    let key = |role: &str| {
        use sha2::{Digest, Sha256};
        SecretKey::from_bytes(&Sha256::digest(format!("private-read-slice:{serial}:{role}")).into())
    };
    let (hub_key, device_key) = (key("hub"), key("device"));
    let coglet_key = SecretKey::from_bytes(&[10; 32]);
    let coglet = format!("coglet:{}", coglet_key.public());
    let owner = format!("hub:{}", hub_key.public());
    let actor_of = |n: u8| format!("hub:{}", SecretKey::from_bytes(&[n; 32]).public());
    let (revoked, granted_unbound) = (actor_of(21), actor_of(22));

    let endpoint = |secret: SecretKey, alpn: bool| async move {
        let builder = Endpoint::builder(presets::Minimal)
            .clear_ip_transports()
            .bind_addr("127.0.0.1:0")
            .unwrap()
            .portmapper_config(iroh::endpoint::PortmapperConfig::Disabled)
            .transport_config(
                iroh::endpoint::QuicTransportConfig::builder()
                    .send_window(1024)
                    .stream_receive_window(1024u32.into())
                    .build(),
            )
            .secret_key(secret);
        if alpn {
            builder.alpns(vec![ALPN.to_vec()]).bind().await.unwrap()
        } else {
            builder.bind().await.unwrap()
        }
    };
    let hub = endpoint(hub_key.clone(), true).await;
    let device = endpoint(device_key.clone(), false).await;
    let listener = hub.clone();
    let accepted = tokio::spawn(async move { listener.accept().await.unwrap().await.unwrap() });
    let connection = device.connect(hub.addr(), ALPN).await.unwrap();
    let hub_connection = accepted.await.unwrap();
    let hub_session = Session::with_clock(
        hub_connection.clone(),
        hub.id(),
        Role::Hub,
        Arc::new(|| Some(10)),
    )
    .unwrap();
    let device_session =
        Session::with_clock(connection, device.id(), Role::Device, Arc::new(|| Some(10))).unwrap();

    let authority = Authority::open(root.path().join("authority.db")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let grants = vec![Grant {
        method: "manage.read".into(),
        target: Some(coglet.clone()),
        expires: 1000,
        generation: 7,
    }];
    let invite = authority
        .issue_invite(hub.id(), Duration::from_secs(30), grants.clone())
        .unwrap();
    authority.enroll(hub.id(), Some(&invite)).unwrap();
    for actor in [&owner, &revoked, &granted_unbound] {
        authority
            .provision_scope(
                hub.id(),
                &Scope {
                    actor: actor.clone(),
                    ticket: None,
                },
                &grants[0],
            )
            .unwrap();
    }
    let statement = json!({"purpose":"delegation","hub":hub.id().to_string(),"device":device.id().to_string(),"coglet":coglet,"generation":9,"expires":1000,"methods":["manage.read"]});
    let proof = json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(coglet_key.sign(&signing::preimage("delegation",&statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub.id(), device.id(), &coglet, &proof, || Some(10))
        .unwrap();

    let wal_root = root.path().join("wal");
    let wal = wal_root.join(digest(coglet.as_bytes())).join("state.wal");
    create_private_dir(wal.parent().unwrap()).unwrap();
    let delegation = proof.clone();
    let (source, step) = crate::execution::seed_classified_heard(&wal, &coglet, |service| {
        service
            .managed_install(
                &json!({"live_commit":"a".repeat(40),"delegation":delegation}),
                &"f".repeat(32),
            )
            .unwrap();
        service.managed_start().unwrap();
    });

    let path = format!("@step/{step}");
    let config = DeviceConfig {
        hub: hub.id(),
        device: device.id(),
        wal_root: wal_root.clone(),
        quarantine: root.path().join("quarantine"),
        catalog: json!([]),
        grants: json!({"coglet":coglet,"operations":[],"resources":[]}),
        kill_switch: None,
        targets: BTreeMap::from([(
            coglet.clone(),
            TargetPin {
                trace_archive: None,
                manage: ManageLimits {
                    read_paths: vec![
                        "@step/".into(),
                        crate::heard::PATH.into(),
                        "/data/".into(),
                        "/logs/".into(),
                    ],
                    write_paths: vec![],
                },
                grant_generation: 7,
                delegation_generation: 9,
                native_schedule: None,
            },
        )]),
        adapter: None,
        profile: None,
    };
    let handler = Arc::new(
        DeviceHandler::new(
            config,
            authority.clone(),
            root.path().join("no-git-validator"),
            Arc::new(|| Some(10)),
        )
        .unwrap(),
    );
    let serving_hub = tokio::spawn(hub_session.clone().serve(Arc::new(Enrollment)));
    let gate = Arc::new(Gate::default());
    let held = Arc::new(Held {
        inner: handler.clone(),
        gate: gate.clone(),
        honor_cancel,
    });
    let serving_device = tokio::spawn(device_session.clone().serve(held));
    let enroll = json!({"method":"hub.enroll","target":null,"correlation_id":"01".repeat(16),"params":{"invite":null,"offer":{"versions":["2.0"]}},"timeout_ms":10000});
    assert_eq!(
        device_session.request(enroll).await.unwrap()["result"]["selection"]["version"],
        "2.0"
    );
    Fixture {
        connection: hub_connection,
        _root: root,
        hub,
        device,
        hub_key,
        device_key,
        hub_session,
        handler,
        gate,
        coglet,
        source,
        path,
        owner,
        revoked,
        tasks: vec![serving_hub, serving_device],
    }
}

fn client_read(
    f: &Fixture,
    id: u64,
    actor: &str,
) -> tokio::task::JoinHandle<std::result::Result<Value, coglet_proto::transport::TransportError>> {
    let session = f.hub_session.clone();
    let request = read(&f.coglet, &f.path, actor, id);
    tokio::spawn(async move { session.request(request).await })
}

async fn finished<T>(task: tokio::task::JoinHandle<T>) -> T {
    tokio::time::timeout(Duration::from_secs(15), task)
        .await
        .expect("client read never finished")
        .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn authorized_read_publishes_through_the_fence_and_releases_registration() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let reply = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 1))
        .await
        .unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{reply}"
    );
    f.wait_idle().await;

    // A reply HELD at the fence and released unchanged is delivered intact.
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 2, &f.owner);
    f.wait_entered(1).await;
    assert!(!held.is_finished(), "no byte may be written while held");
    f.gate.release();
    let reply = finished(held).await.unwrap();
    assert!(
        reply["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{reply}"
    );
    f.wait_idle().await;
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn held_reply_with_old_revision_is_refused_after_revoke_and_rebind() {
    // Cancellation is ignored: only the per-poll durable revision check can stop it.
    let f = fixture(false).await;
    for actor in [&f.owner, &f.revoked] {
        f.handler
            .bind_private_actor(&f.coglet, &f.source, 1, actor)
            .await
            .unwrap();
    }
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 3, &f.revoked);
    f.wait_entered(1).await;

    // Revoke durably (the unbind then waits for the held registration), then
    // rebind the same actor at the same epoch.
    let admin = f.handler.clone();
    let (coglet, source, revoked) = (f.coglet.clone(), f.source.clone(), f.revoked.clone());
    let unbinding =
        tokio::spawn(async move { admin.unbind_private_actor(&coglet, &source, &revoked).await });
    let until = std::time::Instant::now() + Duration::from_secs(10);
    while f
        .handler
        .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.revoked)
        .is_ok()
    {
        assert!(
            std::time::Instant::now() < until,
            "revocation never durable"
        );
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.revoked)
        .await
        .unwrap();
    assert!(
        f.handler
            .authorize_private_export(&f.coglet, &f.source, "speech.position", &f.revoked)
            .is_ok(),
        "the actor is bound again at the same epoch"
    );
    f.gate.release();
    // The captured pre-revocation reply is NOT resurrected: the stream is reset
    // and no frame (let alone private text) reaches the peer.
    assert!(finished(held).await.is_err());
    unbinding.await.unwrap().unwrap();
    f.wait_idle().await;

    // The rebound actor reads fresh data through a new publication.
    f.gate.hold.store(false, Ordering::SeqCst);
    let fresh = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.revoked, 4))
        .await
        .unwrap();
    assert!(
        fresh["result"]["text"]
            .as_str()
            .is_some_and(|t| t.contains("speech.start")),
        "{fresh}"
    );
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn blocked_private_read_write_releases_fences_and_resets_before_unbind() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    // Both endpoints advertised 1024-byte windows BEFORE connection. Do not
    // consume reply bytes: a real larger read reply exhausts QUIC flow credit.
    let (mut send, mut recv) = f.connection.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &read(&f.coglet, &f.path, &f.owner, 80))
        .await
        .unwrap();
    send.finish().unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        while f.gate.pending.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .expect("must observe actual poll_write Pending, not only held admission");
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);
    // These durable local operations require the runtime lock; completion while
    // the peer is not reading establishes Pending released the publication lock.
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    let result = tokio::time::timeout(Duration::from_secs(3), recv.read_to_end(16384))
        .await
        .unwrap();
    assert!(
        matches!(result, Err(iroh::endpoint::ReadToEndError::Read(iroh::endpoint::ReadError::Reset(code))) if code == 1u32.into()),
        "expected actual code-1 reset, got {result:?}"
    );
    let after = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 81))
        .await
        .unwrap();
    assert_eq!(after["error"]["code"], "permission_denied");
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn identical_read_invocations_cannot_exchange_revision_captures() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let request = read(&f.coglet, &f.path, &f.owner, 70);
    let context = || RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let a = context();
    let reply_a = f.handler.handle(a.clone(), request.clone()).await;
    assert_eq!(reply_a["type"], "reply", "{reply_a}");
    f.handler
        .unbind_private_actor(&f.coglet, &f.source, &f.owner)
        .await
        .unwrap();
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let b = context();
    let reply_b = f.handler.handle(b.clone(), request.clone()).await;
    assert_eq!(reply_a, reply_b);
    let old = f.handler.publication(&a, &request, &reply_a).unwrap();
    let fresh = f.handler.publication(&b, &request, &reply_b).unwrap();
    let mut disclosed = false;
    assert!(
        old.with_poll(&mut || {
            disclosed = true;
            Ok(())
        })
        .is_err()
    );
    assert!(!disclosed, "old invocation must not take later capture");
    assert!(
        fresh
            .with_poll(&mut || {
                disclosed = true;
                Ok(())
            })
            .is_ok()
    );
    assert!(disclosed, "fresh invocation remains independently usable");
    drop((old, fresh));
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn publication_authority_serializes_through_the_actual_poll_callback() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    let request = read(&f.coglet, &f.path, &f.owner, 71);
    let context = RequestContext {
        peer: f.hub.id(),
        local: f.device.id(),
        deadline: tokio::time::Instant::now() + Duration::from_secs(10),
        invocation: Arc::new(()),
    };
    let reply = f.handler.handle(context.clone(), request.clone()).await;
    let publication = f.handler.publication(&context, &request, &reply).unwrap();
    let gate = Arc::new(Gate::default());
    let g = gate.clone();
    let p = publication.clone();
    let polling = tokio::task::spawn_blocking(move || {
        p.with_poll(&mut || {
            g.entered.store(1, Ordering::SeqCst);
            let released = g.released.lock().unwrap();
            let (released, _) =
                g.cv.wait_timeout_while(released, Duration::from_secs(5), |r| !*r)
                    .unwrap();
            assert!(*released);
            Ok(())
        })
    });
    tokio::time::timeout(Duration::from_secs(3), async {
        while gate.entered.load(Ordering::SeqCst) == 0 {
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    // Authority's actual mutex is still held inside the callback, not merely
    // the unrelated per-target ownership fence. Revoke cannot pass this poll.
    let independent = rusqlite::Connection::open(f._root.path().join("authority.db")).unwrap();
    independent.busy_timeout(Duration::ZERO).unwrap();
    assert!(
        independent.execute_batch("BEGIN IMMEDIATE").is_err(),
        "publication callback must retain cross-connection writer fence"
    );
    let authority = f.handler.inner.authority.clone();
    let (hub, target) = (f.hub.id(), f.coglet.clone());
    let revoking = tokio::task::spawn_blocking(move || authority.revoke_delegation(hub, &target));
    gate.release();
    polling.await.unwrap().unwrap();
    revoking.await.unwrap().unwrap();
    let mut disclosed = false;
    assert!(
        publication
            .with_poll(&mut || {
                disclosed = true;
                Ok(())
            })
            .is_err()
    );
    assert!(!disclosed);
    drop(publication);
    f.finish().await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn prepare_resets_held_private_stream_before_ack() {
    let f = fixture(true).await;
    f.handler
        .bind_private_actor(&f.coglet, &f.source, 1, &f.owner)
        .await
        .unwrap();
    f.gate.hold.store(true, Ordering::SeqCst);
    let held = client_read(&f, 5, &f.owner);
    f.wait_entered(1).await;
    assert_eq!(f.handler.active_private_publications(&f.coglet), 1);

    let terms = Terms {
        router: f.hub.id().to_string(),
        source: f.source.clone(),
        transfer_id: "ab".repeat(16),
        old_coglet: f.coglet.clone(),
        new_coglet: format!("coglet:{}", SecretKey::from_bytes(&[11; 32]).public()),
        old_runtime: f.device.id().to_string(),
        new_runtime: SecretKey::from_bytes(&[12; 32]).public().to_string(),
        old_delegation_generation: 9,
        new_delegation_generation: 4,
        old_epoch: 1,
        new_epoch: 2,
        event_kinds: vec!["speech.position".into()],
    };
    let preparation = Preparation::sign(terms, &f.hub_key).unwrap();
    f.handler.pin_private_transfer(&preparation).await.unwrap();
    let admin = f.handler.clone();
    let prep = preparation.clone();
    let key = f.device_key.clone();
    let preparing = tokio::spawn(async move { admin.prepare_private_transfer(&prep, &key).await });
    tokio::time::timeout(Duration::from_secs(3), async {
        loop {
            if f.handler
                .private_status(&f.coglet, &f.source)
                .await
                .unwrap()
                .unwrap()
                .state
                == PrivateState::Fenced
            {
                break;
            }
            tokio::task::yield_now().await;
        }
    })
    .await
    .unwrap();
    assert!(
        !preparing.is_finished(),
        "ack must await blocking stream custody"
    );
    f.gate.release();
    preparing.await.unwrap().unwrap();
    // Ack exists only after the late worker checked the durable fence, reset
    // the owned stream and dropped its registration.
    assert_eq!(f.handler.active_private_publications(&f.coglet), 0);
    assert!(
        finished(held).await.is_err(),
        "the held stream must be reset, never published"
    );
    let after = f
        .hub_session
        .request(read(&f.coglet, &f.path, &f.owner, 6))
        .await
        .unwrap();
    assert_eq!(after["error"]["code"], "permission_denied", "{after}");
    assert!(after.get("result").is_none(), "{after}");
    f.finish().await;
}
