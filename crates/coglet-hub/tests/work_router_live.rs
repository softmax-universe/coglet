//! Live (per-poll fenced) WorkRouter dispatch over real iroh `coglet/peering/0`,
//! real on-disk Stores and real Authority writers on the same database file.
//! Synthetic data only. Negative proofs use a scripted raw QUIC peer so the
//! test can hold streams, constrain receive windows and observe the actual
//! RESET/STOP error codes; the positive proof uses two real PeeringRouters.
use coglet_hub::{
    Error, Store,
    memory_boundary::Witness,
    peering::{
        AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, PeeringLimits, PeeringRouter,
    },
    work_router::{
        DispatchPlan, Ingested, MsgKind, WitnessPin, WorkClock, WorkLink, WorkRole,
        drive::{LiveDriver, LiveLimits},
    },
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    peering::{PEERING_ALPN, PeeringContext, PeeringHandler, PeeringSession, peer_enrolled},
    signing,
    wire::{read_frame, write_frame},
};
use iroh::{
    Endpoint, EndpointAddr, SecretKey,
    endpoint::{
        Connection, QuicTransportConfig, ReadError, RecvStream, SendStream, VarInt, presets,
    },
};
use serde_json::{Value, json};
use std::{
    future::Future,
    net::SocketAddr,
    pin::Pin,
    sync::{
        Arc, Mutex,
        atomic::{AtomicU64, Ordering},
    },
    time::Duration,
};
use tokio::sync::mpsc;

const CAPS: [&str; 3] = ["intent.request", "intent.cancel", "intent.report"];

#[path = "support/work_dispatch_publication.rs"]
mod dispatch_publication;

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn private_link_is_refused_before_attempt_or_stream() {
    let mut rig = Rig::with_private(Mode::Scripted(None), true).await;
    let id = rig.admit("fa", 900_000, "private fixture never sent");
    let driver = rig.driver(1);
    assert!(matches!(
        driver
            .dispatch(
                &rig.a.store,
                &rig.sess_a,
                WorkRole::Origin,
                &id,
                MsgKind::Request
            )
            .await,
        Err(Error::Denied)
    ));
    assert!(msg_row(&rig.a, &id).is_none());
    assert_eq!(driver.available(), 1);
    assert!(
        tokio::time::timeout(
            Duration::from_millis(100),
            rig.held.as_mut().unwrap().recv()
        )
        .await
        .is_err()
    );
    rig.close().await;
}

struct Node {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Arc<Mutex<Store>>,
    authority: Authority,
    witness: Witness,
}
fn node(coglet: &SecretKey) -> Node {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("kernel.db");
    let store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
    let hub = SecretKey::generate().public();
    let device = SecretKey::generate().public();
    let target = format!("coglet:{}", coglet.public());
    let scope = Scope {
        actor: format!("hub:{hub}"),
        ticket: None,
    };
    let grant = Grant {
        method: "hub.inbox".into(),
        target: Some(target.clone()),
        generation: 5,
        expires: u64::MAX,
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let sig = coglet.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":coglet.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
    Node {
        _dir: dir,
        path,
        store: Arc::new(Mutex::new(store)),
        authority,
        witness: Witness {
            hub,
            device,
            target,
            scope,
            grant,
            delegation_generation: 4,
        },
    }
}

const NOW: WorkClock = WorkClock {
    unix_s: Some(100),
    logical_us: Some(100),
};

fn actor(c: &str) -> String {
    c.repeat(32)
}
#[allow(clippy::too_many_arguments)]
fn pin_peering(
    s: &mut Store,
    household: &str,
    local: &str,
    remote: &str,
    attending: &str,
    face: &str,
    exec: &str,
    remote_actor: &str,
    local_is_origin: bool,
) {
    s.peering_pin_link(&PeerLinkPin {
        household: household.into(),
        local_router: local.into(),
        remote_router: remote.into(),
        attending: attending.into(),
    })
    .unwrap();
    for cap in CAPS {
        let (sender, receiver, origin, target) = if cap == "intent.report" {
            if local_is_origin {
                (remote, local, exec, face)
            } else {
                (local, remote, exec, face)
            }
        } else if local_is_origin {
            (local, remote, face, exec)
        } else {
            (remote, local, face, exec)
        };
        s.peering_pin_route(&PeerRoutePin {
            household: household.into(),
            sender: sender.into(),
            receiver: receiver.into(),
            origin: origin.into(),
            target: target.into(),
            capability: cap.into(),
        })
        .unwrap();
        s.peering_pin_origin_binding(&OriginBinding {
            sender: remote.into(),
            origin: if cap == "intent.report" {
                exec.into()
            } else {
                face.into()
            },
            actor: remote_actor.into(),
            ticket: None,
        })
        .unwrap();
        for layer in AuthorityLayer::ALL {
            s.peering_set_layer_grant(layer, cap, true).unwrap();
        }
    }
}

/// Peering handler for the origin side of the scripted-peer rig: it only
/// answers enrollment (the scripted peer enrolls toward it) and refuses routes.
struct EnrollOnly;
impl PeeringHandler for EnrollOnly {
    fn handle_enroll<'a>(
        &'a self,
        _ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move { peer_enrolled(request["correlation_id"].as_str().unwrap()) })
    }
    fn handle_route<'a>(
        &'a self,
        _ctx: PeeringContext,
        request: Value,
    ) -> Pin<Box<dyn Future<Output = Value> + Send + 'a>> {
        Box::pin(async move {
            coglet_proto::peering::peer_failure(
                request["correlation_id"].as_str().unwrap(),
                "unavailable",
                false,
            )
        })
    }
}

type Held = (SendStream, RecvStream);

enum Mode {
    /// Two real PeeringRouters.
    Real,
    /// Scripted raw QUIC peer; optional tiny per-stream receive window.
    Scripted(Option<u32>),
}

struct Rig {
    a: Node,
    b: Node,
    owner: String,
    face: String,
    exec: String,
    link_a: WorkLink,
    ep_a: Endpoint,
    ep_b: Endpoint,
    sess_a: PeeringSession,
    sess_b: Option<PeeringSession>,
    held: Option<mpsc::UnboundedReceiver<Held>>,
    _conn_b: Option<Connection>,
    tasks: Vec<tokio::task::JoinHandle<()>>,
    logical: Arc<AtomicU64>,
}

impl Rig {
    async fn new(mode: Mode) -> Self {
        Self::with_private(mode, false).await
    }
    async fn with_private(mode: Mode, private: bool) -> Self {
        let face_key = SecretKey::generate();
        let exec_key = SecretKey::generate();
        let (a, b) = (node(&face_key), node(&exec_key));
        let mk = |window: Option<u32>| async move {
            let mut builder = Endpoint::builder(presets::Minimal)
                .alpns(vec![PEERING_ALPN.to_vec()])
                .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
                .unwrap();
            if let Some(w) = window {
                // Constrain BOTH sides' windows before the connection exists:
                // the receiver's per-stream credit and the sender's local buffer,
                // otherwise a write is merely buffered and never returns Pending.
                builder = builder.transport_config(
                    QuicTransportConfig::builder()
                        .stream_receive_window(VarInt::from_u32(w))
                        .send_window(u64::from(w))
                        .build(),
                );
            }
            builder.bind().await.unwrap()
        };
        let window = match &mode {
            Mode::Scripted(w) => *w,
            Mode::Real => None,
        };
        let (ep_a, ep_b) = (mk(window).await, mk(window).await);
        let (hub_a, hub_b) = (format!("hub:{}", ep_a.id()), format!("hub:{}", ep_b.id()));
        let household = "7".repeat(32);
        let face = a.witness.target.clone();
        let exec = b.witness.target.clone();
        let owner = format!("coglet:{}", "0b".repeat(32));
        let (actor_a, actor_b) = (actor("a1"), actor("b2"));
        pin_peering(
            &mut a.store.lock().unwrap(),
            &household,
            &hub_a,
            &hub_b,
            &hub_a,
            &face,
            &exec,
            &actor_b,
            true,
        );
        pin_peering(
            &mut b.store.lock().unwrap(),
            &household,
            &hub_b,
            &hub_a,
            &hub_a,
            &face,
            &exec,
            &actor_a,
            false,
        );
        let link =
            |role, local: &str, remote: &str, send: &str, recv: &str, w: &Witness| WorkLink {
                role,
                household: household.clone(),
                local_router: local.into(),
                remote_router: remote.into(),
                origin: face.clone(),
                owner: owner.clone(),
                executor: exec.clone(),
                send_actor: send.into(),
                send_ticket: None,
                recv_actor: recv.into(),
                recv_ticket: None,
                private: private.then(|| coglet_hub::work_router::PrivateBinding {
                    source: format!("surface:{}", "ab".repeat(32)),
                    epoch: 1,
                }),
                clock_offset: 0,
                witness: WitnessPin::of(w),
            };
        let link_a = link(
            WorkRole::Origin,
            &hub_a,
            &hub_b,
            &actor_a,
            &actor_b,
            &a.witness,
        );
        let link_b = link(
            WorkRole::Executor,
            &hub_b,
            &hub_a,
            &actor_b,
            &actor_a,
            &b.witness,
        );
        a.store
            .lock()
            .unwrap()
            .work_router_pin_link(&link_a)
            .unwrap();
        b.store
            .lock()
            .unwrap()
            .work_router_pin_link(&link_b)
            .unwrap();

        let b_listen = ep_b.clone();
        let accepted = tokio::spawn(async move { b_listen.accept().await.unwrap().await.unwrap() });
        let addr_b = EndpointAddr::new(ep_b.id())
            .with_ip_addr(ep_b.bound_sockets().into_iter().next().unwrap());
        let conn_a = ep_a.connect(addr_b, PEERING_ALPN).await.unwrap();
        let conn_b = accepted.await.unwrap();
        let sess_a = PeeringSession::new(conn_a, ep_a.id()).unwrap();
        let mut tasks = Vec::new();
        let (mut sess_b, mut held, mut keep) = (None, None, None);
        let enroll_a = json!({"method":"peer.enroll","correlation_id":"81".repeat(16),"household":household,
            "sender":hub_a,"receiver":hub_b,"attending":hub_a,"offer":{"versions":["0.1"]}});
        match mode {
            Mode::Real => {
                let router = |ep: &Endpoint, n: &Node| {
                    Arc::new(PeeringRouter::new(
                        ep.id(),
                        n.store.clone(),
                        Arc::new(|| Some(100)),
                        Arc::new(|| true),
                        PeeringLimits::default(),
                    ))
                };
                let (ra, rb) = (router(&ep_a, &a), router(&ep_b, &b));
                let sb = PeeringSession::new(conn_b, ep_b.id()).unwrap();
                tasks.push(tokio::spawn({
                    let s = sess_a.clone();
                    async move {
                        let _ = s.serve(ra as Arc<dyn PeeringHandler>).await;
                    }
                }));
                tasks.push(tokio::spawn({
                    let s = sb.clone();
                    async move {
                        let _ = s.serve(rb as Arc<dyn PeeringHandler>).await;
                    }
                }));
                assert_eq!(
                    sess_a.enroll(enroll_a).await.unwrap()["method"],
                    "peer.enrolled"
                );
                let enroll_b = json!({"method":"peer.enroll","correlation_id":"82".repeat(16),"household":household,
                    "sender":hub_b,"receiver":hub_a,"attending":hub_a,"offer":{"versions":["0.1"]}});
                assert_eq!(
                    sb.enroll(enroll_b).await.unwrap()["method"],
                    "peer.enrolled"
                );
                sess_b = Some(sb);
            }
            Mode::Scripted(_) => {
                tasks.push(tokio::spawn({
                    let s = sess_a.clone();
                    async move {
                        let _ = s
                            .serve(Arc::new(EnrollOnly) as Arc<dyn PeeringHandler>)
                            .await;
                    }
                }));
                // Scripted peer enrolls toward A on its own stream.
                let (mut send, mut recv) = conn_b.open_bi().await.unwrap();
                write_frame(
                    &mut send,
                    &json!({"method":"peer.enroll","correlation_id":"82".repeat(16),"household":household,
                        "sender":hub_b,"receiver":hub_a,"attending":hub_a,"offer":{"versions":["0.1"]}}),
                )
                .await
                .unwrap();
                send.finish().unwrap();
                // A enrolls toward the scripted peer; it answers enrolled.
                let (tx, rx) = mpsc::unbounded_channel::<Held>();
                let c = conn_b.clone();
                let answered = tokio::spawn(async move {
                    let (mut s, mut r) = c.accept_bi().await.unwrap();
                    let req = read_frame(&mut r).await.unwrap();
                    write_frame(
                        &mut s,
                        &peer_enrolled(req["correlation_id"].as_str().unwrap()),
                    )
                    .await
                    .unwrap();
                    s.finish().unwrap();
                    // From now on every stream is handed to the test UNREAD.
                    let c2 = c.clone();
                    tokio::spawn(async move {
                        while let Ok(h) = c2.accept_bi().await {
                            if tx.send(h).is_err() {
                                break;
                            }
                        }
                    });
                });
                assert_eq!(
                    sess_a.enroll(enroll_a).await.unwrap()["method"],
                    "peer.enrolled"
                );
                let reply = read_frame(&mut recv).await.unwrap();
                assert_eq!(reply["method"], "peer.enrolled");
                answered.await.unwrap();
                assert!(sess_a.is_mutually_enrolled());
                held = Some(rx);
                keep = Some(conn_b);
            }
        }
        Self {
            a,
            b,
            owner,
            face,
            exec,
            link_a,
            ep_a,
            ep_b,
            sess_a,
            sess_b,
            held,
            _conn_b: keep,
            tasks,
            logical: Arc::new(AtomicU64::new(100)),
        }
    }
    fn driver(&self, max: usize) -> LiveDriver {
        let l = self.logical.clone();
        LiveDriver::new(
            Arc::new(move || WorkClock {
                unix_s: Some(100),
                logical_us: Some(l.load(Ordering::SeqCst)),
            }),
            Some(0),
            LiveLimits {
                max_in_flight: max,
                freshness: Duration::from_millis(400),
                check_interval: Duration::from_millis(20),
            },
        )
        .unwrap()
    }
    fn request(&self, id: &str, deadline: u64, text: &str) -> Value {
        json!({"request":id.repeat(16),"owner":self.owner,"executor":self.exec,
               "turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":deadline,
               "kind":"ask","text":text})
    }
    fn complete(&self, req: &Value, status: &str) -> Value {
        json!({"request":req["request"],"owner":req["owner"],"executor":req["executor"],
              "turn":req["turn"],"call":req["call"],"epoch":req["epoch"],"deadline":req["deadline"],
              "status":status,"summary":"done"})
    }
    fn admit(&self, id: &str, deadline: u64, text: &str) -> String {
        let req = self.request(id, deadline, text);
        self.a
            .store
            .lock()
            .unwrap()
            .work_router_admit_request(&self.a.witness, &req, &NOW)
            .unwrap();
        req["request"].as_str().unwrap().to_owned()
    }
    fn spawn_dispatch(
        &self,
        driver: &LiveDriver,
        id: &str,
        kind: MsgKind,
    ) -> tokio::task::JoinHandle<Result<Option<String>, Error>> {
        let (d, s, sess, id) = (
            driver.clone(),
            self.a.store.clone(),
            self.sess_a.clone(),
            id.to_owned(),
        );
        tokio::spawn(async move { d.dispatch(&s, &sess, WorkRole::Origin, &id, kind).await })
    }
    async fn next_held(&mut self) -> Held {
        tokio::time::timeout(Duration::from_secs(5), self.held.as_mut().unwrap().recv())
            .await
            .expect("scripted peer saw no route stream")
            .unwrap()
    }
    async fn close(self) {
        for t in &self.tasks {
            t.abort();
        }
        self.ep_a.close().await;
        self.ep_b.close().await;
    }
}

/// (state, attempts) of one retained message, read through an independent
/// read-only SQLite connection (never the Store under test).
fn msg_row(n: &Node, corr: &str) -> Option<(String, u32)> {
    let db =
        rusqlite::Connection::open_with_flags(&n.path, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    db.query_row(
        "SELECT state,attempts FROM work_router_msgs WHERE corr=?1",
        [corr],
        |r| Ok((r.get(0)?, r.get(1)?)),
    )
    .ok()
}
fn code(v: VarInt) -> u64 {
    u64::from(v)
}
async fn within<T>(secs: u64, f: impl Future<Output = T>) -> T {
    tokio::time::timeout(Duration::from_secs(secs), f)
        .await
        .expect("timed out")
}
/// The scripted peer reads the complete request frame and then holds the reply.
async fn read_request(h: &mut Held) -> Value {
    within(5, read_frame(&mut h.1)).await.unwrap()
}
/// The origin's fence must reset our send half with code 1 (STOP_SENDING).
async fn expect_stopped_code1(h: &mut Held) {
    let stopped = within(5, h.0.stopped()).await.unwrap();
    assert_eq!(code(stopped.expect("peer sent STOP_SENDING")), 1);
}

const DEADLINE: u64 = 1_000_000;

#[tokio::test]
async fn live_authority_revoked_while_reply_blocked_resets_stream_unknown_and_never_resends() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("11", DEADLINE, "what is on my calendar");
    let driver = rig.driver(2);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    let frame = read_request(&mut held).await;
    assert_eq!(frame["correlation_id"], id);
    assert_eq!(frame["capability"], "intent.request");
    // The drive is blocked on the reply, holding its capacity and a durable mark.
    tokio::time::sleep(Duration::from_millis(150)).await;
    assert!(!task.is_finished());
    assert_eq!(driver.available(), 1);
    assert_eq!(msg_row(&rig.a, &id), Some(("attempted".into(), 1)));

    // Independent Authority writer (separate connection to the same database
    // file) revokes the pinned Face runtime while the reply is outstanding.
    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    let out = within(5, task).await.unwrap();
    assert!(matches!(out, Err(Error::Denied)), "{out:?}");
    expect_stopped_code1(&mut held).await;
    // Effect is UNKNOWN (a poll happened); never accepted, never reset to prepared.
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    assert_eq!(
        rig.a
            .store
            .lock()
            .unwrap()
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    // Capacity released only after the child finished; nothing was re-executed.
    assert_eq!(driver.available(), 2);
    let again = driver
        .dispatch(
            &rig.a.store,
            &rig.sess_a,
            WorkRole::Origin,
            &id,
            MsgKind::Request,
        )
        .await;
    assert!(
        matches!(again, Err(Error::Denied | Error::Authority(_))),
        "{again:?}"
    );
    assert!(
        tokio::time::timeout(
            Duration::from_millis(300),
            rig.held.as_mut().unwrap().recv()
        )
        .await
        .is_err(),
        "a second route stream must never be opened"
    );
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    rig.close().await;
}

#[tokio::test]
async fn live_peering_kill_latch_while_reply_blocked_resets_stream() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("12", DEADLINE, "ask");
    let driver = rig.driver(1);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    read_request(&mut held).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!task.is_finished());
    rig.a
        .store
        .lock()
        .unwrap()
        .peering_latch_local_kill()
        .unwrap();
    assert!(matches!(within(5, task).await.unwrap(), Err(Error::Denied)));
    expect_stopped_code1(&mut held).await;
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    rig.close().await;
}

#[tokio::test]
async fn live_logical_deadline_expiry_while_reply_blocked_resets_stream() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("13", 5_000, "ask");
    let driver = rig.driver(1);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    read_request(&mut held).await;
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(!task.is_finished(), "still within the logical deadline");
    // Only the trusted logical clock moves: no Store or Authority mutation.
    rig.logical.store(5_000, Ordering::SeqCst);
    let out = within(5, task).await.unwrap();
    assert!(matches!(out, Err(Error::DeadlineExceeded)), "{out:?}");
    expect_stopped_code1(&mut held).await;
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    // An expired attempted request is never resent by the driver.
    let again = driver
        .dispatch(
            &rig.a.store,
            &rig.sess_a,
            WorkRole::Origin,
            &id,
            MsgKind::Request,
        )
        .await;
    assert!(again.is_err());
    assert!(
        tokio::time::timeout(
            Duration::from_millis(300),
            rig.held.as_mut().unwrap().recv()
        )
        .await
        .is_err()
    );
    rig.close().await;
}

#[tokio::test]
async fn live_flow_control_blocked_first_write_is_reset_code1_on_revocation() {
    // Stream receive window (1 KiB) is far below the ~3.6 KiB route frame, set
    // BEFORE the connection exists; the scripted peer never reads, so the very
    // first write can only make partial progress and then returns Pending.
    let mut rig = Rig::new(Mode::Scripted(Some(1024))).await;
    let text = "x".repeat(3000);
    let id = rig.admit("14", DEADLINE, &text);
    let driver = rig.driver(1);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert!(!task.is_finished(), "write must be blocked on flow control");
    // Reading now would grant credit and unblock the write: the peer does not
    // read until after the fence has fired.
    let mut buf = [0u8; 4096];

    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    let out = within(5, task).await.unwrap();
    assert!(matches!(out, Err(Error::Denied)), "{out:?}");
    // The reset reaches the peer's read half as code 1, never a clean FIN.
    let mut got = 0usize;
    let err = loop {
        match within(5, held.1.read(&mut buf)).await {
            Ok(Some(n)) => got += n,
            Ok(None) => panic!("clean FIN: the frame was fully delivered"),
            Err(e) => break e,
        }
    };
    assert!(
        matches!(err, ReadError::Reset(c) if code(c) == 1),
        "{err:?}"
    );
    assert!(got <= 1024, "at most the advertised window arrived: {got}");
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    assert_eq!(driver.available(), 1);
    rig.close().await;
}

#[tokio::test]
async fn live_capacity_is_reserved_before_the_attempted_mark_and_is_retryable() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id1 = rig.admit("15", DEADLINE, "one");
    let id2 = rig.admit("16", DEADLINE, "two");
    let driver = rig.driver(1);
    let t1 = rig.spawn_dispatch(&driver, &id1, MsgKind::Request);
    let mut h1 = rig.next_held().await;
    read_request(&mut h1).await;
    assert_eq!(driver.available(), 0);
    // Saturated: refused BEFORE any durable mark, so it is plainly retryable.
    let full = driver
        .dispatch(
            &rig.a.store,
            &rig.sess_a,
            WorkRole::Origin,
            &id2,
            MsgKind::Request,
        )
        .await;
    assert!(matches!(full, Err(Error::Full)), "{full:?}");
    assert_eq!(msg_row(&rig.a, &id2), None);
    assert_eq!(
        rig.a
            .store
            .lock()
            .unwrap()
            .work_router_state(WorkRole::Origin, &id2)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    // Peer answers the first; the authorized positive path completes normally.
    write_frame(&mut h1.0, &coglet_proto::peering::peer_accepted(&id1))
        .await
        .unwrap();
    h1.0.finish().unwrap();
    assert_eq!(
        within(5, t1).await.unwrap().unwrap().as_deref(),
        Some("accepted")
    );
    assert_eq!(driver.available(), 1);
    let t2 = rig.spawn_dispatch(&driver, &id2, MsgKind::Request);
    let mut h2 = rig.next_held().await;
    let f2 = read_request(&mut h2).await;
    assert_eq!(f2["correlation_id"], id2);
    write_frame(&mut h2.0, &coglet_proto::peering::peer_accepted(&id2))
        .await
        .unwrap();
    h2.0.finish().unwrap();
    assert_eq!(
        within(5, t2).await.unwrap().unwrap().as_deref(),
        Some("accepted")
    );
    rig.close().await;
}

#[tokio::test]
// Deliberate: the test owns the Store mutex so the child's final record blocks.
#[allow(clippy::await_holding_lock)]
async fn live_dropped_caller_cancels_io_and_capacity_stays_held_until_child_finishes() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("17", DEADLINE, "ask");
    let driver = rig.driver(1);
    let task = rig.spawn_dispatch(&driver, &id, MsgKind::Request);
    let mut held = rig.next_held().await;
    read_request(&mut held).await;
    // Make the child's final durable record wait: the test owns the Store mutex.
    let guard = rig.a.store.lock().unwrap();
    task.abort(); // caller future dropped mid-I/O
    assert!(task.await.unwrap_err().is_cancelled());
    // The child still resets the real stream (code 1) ...
    expect_stopped_code1(&mut held).await;
    // ... but keeps its capacity because it has not finished recording.
    assert_eq!(driver.available(), 0);
    assert_eq!(msg_row(&rig.a, &id), Some(("attempted".into(), 1)));
    drop(guard);
    for _ in 0..100 {
        if driver.available() == 1 {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    assert_eq!(driver.available(), 1);
    // Unknown effect retained; the cancelled message is never re-executed here.
    assert_eq!(msg_row(&rig.a, &id), Some(("unknown".into(), 1)));
    assert!(
        tokio::time::timeout(
            Duration::from_millis(300),
            rig.held.as_mut().unwrap().recv()
        )
        .await
        .is_err()
    );
    rig.close().await;
}

#[tokio::test]
async fn live_unauthorized_before_first_poll_sends_nothing() {
    let mut rig = Rig::new(Mode::Scripted(None)).await;
    let id = rig.admit("18", DEADLINE, "ask");
    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    let driver = rig.driver(1);
    let out = driver
        .dispatch(
            &rig.a.store,
            &rig.sess_a,
            WorkRole::Origin,
            &id,
            MsgKind::Request,
        )
        .await;
    assert!(out.is_err(), "{out:?}");
    assert_eq!(msg_row(&rig.a, &id), None, "no attempted mark");
    assert!(
        tokio::time::timeout(
            Duration::from_millis(300),
            rig.held.as_mut().unwrap().recv()
        )
        .await
        .is_err(),
        "no stream may be opened"
    );
    assert_eq!(driver.available(), 1);
    rig.close().await;
}

#[tokio::test]
async fn live_real_iroh_authorized_request_and_report_round_trip() {
    let rig = Rig::new(Mode::Real).await;
    let id = rig.admit("21", DEADLINE, "what is on my calendar");
    let req = rig.request("21", DEADLINE, "what is on my calendar");
    let driver = rig.driver(2);
    let a_state = |r: &Rig| {
        r.a.store
            .lock()
            .unwrap()
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
    };
    assert_eq!(
        driver
            .dispatch(
                &rig.a.store,
                &rig.sess_a,
                WorkRole::Origin,
                &id,
                MsgKind::Request
            )
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(a_state(&rig).as_deref(), Some("accepted"));
    assert_eq!(msg_row(&rig.a, &id), Some(("accepted".into(), 1)));
    // Already accepted: nothing is resent.
    assert_eq!(
        driver
            .dispatch(
                &rig.a.store,
                &rig.sess_a,
                WorkRole::Origin,
                &id,
                MsgKind::Request
            )
            .await
            .unwrap(),
        None
    );
    assert_eq!(driver.available(), 2);

    assert_eq!(
        rig.b
            .store
            .lock()
            .unwrap()
            .work_router_ingest_inbox(true)
            .unwrap(),
        Ingested::Request(id.clone())
    );
    assert_eq!(
        rig.b
            .store
            .lock()
            .unwrap()
            .work_router_assign(&id, true, &NOW)
            .unwrap(),
        req
    );
    let done = rig.complete(&req, "succeeded");
    assert_eq!(
        rig.b
            .store
            .lock()
            .unwrap()
            .work_router_complete(&rig.b.witness, &done, &NOW)
            .unwrap(),
        "terminal"
    );
    // Report back over the executor's live driver (disclosure authority fenced).
    let exec_driver = rig.driver(1);
    assert_eq!(
        exec_driver
            .dispatch(
                &rig.b.store,
                rig.sess_b.as_ref().unwrap(),
                WorkRole::Executor,
                &id,
                MsgKind::Report
            )
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        rig.a
            .store
            .lock()
            .unwrap()
            .work_router_ingest_inbox(true)
            .unwrap(),
        Ingested::Report {
            request: id.clone(),
            terminal: true
        }
    );
    assert_eq!(
        rig.a
            .store
            .lock()
            .unwrap()
            .work_router_take_report(&rig.a.witness, &id, true, &NOW)
            .unwrap(),
        done
    );
    // The long positive run left no spurious refusal or leaked capacity.
    assert_eq!(exec_driver.available(), 1);
    rig.close().await;
}

#[test]
fn live_invalid_limits_are_rejected() {
    let clock: Arc<dyn Fn() -> WorkClock + Send + Sync> = Arc::new(|| NOW);
    let bad = |l: LiveLimits| LiveDriver::new(clock.clone(), Some(0), l).is_err();
    let ok = LiveLimits::default();
    assert!(!bad(ok));
    assert!(bad(LiveLimits {
        max_in_flight: 0,
        ..ok
    }));
    assert!(bad(LiveLimits {
        check_interval: Duration::ZERO,
        ..ok
    }));
    assert!(bad(LiveLimits {
        freshness: ok.check_interval,
        ..ok
    }));
}

/// The callback itself owns the writer: an independent connection cannot revoke
/// between current authorization and the actual poll. Pending releases it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn atomic_poll_serializes_independent_writer_and_releases_on_pending() {
    let rig = Rig::new(Mode::Real).await;
    let id = rig.admit("32", DEADLINE, "ask");
    let plan = rig
        .a
        .store
        .lock()
        .unwrap()
        .work_router_begin_dispatch(
            WorkRole::Origin,
            &id,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    let path = rig.a.path.clone();
    let store = rig.a.store.clone();
    let r = id.clone();
    let p = plan.clone();
    tokio::task::spawn_blocking(move || {
        let mut independent = rusqlite::Connection::open(&path).unwrap();
        independent.busy_timeout(Duration::ZERO).unwrap();
        let result = store
            .lock()
            .unwrap()
            .work_router_poll_dispatch(
                WorkRole::Origin,
                &r,
                &p,
                Some(0),
                || NOW,
                || {
                    let e = independent
                        .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
                        .unwrap_err();
                    assert_eq!(
                        e.sqlite_error_code(),
                        Some(rusqlite::ErrorCode::DatabaseBusy)
                    );
                    std::task::Poll::<()>::Pending
                },
            )
            .unwrap();
        assert!(result.is_pending());
        // No writer survives a Pending callback.
        independent
            .transaction_with_behavior(rusqlite::TransactionBehavior::Immediate)
            .unwrap()
            .rollback()
            .unwrap();
    })
    .await
    .unwrap();
    rig.a.authority.revoke_peer(rig.a.witness.hub).unwrap();
    let polled = std::sync::atomic::AtomicBool::new(false);
    assert!(
        rig.a
            .store
            .lock()
            .unwrap()
            .work_router_poll_dispatch(
                WorkRole::Origin,
                &id,
                &plan,
                Some(0),
                || NOW,
                || {
                    polled.store(true, Ordering::Release);
                },
            )
            .is_err()
    );
    assert!(!polled.load(Ordering::Acquire));
    rig.close().await;
}

/// Sample after all authorization work, not merely on entering the worker.
#[tokio::test]
async fn atomic_poll_resamples_deadline_after_sql_before_effect() {
    let rig = Rig::new(Mode::Real).await;
    let id = rig.admit("33", DEADLINE, "ask");
    let plan = rig
        .a
        .store
        .lock()
        .unwrap()
        .work_router_begin_dispatch(
            WorkRole::Origin,
            &id,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    let samples = AtomicU64::new(0);
    let polled = std::sync::atomic::AtomicBool::new(false);
    assert!(matches!(
        rig.a.store.lock().unwrap().work_router_poll_dispatch(
            WorkRole::Origin,
            &id,
            &plan,
            Some(0),
            || {
                let mut now = NOW;
                if samples.fetch_add(1, Ordering::AcqRel) > 0 {
                    now.logical_us = Some(DEADLINE);
                }
                now
            },
            || {
                polled.store(true, Ordering::Release);
            },
        ),
        Err(Error::DeadlineExceeded)
    ));
    assert_eq!(samples.load(Ordering::Acquire), 2);
    assert!(!polled.load(Ordering::Acquire));
    rig.close().await;
}

/// Store-level re-check semantics for the executor report (no wire needed).
#[tokio::test]
async fn live_check_dispatch_rederives_report_disclosure_and_exact_attempt() {
    let rig = Rig::new(Mode::Real).await;
    let id = rig.admit("31", DEADLINE, "ask");
    let req = rig.request("31", DEADLINE, "ask");

    let driver = rig.driver(1);
    driver
        .dispatch(
            &rig.a.store,
            &rig.sess_a,
            WorkRole::Origin,
            &id,
            MsgKind::Request,
        )
        .await
        .unwrap();
    rig.b
        .store
        .lock()
        .unwrap()
        .work_router_ingest_inbox(true)
        .unwrap();
    rig.b
        .store
        .lock()
        .unwrap()
        .work_router_assign(&id, true, &NOW)
        .unwrap();
    rig.b
        .store
        .lock()
        .unwrap()
        .work_router_complete(&rig.b.witness, &rig.complete(&req, "succeeded"), &NOW)
        .unwrap();
    let plan: DispatchPlan = rig
        .b
        .store
        .lock()
        .unwrap()
        .work_router_begin_dispatch(
            WorkRole::Executor,
            &id,
            MsgKind::Report,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    let check = |rig: &Rig, p: &DispatchPlan| {
        rig.b.store.lock().unwrap().work_router_check_dispatch(
            WorkRole::Executor,
            &id,
            p,
            Some(0),
            &NOW,
        )
    };
    check(&rig, &plan).unwrap();
    // A different attempt number is not this attempt.
    let mut stale = plan.clone();
    stale.attempt += 1;
    assert!(matches!(check(&rig, &stale), Err(Error::Denied)));
    // Disclosure authority withdrawn by an independent peering writer.
    rig.b
        .store
        .lock()
        .unwrap()
        .peering_set_layer_grant(AuthorityLayer::AdapterGrants, "intent.request", false)
        .unwrap();
    assert!(matches!(check(&rig, &plan), Err(Error::Denied)));
    rig.b
        .store
        .lock()
        .unwrap()
        .peering_set_layer_grant(AuthorityLayer::AdapterGrants, "intent.request", true)
        .unwrap();
    check(&rig, &plan).unwrap();
    // Executor consumer authority revoked through the Authority writer.
    rig.b.authority.revoke_peer(rig.b.witness.hub).unwrap();
    assert!(check(&rig, &plan).is_err());
    // Origin link custody unaffected by test plumbing.
    let _ = &rig.link_a;
    let _ = &rig.face;
    rig.close().await;
}
