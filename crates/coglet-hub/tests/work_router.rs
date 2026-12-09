//! ADR-0051 WorkRouter custody over real iroh `coglet/peering/0`, real on-disk
//! Stores and real Authority enrollment/delegation. Synthetic data only.
use coglet_hub::{
    Error, Store,
    memory_boundary::Witness,
    peering::{
        AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, PeeringLimits, PeeringRouter,
        RouteAdmissionInput,
    },
    work_router::{Ingested, MsgKind, WitnessPin, WorkClock, WorkLink, WorkRole, drive},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    peering::{PEERING_ALPN, PeeringHandler, PeeringSession},
    signing,
};
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    net::SocketAddr,
    sync::{Arc, Mutex},
    time::Duration,
};

const CAPS: [&str; 3] = ["intent.request", "intent.cancel", "intent.report"];
#[path = "support/work_adapter_authority.rs"]
mod adapter_authority;
#[path = "support/work_adapter_custody_executor.rs"]
mod adapter_custody_executor;
#[cfg(unix)]
#[path = "support/work_adapter_slice.rs"]
mod adapter_slice;
#[path = "support/work_assign_atomic.rs"]
mod assign_atomic;
#[path = "support/work_complete_retry.rs"]
mod complete_retry;
#[cfg(unix)]
#[path = "support/work_installed_slice.rs"]
mod installed_slice;
#[path = "support/work_memory_executor.rs"]
mod memory_executor;
#[path = "support/work_receipt_durability.rs"]
mod receipt_durability;
#[path = "support/work_catalog.rs"]
mod work_catalog;

struct Node {
    _dir: tempfile::TempDir,
    path: std::path::PathBuf,
    store: Arc<Mutex<Store>>,
    authority: Authority,
    witness: Witness,
    registrar: Option<Witness>,
}
/// Authenticated runtime for `coglet`: enrolled hub, exact scope/grant, signed delegation.
fn node(coglet: &SecretKey) -> Node {
    node_catalog(coglet, false)
}
fn node_catalog(coglet: &SecretKey, catalog: bool) -> Node {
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
    let registrar_grant = Grant {
        method: "manage.write".into(),
        ..grant.clone()
    };
    let grants = if catalog {
        vec![grant.clone(), registrar_grant.clone()]
    } else {
        vec![grant.clone()]
    };
    authority.open_window(Duration::from_secs(60)).unwrap();
    let invite = authority
        .issue_invite(hub, Duration::from_secs(60), grants)
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    if catalog {
        authority
            .provision_scope(hub, &scope, &registrar_grant)
            .unwrap();
    }
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":if catalog {vec!["hub.inbox","manage.write"]}else{vec!["hub.inbox"]}});
    let sig = coglet.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":coglet.public().to_string(),"signature":hex::encode(sig.to_bytes())}),||Some(10)).unwrap();
    Node {
        _dir: dir,
        path,
        store: Arc::new(Mutex::new(store)),
        authority,
        registrar: catalog.then(|| Witness {
            hub,
            device,
            target: target.clone(),
            scope: scope.clone(),
            grant: registrar_grant,
            delegation_generation: 4,
        }),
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
fn at(us: u64) -> WorkClock {
    WorkClock {
        unix_s: Some(100),
        logical_us: Some(us),
    }
}

struct Env {
    a: Node, // origin router (Softmax) + Face runtime
    b: Node, // executor router + consumer runtime
    hub_a: String,
    hub_b: String,
    owner: String,
    face: String,
    exec: String,
    link_a: WorkLink,
    ep_a: Endpoint,
    ep_b: Endpoint,
    sess_a: PeeringSession,
    sess_b: PeeringSession,
    tasks: Vec<tokio::task::JoinHandle<()>>,
}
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
        // Forward caps run origin->executor (face -> exec); report the other way.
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

impl Env {
    async fn new() -> Self {
        Self::with_face_owner(false).await
    }
    async fn with_face_owner(face_is_owner: bool) -> Self {
        Self::with_catalog(face_is_owner, false).await
    }
    async fn with_catalog(face_is_owner: bool, catalog: bool) -> Self {
        let face_key = SecretKey::generate();
        let exec_key = SecretKey::generate();
        let (a, b) = if catalog {
            (node_catalog(&face_key, true), node_catalog(&exec_key, true))
        } else {
            (node(&face_key), node(&exec_key))
        };
        let mk = || async {
            Endpoint::builder(presets::Minimal)
                .alpns(vec![PEERING_ALPN.to_vec()])
                .bind_addr(SocketAddr::from(([127, 0, 0, 1], 0)))
                .unwrap()
                .bind()
                .await
                .unwrap()
        };
        let (ep_a, ep_b) = (mk().await, mk().await);
        let (hub_a, hub_b) = (format!("hub:{}", ep_a.id()), format!("hub:{}", ep_b.id()));
        let household = "7".repeat(32);
        let face = a.witness.target.clone();
        let exec = b.witness.target.clone();
        let owner = if face_is_owner {
            face.clone()
        } else {
            format!("coglet:{}", "0b".repeat(32))
        };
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
                private: None,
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
        let b_listen = ep_b.clone();
        let accepted = tokio::spawn(async move { b_listen.accept().await.unwrap().await.unwrap() });
        let addr_b = EndpointAddr::new(ep_b.id())
            .with_ip_addr(ep_b.bound_sockets().into_iter().next().unwrap());
        let conn_a = ep_a.connect(addr_b, PEERING_ALPN).await.unwrap();
        let conn_b = accepted.await.unwrap();
        let sess_a = PeeringSession::new(conn_a, ep_a.id()).unwrap();
        let sess_b = PeeringSession::new(conn_b, ep_b.id()).unwrap();
        let tasks = vec![
            tokio::spawn({
                let s = sess_a.clone();
                async move {
                    let _ = s.serve(ra as Arc<dyn PeeringHandler>).await;
                }
            }),
            tokio::spawn({
                let s = sess_b.clone();
                async move {
                    let _ = s.serve(rb as Arc<dyn PeeringHandler>).await;
                }
            }),
        ];
        for (sess, s, r, c) in [
            (&sess_a, &hub_a, &hub_b, "81"),
            (&sess_b, &hub_b, &hub_a, "82"),
        ] {
            let reply = sess
                .enroll(json!({"method":"peer.enroll","correlation_id":c.repeat(16),"household":household,
                    "sender":s,"receiver":r,"attending":hub_a,"offer":{"versions":["0.1"]}}))
                .await
                .unwrap();
            assert_eq!(reply["method"], "peer.enrolled");
        }
        Self {
            a,
            b,
            hub_a,
            hub_b,
            owner,
            face,
            exec,
            link_a,
            ep_a,
            ep_b,
            sess_a,
            sess_b,
            tasks,
        }
    }
    fn ctx(&self) -> drive::DriveContext {
        drive::DriveContext {
            authority_current: Arc::new(|| true),
            clock: Arc::new(|| NOW),
            receiver_clock_offset: Some(0),
        }
    }
    fn request(&self, id: &str, deadline: u64) -> Value {
        json!({"request":id.repeat(16),"owner":self.owner,"executor":self.exec,
               "turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":deadline,
               "kind":"ask","text":"what is on my calendar"})
    }
    fn complete(&self, req: &Value, status: &str) -> Value {
        let mut r = json!({"request":req["request"],"owner":req["owner"],"executor":req["executor"],
              "turn":req["turn"],"call":req["call"],"epoch":req["epoch"],"deadline":req["deadline"],
              "status":status,"summary":"done"});
        if status == "failed" {
            r["error"] = json!({"code":"unavailable","message":"x","retryable":false});
        }
        r
    }
    async fn a_dispatch(&self, req: &str, kind: MsgKind) -> Result<Option<String>, Error> {
        drive::dispatch(
            &self.a.store,
            &self.sess_a,
            &self.ctx(),
            WorkRole::Origin,
            req,
            kind,
        )
        .await
    }
    async fn b_dispatch(&self, req: &str, kind: MsgKind) -> Result<Option<String>, Error> {
        drive::dispatch(
            &self.b.store,
            &self.sess_b,
            &self.ctx(),
            WorkRole::Executor,
            req,
            kind,
        )
        .await
    }
    fn a(&self) -> std::sync::MutexGuard<'_, Store> {
        self.a.store.lock().unwrap()
    }
    fn b(&self) -> std::sync::MutexGuard<'_, Store> {
        self.b.store.lock().unwrap()
    }
    async fn close(self) {
        for t in &self.tasks {
            t.abort();
        }
        self.ep_a.close().await;
        self.ep_b.close().await;
    }
}

/// Run one request through admission, dispatch, B claim, assign. Returns the request.
async fn to_assigned(env: &Env, id: &str, deadline: u64) -> Value {
    let req = env.request(id, deadline);
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    assert_eq!(
        env.a_dispatch(req["request"].as_str().unwrap(), MsgKind::Request)
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(req["request"].as_str().unwrap().into())
    );
    assert_eq!(
        env.b()
            .work_router_assign(req["request"].as_str().unwrap(), true, &NOW)
            .unwrap(),
        req
    );
    req
}

#[tokio::test]
async fn work_router_end_to_end_real_iroh_admit_dispatch_assign_complete_return() {
    let env = Env::new().await;
    let req = env.request("11", 1_000_000);
    let id = req["request"].as_str().unwrap().to_owned();

    // Admission: exact owner/executor, pinned Witness, original-ID dedup.
    let r1 = env
        .a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    assert_eq!(r1.state, "admitted");
    assert_eq!(
        env.a()
            .work_router_admit_request(&env.a.witness, &req, &NOW)
            .unwrap(),
        r1
    );
    let mut changed = req.clone();
    changed["text"] = json!("different text");
    assert!(matches!(
        env.a()
            .work_router_admit_request(&env.a.witness, &changed, &NOW),
        Err(Error::Conflict(_))
    ));
    let mut foreign = env.request("44", 1_000_000);
    foreign["executor"] = json!(format!("coglet:{}", "ee".repeat(32)));
    assert!(matches!(
        env.a()
            .work_router_admit_request(&env.a.witness, &foreign, &NOW),
        Err(Error::Denied)
    ));
    let mut wrong_owner = env.request("45", 1_000_000);
    wrong_owner["owner"] = json!(format!("coglet:{}", "ee".repeat(32)));
    assert!(
        env.a()
            .work_router_admit_request(&env.a.witness, &wrong_owner, &NOW)
            .is_err()
    );
    // A different authenticated source (not the pinned Witness) is refused.
    let stranger = node(&SecretKey::generate());
    assert!(matches!(
        env.a()
            .work_router_admit_request(&stranger.witness, &req, &NOW),
        Err(Error::Denied)
    ));

    // Terminal-before-report: nothing to report or return yet.
    assert!(
        env.b()
            .work_router_begin_dispatch(
                WorkRole::Executor,
                &id,
                MsgKind::Report,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    assert!(matches!(
        env.a()
            .work_router_take_report(&env.a.witness, &id, true, &NOW),
        Err(Error::Unavailable)
    ));

    // Dispatch over real iroh; remote durable admission is not completion.
    assert_eq!(
        env.a_dispatch(&id, MsgKind::Request)
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.a()
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(env.a_dispatch(&id, MsgKind::Request).await.unwrap(), None);
    assert_eq!(env.b().peering_inbox_len().unwrap(), 1);

    // Executor entry: staged inert, then claimed only after authorized dequeue.
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(id.clone())
    );
    assert_eq!(env.b().peering_inbox_len().unwrap(), 0);
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, &id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    assert_eq!(env.b().work_router_assign(&id, true, &NOW).unwrap(), req);
    assert_eq!(env.b().work_router_assign(&id, true, &NOW).unwrap(), req); // idempotent

    // Complete must come from the authenticated pinned consumer; claims prove nothing.
    let done = env.complete(&req, "succeeded");
    assert!(matches!(
        env.b().work_router_complete(&env.a.witness, &done, &NOW),
        Err(Error::Denied)
    ));
    assert!(matches!(
        env.b().work_router_complete(&stranger.witness, &done, &NOW),
        Err(Error::Denied)
    ));
    let mut forged = done.clone();
    forged["turn"] = json!("99".repeat(16));
    assert!(matches!(
        env.b().work_router_complete(&env.b.witness, &forged, &NOW),
        Err(Error::Denied)
    ));
    assert_eq!(
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&req, "working"), &NOW)
            .unwrap(),
        "working"
    );
    assert!(
        env.b()
            .work_router_begin_dispatch(
                WorkRole::Executor,
                &id,
                MsgKind::Report,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    assert_eq!(
        env.b()
            .work_router_complete(&env.b.witness, &done, &NOW)
            .unwrap(),
        "terminal"
    );
    // Write-once terminal.
    assert!(
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&req, "failed"), &NOW)
            .is_err()
    );

    // Return: executor router -> origin router over the same enrolled session.
    assert_eq!(
        env.b_dispatch(&id, MsgKind::Report)
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, &id)
            .unwrap()
            .as_deref(),
        Some("returned")
    );
    assert_eq!(
        env.a().work_router_ingest_inbox(true).unwrap(),
        Ingested::Report {
            request: id.clone(),
            terminal: true
        }
    );
    let report = env
        .a()
        .work_router_take_report(&env.a.witness, &id, true, &NOW)
        .unwrap();
    assert_eq!(report, done);
    assert!(
        env.a()
            .work_router_take_report(&stranger.witness, &id, true, &NOW)
            .is_err()
    );
    assert_eq!(
        env.a()
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
            .as_deref(),
        Some("reported")
    );
    env.a().work_router_ack_report(&id).unwrap();
    assert_eq!(
        env.a()
            .work_router_take_report(&env.a.witness, &id, true, &NOW)
            .unwrap()["summary"],
        ""
    );

    // Current disclosure authority is re-checked on return (revocation after receipt).
    let req2 = to_assigned(&env, "12", 1_000_000).await;
    let id2 = req2["request"].as_str().unwrap().to_owned();
    env.b()
        .work_router_complete(&env.b.witness, &env.complete(&req2, "succeeded"), &NOW)
        .unwrap();
    env.b_dispatch(&id2, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    env.a()
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.report", false)
        .unwrap();
    assert!(matches!(
        env.a()
            .work_router_take_report(&env.a.witness, &id2, true, &NOW),
        Err(Error::Denied)
    ));
    env.a()
        .peering_set_layer_grant(AuthorityLayer::ReceivingPolicy, "intent.report", true)
        .unwrap();
    assert!(matches!(
        env.a()
            .work_router_take_report(&env.a.witness, &id2, false, &NOW),
        Err(Error::Denied)
    ));
    assert!(
        env.a()
            .work_router_take_report(&env.a.witness, &id2, true, &NOW)
            .is_ok()
    );

    // Audit is metadata-only: no request text/summary anywhere in audit rows.
    for store in [&env.a, &env.b] {
        let audit = serde_json::to_string(&store.store.lock().unwrap().audit().unwrap()).unwrap();
        assert!(audit.contains("work_router."));
        assert!(!audit.contains("calendar") && !audit.contains("\"done\""));
    }
    env.close().await;
}

#[tokio::test]
async fn work_router_unknown_receipt_and_restart_recovery_resends_identical_bytes() {
    let env = Env::new().await;
    let req = env.request("21", 1_000_000);
    let id = req["request"].as_str().unwrap().to_owned();
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    let plan1 = env
        .a()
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
    // A live attempt cannot be raced by a second dispatcher.
    assert!(
        env.a()
            .work_router_begin_dispatch(
                WorkRole::Origin,
                &id,
                MsgKind::Request,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    // The send reaches B but the reply is lost ("process crash"): unknown receipt.
    let delivered = env.sess_a.route(plan1.route.clone()).await.unwrap();
    assert_eq!(delivered["method"], "peer.accepted");

    // Restart A from disk: independent Store connection, same sqlite file.
    let reopened = Store::open(&env.a.path).unwrap();
    *env.a.store.lock().unwrap() = reopened;
    let pending = env.a().work_router_recover().unwrap();
    assert_eq!(pending.len(), 1);
    assert_eq!(
        (pending[0].kind.as_str(), pending[0].state.as_str()),
        ("request", "unknown")
    );
    let plan2 = env
        .a()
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
    assert_eq!(plan2.attempt, 2);
    assert_eq!(
        plan2.route, plan1.route,
        "recovery must not remap deadline or ID"
    );
    assert_eq!(
        env.sess_a.route(plan2.route.clone()).await.unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        env.a()
            .work_router_record_dispatch(WorkRole::Origin, &plan2, Some(&delivered))
            .unwrap(),
        "accepted"
    );
    assert!(
        env.a()
            .work_router_record_dispatch(WorkRole::Origin, &plan2, Some(&delivered))
            .is_err()
    );
    // Original-ID dedup at the receiver: exactly ONE inbox admission.
    assert_eq!(env.b().peering_inbox_len().unwrap(), 1);
    assert_eq!(env.b().peering_receipt_count().unwrap(), 1);

    // Transport failure with no reply is recorded as unknown, never as success/failure.
    let req2 = env.request("22", 1_000_000);
    let id2 = req2["request"].as_str().unwrap().to_owned();
    env.a()
        .work_router_admit_request(&env.a.witness, &req2, &NOW)
        .unwrap();
    let plan = env
        .a()
        .work_router_begin_dispatch(
            WorkRole::Origin,
            &id2,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    assert_eq!(
        env.a()
            .work_router_record_dispatch(WorkRole::Origin, &plan, None)
            .unwrap(),
        "unknown"
    );
    assert_eq!(
        env.a()
            .work_router_state(WorkRole::Origin, &id2)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );

    // B crash between authorized dequeue and apply: staged row repaired by recover().
    assert_eq!(env.b().peering_inbox_len().unwrap(), 1);
    let dequeue_only = {
        let db = rusqlite::Connection::open(&env.b.path).unwrap();
        // Simulate: staged inert copy exists, peering inbox row consumed, apply never ran.
        let (iid, payload): (i64, String) = db
            .query_row("SELECT id,payload_json FROM peering_inbox", [], |r| {
                Ok((r.get(0)?, r.get(1)?))
            })
            .unwrap();
        (iid, payload)
    };
    assert!(dequeue_only.0 > 0);
    // Do the real thing: ingest while making `apply` impossible is not injectable, so
    // verify the inert stage + peering dequeue + recover sequence directly via SQL.
    {
        let db = rusqlite::Connection::open(&env.b.path).unwrap();
        let (sender, origin, target, actor, cap, household, receiver): (String,String,String,String,String,String,String) = db
            .query_row("SELECT sender,origin,target,actor,capability,household,receiver FROM peering_inbox", [], |r| Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?,r.get(5)?,r.get(6)?)))
            .unwrap();
        let staged = json!({"sender":sender,"origin":origin,"target":target,"actor":actor,"ticket":null,
            "capability":cap,"household":household,"receiver":receiver,
            "payload": serde_json::from_str::<Value>(&dequeue_only.1).unwrap()});
        db.execute(
            "INSERT INTO work_router_staged VALUES(?1,?2)",
            rusqlite::params![dequeue_only.0, staged.to_string()],
        )
        .unwrap();
    }
    // Inbox row still present => staged item is INERT: recover must not apply it.
    env.b().work_router_recover().unwrap();
    assert_eq!(
        env.b().work_router_state(WorkRole::Executor, &id).unwrap(),
        None
    );
    // Authorized dequeue (peering API) consumed the row, then "crash": recover applies.
    assert!(env.b().peering_dequeue_authorized(true).unwrap().is_some());
    env.b().work_router_recover().unwrap();
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, &id)
            .unwrap()
            .as_deref(),
        Some("claimed")
    );
    env.close().await;
}

#[tokio::test]
async fn work_router_cancel_deadline_and_cancel_report_fences() {
    let env = Env::new().await;
    // Cancel before any attempt: local terminal, effect none, nothing ever sent.
    let r1 = env.request("31", 1_000_000);
    let id1 = r1["request"].as_str().unwrap().to_owned();
    env.a()
        .work_router_admit_request(&env.a.witness, &r1, &NOW)
        .unwrap();
    let cancel1 = json!({"request":r1["request"],"owner":r1["owner"],"executor":r1["executor"],"turn":r1["turn"],"call":r1["call"],"epoch":r1["epoch"],"deadline":r1["deadline"]});
    let mut bad = cancel1.clone();
    bad["call"] = json!("77".repeat(16));
    assert!(
        env.a()
            .work_router_cancel(&env.a.witness, &bad, &NOW)
            .is_err()
    );
    assert_eq!(
        env.a()
            .work_router_cancel(&env.a.witness, &cancel1, &NOW)
            .unwrap(),
        "terminal"
    );
    assert!(
        env.a()
            .work_router_begin_dispatch(
                WorkRole::Origin,
                &id1,
                MsgKind::Request,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    let rep = env
        .a()
        .work_router_take_report(&env.a.witness, &id1, true, &NOW)
        .unwrap();
    assert_eq!(rep["status"], "cancelled");
    assert!(rep["error"].get("details").is_none());

    // Deadline: past-deadline dispatch refused; expiry has effect unknown only if attempted.
    let r2 = env.request("32", 500);
    env.a()
        .work_router_admit_request(&env.a.witness, &r2, &NOW)
        .unwrap();
    let id2 = r2["request"].as_str().unwrap().to_owned();
    assert!(matches!(
        env.a().work_router_begin_dispatch(
            WorkRole::Origin,
            &id2,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &at(500)
        ),
        Err(Error::DeadlineExceeded)
    ));
    let r3 = env.request("33", 600);
    env.a()
        .work_router_admit_request(&env.a.witness, &r3, &NOW)
        .unwrap();
    let id3 = r3["request"].as_str().unwrap().to_owned();
    env.a()
        .work_router_begin_dispatch(
            WorkRole::Origin,
            &id3,
            MsgKind::Request,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    assert!(env.a().work_router_expire(Some(499)).unwrap().is_empty());
    let mut expired = env.a().work_router_expire(Some(600)).unwrap();
    expired.sort();
    assert_eq!(expired, vec![id2.clone(), id3.clone()]);
    let rep2 = env
        .a()
        .work_router_take_report(&env.a.witness, &id2, true, &NOW)
        .unwrap();
    let rep3 = env
        .a()
        .work_router_take_report(&env.a.witness, &id3, true, &NOW)
        .unwrap();
    assert_eq!(
        (rep2["status"].as_str(), rep2["error"]["code"].as_str()),
        (Some("failed"), Some("deadline_exceeded"))
    );
    assert!(rep2["error"].get("details").is_none());
    assert_eq!(rep3["error"]["details"], json!({"effect":"unknown"}));
    assert_eq!(rep3["error"]["retryable"], false);
    // Late receipts cannot complete expired work again.
    assert!(env.a().work_router_expire(Some(700)).unwrap().is_empty());

    // Cancel after dispatch: fence retained, cancel travels over peering, executor
    // claimed-not-assigned work terminates cancelled and the report returns.
    let r4 = to_claimed(&env, "34").await;
    let id4 = r4["request"].as_str().unwrap().to_owned();
    let cancel4 = json!({"request":r4["request"],"owner":r4["owner"],"executor":r4["executor"],"turn":r4["turn"],"call":r4["call"],"epoch":r4["epoch"],"deadline":r4["deadline"]});
    assert_eq!(
        env.a()
            .work_router_cancel(&env.a.witness, &cancel4, &NOW)
            .unwrap(),
        "cancelling"
    );
    assert_eq!(
        env.a_dispatch(&id4, MsgKind::Cancel)
            .await
            .unwrap()
            .as_deref(),
        Some("accepted")
    );
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Cancel(id4.clone())
    );
    assert!(
        env.b().work_router_assign(&id4, true, &NOW).is_err(),
        "cancelled work never enters the executor"
    );
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, &id4)
            .unwrap()
            .as_deref(),
        Some("terminal")
    );
    env.b_dispatch(&id4, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    assert_eq!(
        env.a()
            .work_router_take_report(&env.a.witness, &id4, true, &NOW)
            .unwrap()["status"],
        "cancelled"
    );

    // Cancel after assignment cannot undo the effect, but nothing stale is disclosed.
    let r5 = to_assigned(&env, "35", 1_000_000).await;
    let id5 = r5["request"].as_str().unwrap().to_owned();
    let cancel5 = json!({"request":r5["request"],"owner":r5["owner"],"executor":r5["executor"],"turn":r5["turn"],"call":r5["call"],"epoch":r5["epoch"],"deadline":r5["deadline"]});
    env.a()
        .work_router_cancel(&env.a.witness, &cancel5, &NOW)
        .unwrap();
    env.a_dispatch(&id5, MsgKind::Cancel).await.unwrap();
    env.b().work_router_ingest_inbox(true).unwrap();
    assert!(
        env.b()
            .work_router_cancel_flag(WorkRole::Executor, &id5)
            .unwrap()
    );
    env.b()
        .work_router_complete(&env.b.witness, &env.complete(&r5, "succeeded"), &NOW)
        .unwrap();
    env.b_dispatch(&id5, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    let rep5 = env
        .a()
        .work_router_take_report(&env.a.witness, &id5, true, &NOW)
        .unwrap();
    assert_eq!(rep5["status"], "cancelled");
    assert_eq!(rep5["summary"], "");

    // Executor-side deadline fence with effect unknown, reported back truthfully.
    let r6 = to_assigned(&env, "36", 700).await;
    let id6 = r6["request"].as_str().unwrap().to_owned();
    assert!(matches!(
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&r6, "succeeded"), &at(700)),
        Err(Error::DeadlineExceeded)
    ));
    assert_eq!(
        env.b().work_router_expire(Some(700)).unwrap(),
        vec![id6.clone()]
    );
    env.b_dispatch(&id6, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    let rep6 = env
        .a()
        .work_router_take_report(&env.a.witness, &id6, true, &NOW)
        .unwrap();
    assert_eq!(rep6["error"]["details"], json!({"effect":"unknown"}));
    // A genuine remote terminal is immutable; a later origin cancellation
    // fences Face disclosure and still propagates over the encrypted link.
    let r7 = to_assigned(&env, "37", 1_000_000).await;
    let id7 = r7["request"].as_str().unwrap();
    let report = env.complete(&r7, "succeeded");
    env.b()
        .work_router_complete(&env.b.witness, &report, &NOW)
        .unwrap();
    env.b_dispatch(id7, MsgKind::Report).await.unwrap();
    env.a().work_router_ingest_inbox(true).unwrap();
    let retained = || {
        rusqlite::Connection::open(&env.a.path).unwrap().query_row(
            "SELECT terminal,terminal_digest FROM work_router_items WHERE role='origin' AND request=?1",
            [id7], |r| Ok((r.get::<_,String>(0)?, r.get::<_,String>(1)?))).unwrap()
    };
    let before = retained();
    let mut cancel = report.clone();
    cancel.as_object_mut().unwrap().retain(|k, _| {
        [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ]
        .contains(&k.as_str())
    });
    env.a()
        .work_router_cancel(&env.a.witness, &cancel, &NOW)
        .unwrap();
    assert_eq!(retained(), before);
    assert!(
        env.a()
            .work_router_cancel_flag(WorkRole::Origin, id7)
            .unwrap()
    );
    env.a_dispatch(id7, MsgKind::Cancel).await.unwrap();
    env.b().work_router_ingest_inbox(true).unwrap();
    assert!(
        env.b()
            .work_router_cancel_flag(WorkRole::Executor, id7)
            .unwrap()
    );
    let disclosed = env
        .a()
        .work_router_take_report(&env.a.witness, id7, true, &NOW)
        .unwrap();
    assert_eq!(disclosed["status"], "cancelled");
    assert_eq!(disclosed["summary"], "");
    for k in [
        "request", "owner", "executor", "turn", "call", "epoch", "deadline",
    ] {
        assert_eq!(disclosed[k], r7[k]);
    }
    let mut reopened = Store::open(&env.a.path).unwrap();
    assert_eq!(
        reopened
            .work_router_take_report(&env.a.witness, id7, true, &NOW)
            .unwrap(),
        disclosed
    );
    assert_eq!(retained(), before);
    let r8 = to_assigned(&env, "38", 1_000_000).await;
    let id8 = r8["request"].as_str().unwrap();
    env.b()
        .work_router_complete(&env.b.witness, &env.complete(&r8, "succeeded"), &NOW)
        .unwrap();
    let plan = env
        .b()
        .work_router_begin_dispatch(
            WorkRole::Executor,
            id8,
            MsgKind::Report,
            true,
            Some(0),
            true,
            &NOW,
        )
        .unwrap()
        .unwrap();
    let mut cancel = env.complete(&r8, "succeeded");
    cancel.as_object_mut().unwrap().retain(|k, _| {
        [
            "request", "owner", "executor", "turn", "call", "epoch", "deadline",
        ]
        .contains(&k.as_str())
    });
    env.a()
        .work_router_cancel(&env.a.witness, &cancel, &NOW)
        .unwrap();
    env.a_dispatch(id8, MsgKind::Cancel).await.unwrap();
    env.b().work_router_ingest_inbox(true).unwrap();
    assert!(
        env.b()
            .work_router_check_dispatch(WorkRole::Executor, id8, &plan, Some(0), &NOW)
            .is_err()
    );
    env.b()
        .work_router_record_dispatch(WorkRole::Executor, &plan, None)
        .unwrap();
    assert!(
        env.b()
            .work_router_begin_dispatch(
                WorkRole::Executor,
                id8,
                MsgKind::Report,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    assert!(
        !env.b()
            .work_router_recover()
            .unwrap()
            .iter()
            .any(|p| p.request == id8 && p.kind == "report")
    );
    env.close().await;
}

async fn to_claimed(env: &Env, id: &str) -> Value {
    let req = env.request(id, 1_000_000);
    let rid = req["request"].as_str().unwrap();
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    env.a_dispatch(rid, MsgKind::Request).await.unwrap();
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Request(rid.into())
    );
    req
}

#[tokio::test]
async fn work_router_current_authority_kill_revocation_and_pin_rotation_fail_closed() {
    let env = Env::new().await;
    let req = to_claimed(&env, "41").await;
    let id = req["request"].as_str().unwrap().to_owned();
    // Executor entry denied when peering disclosure authority is not current.
    assert!(matches!(
        env.b().work_router_assign(&id, false, &NOW),
        Err(Error::Denied)
    ));
    env.b()
        .peering_set_layer_grant(AuthorityLayer::AdapterGrants, "intent.request", false)
        .unwrap();
    assert!(matches!(
        env.b().work_router_assign(&id, true, &NOW),
        Err(Error::Denied)
    ));
    env.b()
        .peering_set_layer_grant(AuthorityLayer::AdapterGrants, "intent.request", true)
        .unwrap();
    // Consumer authority revoked => no entry, no completion.
    env.b.authority.revoke_peer(env.b.witness.hub).unwrap();
    assert!(env.b().work_router_assign(&id, true, &NOW).is_err());
    assert!(
        env.b()
            .work_router_complete(&env.b.witness, &env.complete(&req, "succeeded"), &NOW)
            .is_err()
    );
    assert!(
        env.b()
            .work_router_state(WorkRole::Executor, &id)
            .unwrap()
            .as_deref()
            == Some("claimed")
    );

    // Origin: revoked Face authority blocks admission, dispatch and disclosure.
    let r2 = env.request("42", 1_000_000);
    let id2 = r2["request"].as_str().unwrap().to_owned();
    env.a()
        .work_router_admit_request(&env.a.witness, &r2, &NOW)
        .unwrap();
    env.a.authority.revoke_peer(env.a.witness.hub).unwrap();
    assert!(
        env.a()
            .work_router_begin_dispatch(
                WorkRole::Origin,
                &id2,
                MsgKind::Request,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    assert!(
        env.a()
            .work_router_admit_request(&env.a.witness, &env.request("43", 1_000_000), &NOW)
            .is_err()
    );
    // Admitted work survives revocation as custody but cannot be disclosed or sent.
    assert!(
        env.a()
            .work_router_take_report(&env.a.witness, &id2, true, &NOW)
            .is_err()
    );

    // Local kill latch fences peering preparation; link revocation fences everything.
    env.a().work_router_revoke_link(&env.link_a).unwrap();
    assert!(
        env.a()
            .work_router_begin_dispatch(
                WorkRole::Origin,
                &id2,
                MsgKind::Request,
                true,
                Some(0),
                true,
                &NOW
            )
            .is_err()
    );
    env.b().peering_latch_local_kill().unwrap();
    assert!(env.b().work_router_assign(&id, true, &NOW).is_err());
    assert!(env.b().work_router_ingest_inbox(true).is_ok());
    env.close().await;
}

#[tokio::test]
async fn work_router_link_custody_is_immutable_and_clock_rollback_refuses() {
    let env = Env::new().await;
    for field in ["actor", "clock", "private", "witness"] {
        let mut changed = env.link_a.clone();
        match field {
            "actor" => changed.send_actor = actor("cc"),
            "clock" => changed.clock_offset = 1,
            "private" => {
                changed.private = Some(coglet_hub::work_router::PrivateBinding {
                    source: "private-source".into(),
                    epoch: 1,
                })
            }
            "witness" => changed.witness.generation += 1,
            _ => unreachable!(),
        }
        assert!(
            matches!(env.a().work_router_pin_link(&changed), Err(Error::Denied)),
            "{field}"
        );
    }
    // An identical admin re-pin is allowed; nothing in pending custody rebinds.
    env.a().work_router_pin_link(&env.link_a).unwrap();
    let req = env.request("61", 1_000_000);
    env.a()
        .work_router_admit_request(&env.a.witness, &req, &NOW)
        .unwrap();
    let mut rollback = NOW;
    rollback.unix_s = Some(NOW.unix_s.unwrap() - 1);
    assert!(
        env.a()
            .work_router_admit_request(&env.a.witness, &env.request("62", 1_000_000), &rollback)
            .is_err()
    );
    assert!(
        env.a()
            .work_router_admit_request(
                &env.a.witness,
                &env.request("63", 1_000_000),
                &WorkClock {
                    unix_s: None,
                    logical_us: NOW.logical_us
                }
            )
            .is_err()
    );
    env.close().await;
}

#[tokio::test]
async fn work_router_refuses_unpinned_inbound_and_consumes_poison_without_blocking() {
    let env = Env::new().await;
    // A peering-valid request whose owner is not the pinned owner: peering admits
    // the shape, but WorkRouter's exact pin refuses it and consumes the head.
    let mut req = env.request("51", 1_000_000);
    req["owner"] = json!(format!("coglet:{}", "ee".repeat(32)));
    let route = json!({"method":"peer.route","correlation_id":req["request"],"household":"7".repeat(32),
        "sender":env.hub_a,"receiver":env.hub_b,"origin":env.face,"target":env.exec,"actor":actor("a1"),
        "capability":"intent.request","deadline":1_000_000,"payload":req});
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: env.hub_a.clone(),
        local_router_hub: env.hub_b.clone(),
        authority_current: true,
        receiver_logical_now: Some(100),
        limits: PeeringLimits::default(),
    };
    assert_eq!(
        env.b().peering_admit_route(&input, &route).unwrap()["method"],
        "peer.accepted"
    );
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Rejected
    );
    assert_eq!(env.b().peering_inbox_len().unwrap(), 0);
    assert_eq!(
        env.b()
            .work_router_state(WorkRole::Executor, req["request"].as_str().unwrap())
            .unwrap(),
        None
    );
    // Empty inbox / non-intent head: nothing consumed.
    assert_eq!(
        env.b().work_router_ingest_inbox(true).unwrap(),
        Ingested::Nothing
    );
    env.close().await;
}
