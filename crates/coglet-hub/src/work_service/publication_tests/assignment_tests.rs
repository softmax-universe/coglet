//! Actual registered Adapter executor writer over AF_UNIX. The parent seed and
//! trusted-local peering admission are synthetic NONPRIVATE fixtures, not remote
//! enrollment/compiled consumer/provider qualification.
use super::*;
pub(super) mod late_cancel;
mod memory_invalidators;
use crate::peering::{
    AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, PeeringLimits, RouteAdmissionInput,
};

fn ready_executor() -> (tempfile::TempDir, Adapter, Link, Witness, Value) {
    ready_executor_with_text("synthetic question")
}

fn ready_executor_with_text(text: &str) -> (tempfile::TempDir, Adapter, Link, Witness, Value) {
    let root = tests::private_dir();
    let (mut cfg, mut request, witness) = seed(root.path());
    request["text"] = json!(text);
    cfg.role = WorkRole::Executor;
    let path = root.path().join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let mut link: WorkLink = serde_json::from_str(
        &db.query_row("SELECT body FROM work_router_links", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
    )
    .unwrap();
    link.role = WorkRole::Executor;
    link.origin = link.executor;
    link.executor = cfg.coglet.clone();
    request["executor"] = json!(cfg.coglet);
    // Allow genuine local admission, using the same original request and all
    // normal receiver checks. No raw executor item/terminal SQL fabrication.
    store
        .peering_pin_link(&PeerLinkPin {
            household: link.household.clone(),
            local_router: link.local_router.clone(),
            remote_router: link.remote_router.clone(),
            attending: link.local_router.clone(),
        })
        .unwrap();
    store
        .peering_pin_route(&PeerRoutePin {
            household: link.household.clone(),
            sender: link.remote_router.clone(),
            receiver: link.local_router.clone(),
            origin: link.origin.clone(),
            target: link.executor.clone(),
            capability: "intent.request".into(),
        })
        .unwrap();
    store
        .peering_pin_origin_binding(&OriginBinding {
            sender: link.remote_router.clone(),
            origin: link.origin.clone(),
            actor: link.recv_actor.clone(),
            ticket: None,
        })
        .unwrap();
    for layer in AuthorityLayer::ALL {
        store
            .peering_set_layer_grant(layer, "intent.request", true)
            .unwrap();
    }
    store.work_router_pin_link(&link).unwrap();
    let route = json!({"method":"peer.route","correlation_id":request["request"],"household":link.household,
        "sender":link.remote_router,"receiver":link.local_router,"origin":link.origin,"target":link.executor,
        "actor":link.recv_actor,"capability":"intent.request","deadline":5_000_000u64,"payload":request});
    let input = RouteAdmissionInput {
        mutual_enrollment: true,
        transport_peer_hub: link.remote_router.clone(),
        local_router_hub: link.local_router.clone(),
        authority_current: true,
        receiver_logical_now: Some(1_000_000),
        limits: PeeringLimits::default(),
    };
    assert_eq!(
        store.peering_admit_route(&input, &route).unwrap()["method"],
        "peer.accepted"
    );
    assert!(matches!(
        store.work_router_ingest_inbox(true).unwrap(),
        crate::work_router::Ingested::Request(_)
    ));
    drop(store);
    let listener = UnixListener::bind(&cfg.socket).unwrap();
    let peer = std::thread::spawn(move || {
        let (stream, _) = listener.accept().unwrap();
        let mut link = Link::new(stream).unwrap();
        let hello = link.recv(Duration::from_secs(5)).unwrap().unwrap();
        link.send(&json!({"type":"hello_reply","body":{"selection":{"version":"0.1"},"correlation_id":hello["body"]["correlation_id"]}})).unwrap();
        assert_eq!(
            link.recv(Duration::from_secs(5)).unwrap().unwrap()["type"],
            "capabilities"
        );
        assert_eq!(
            link.recv(Duration::from_secs(5)).unwrap().unwrap()["type"],
            "grants"
        );
        let health = link.recv(Duration::from_secs(5)).unwrap().unwrap();
        link.send(&json!({"type":"health","body":{"state":"ready","clock":1,"pending":0,"correlation_id":health["body"]["correlation_id"]}})).unwrap();
        link
    });
    let mut adapter = Adapter::open(root.path(), cfg).unwrap();
    let peer = peer.join().unwrap();
    adapter.last_health = Instant::now() + Duration::from_secs(60);
    (root, adapter, peer, witness, request)
}

fn complete(adapter: &mut Adapter, request: &Value) -> Value {
    let mut report = request.clone();
    report.as_object_mut().unwrap().remove("text");
    report.as_object_mut().unwrap().remove("kind");
    report["status"] = json!("succeeded");
    report["summary"] = json!("synthetic completion");
    let act = json!({"grant_epoch":adapter.epoch,"action":{"coglet":adapter.cfg.coglet,"id":"93".repeat(16),
        "capability":"intent.complete","args":report,"deadline":adapter.adapter_us().unwrap()+1_000_000,"correlation_id":request["request"]}});
    adapter.handle_act(&act).unwrap();
    act
}

#[test]
fn executor_full_send_and_terminal_completion_retain_actual_owner_and_accept() {
    let (root, mut adapter, mut peer, witness, request) = ready_executor();
    let path = root.path().join("kernel.db");
    assert!(adapter.deliver_one().unwrap());
    let frame = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(frame["body"]["kind"], "intent.assign");
    assert_eq!(frame["body"]["payload"], request);
    assert_eq!(frame["body"]["correlation_id"], request["request"]);
    assert_eq!(
        active(&path),
        1,
        "whole-frame assignment send is NOT retirement"
    );
    let extra = adapter.link.publications[0].clone();
    let _act = complete(&mut adapter, &request);
    let accept = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(accept["type"], "accept");
    assert_eq!(accept["body"]["accepted"], true);
    let db = rusqlite::Connection::open(&path).unwrap();
    let state: (String, Option<String>) = db
        .query_row(
            "SELECT state,body FROM work_router_items WHERE role='executor'",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .unwrap();
    assert_eq!(
        state,
        ("terminal".into(), None),
        "real completion scrubs assignment body"
    );
    adapter.deliver_outcomes().unwrap();
    let outcome = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(outcome["body"]["kind"], "action.outcome");
    assert_eq!(outcome["body"]["payload"]["id"], "93".repeat(16));
    assert_eq!(
        active(&path),
        1,
        "terminal completion is NOT transport retirement"
    );
    adapter.link.check_publications().unwrap();
    // Strict delivery must still refuse retransmitting a terminal assignment;
    // the separate post-send custody helper cannot be borrowed as send authority.
    let pin = AdapterEpoch {
        surface: adapter.cfg.surface.clone(),
        role: WorkRole::Executor,
        coglet: adapter.cfg.coglet.clone(),
        grant_epoch: adapter.epoch,
        expires_us: adapter.cfg.grant_expires_us,
        witness: WitnessPin::of(&witness),
    };
    assert!(
        adapter
            .store
            .work_adapter_poll_delivery(
                &pin,
                &witness,
                request["request"].as_str().unwrap(),
                request["request"].as_str().unwrap(),
                &request,
                || adapter.clocks.now(),
                || panic!("terminal assignment syscall")
            )
            .is_err()
    );
    let mut independent = Store::open(&path).unwrap();
    assert!(matches!(
        independent.peering_latch_local_kill(),
        Err(Error::Unavailable)
    ));
    let operator = Operator::new(root.path(), &witness);
    let revoke = operator.request(&witness);
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "queued");
    assert!(adapter.link.check_publications().is_err());
    drop(adapter);
    assert_eq!(
        active(&path),
        1,
        "extra real owner delays completion after fd close"
    );
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "queued");
    drop(extra);
    assert_eq!(active(&path), 0);
    let applied = operator.call(&revoke);
    assert_eq!(applied["receipt"]["state"], "applied");
    assert_eq!(operator.call(&revoke)["receipt"], applied["receipt"]);
}

#[test]
fn executor_original_revoke_after_entry_check_emits_no_assignment_byte() {
    use std::io::Read;
    let (root, mut adapter, peer, witness, _) = ready_executor();
    let path = root.path().join("kernel.db");
    let operator = Arc::new(Operator::new(root.path(), &witness));
    let revoke = operator.request(&witness);
    let op = operator.clone();
    let req = revoke.clone();
    let p = path.clone();
    adapter.link.before_report_write = Some(Box::new(move |offset| {
        assert_eq!(offset, 0);
        assert_eq!(active(&p), 1);
        assert_eq!(op.call(&req)["receipt"]["state"], "queued");
    }));
    assert!(matches!(adapter.deliver_one(), Err(Error::Unavailable)));
    peer.stream.set_nonblocking(false).unwrap();
    peer.stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    let mut bytes = vec![];
    (&peer.stream).read_to_end(&mut bytes).unwrap();
    assert!(
        bytes.is_empty(),
        "original revoke precedes every assignment byte"
    );
    assert_eq!(active(&path), 1);
    drop(adapter);
    assert_eq!(active(&path), 0);
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "applied");
}

#[test]
fn executor_partial_frame_real_wouldblock_wake_completes_original_assignment() {
    pending_assignment(false);
}

#[test]
fn executor_partial_frame_original_revoke_fences_real_wouldblock_wake() {
    pending_assignment(true);
}

fn pending_assignment(deny: bool) {
    use std::io::Read;
    // Maximum-sized admitted ORIGINAL request, not arbitrary socket padding
    // or a synthetic write result. Admission also retains the byte bound.
    let (root, mut adapter, peer, witness, request) = ready_executor_with_text(&"x".repeat(4096));
    let size: libc::c_int = 1024;
    assert_eq!(
        unsafe {
            libc::setsockopt(
                adapter.link.stream.as_raw_fd(),
                libc::SOL_SOCKET,
                libc::SO_SNDBUF,
                (&size as *const libc::c_int).cast(),
                std::mem::size_of_val(&size) as libc::socklen_t,
            )
        },
        0
    );
    let path = root.path().join("kernel.db");
    let operator = Arc::new(Operator::new(root.path(), &witness));
    let revoke = operator.request(&witness);
    let callback_operator = operator.clone();
    let callback_revoke = revoke.clone();
    let observed = Arc::new(std::sync::Mutex::new((0usize, 0usize, 0usize)));
    let callback_observed = observed.clone();
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
    let reader = std::thread::spawn(move || {
        resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        peer.stream.set_nonblocking(false).unwrap();
        peer.stream
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let mut bytes = vec![];
        (&peer.stream).read_to_end(&mut bytes).unwrap();
        bytes
    });
    let mut resume = Some(resume_tx);
    adapter.link.after_write = Some(Box::new(move |_, result| {
        let mut counts = callback_observed.lock().unwrap();
        match result {
            Ok(n) if counts.0 == 0 => counts.1 += n,
            Ok(n) => counts.2 += n,
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                counts.0 += 1;
                if let Some(resume) = resume.take() {
                    assert!(
                        counts.1 > 4,
                        "genuine assignment prefix and partial payload before Pending"
                    );
                    if deny {
                        assert_eq!(
                            callback_operator.call(&callback_revoke)["receipt"]["state"],
                            "queued"
                        );
                    }
                    resume.send(()).unwrap();
                }
            }
            _ => {}
        }
    }));
    let result = adapter.deliver_one();
    if deny {
        assert!(matches!(result, Err(Error::Unavailable)));
    } else {
        assert!(result.unwrap());
    }
    let counts = *observed.lock().unwrap();
    assert!(counts.0 > 0, "real kernel WouldBlock must execute");
    assert_eq!(
        active(&path),
        1,
        "partial/full transmission is not owner retirement"
    );
    if deny {
        assert_eq!(
            counts.2, 0,
            "no post-cut assignment bytes after readiness wake"
        );
    } else {
        assert!(
            counts.2 > 0,
            "same original frame resumes after real readiness"
        );
    }
    drop(adapter);
    let bytes = reader.join().unwrap();
    assert_eq!(bytes.len(), counts.1 + counts.2);
    let len = u32::from_be_bytes(bytes[..4].try_into().unwrap()) as usize;
    if deny {
        assert!(
            bytes.len() < len + 4,
            "denied partial frame cannot become a complete assignment"
        );
        assert_eq!(operator.call(&revoke)["receipt"]["state"], "applied");
    } else {
        assert_eq!(bytes.len(), len + 4);
        let frame = coglet_proto::wire::decode(&bytes[4..]).unwrap();
        assert_eq!(frame["body"]["kind"], "intent.assign");
        assert_eq!(frame["body"]["payload"], request);
        assert_eq!(frame["body"]["correlation_id"], request["request"]);
    }
    assert_eq!(active(&path), 0);
}
