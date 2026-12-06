//! Actual Adapter/Link Unix writer and durable owner, synthetic NONPRIVATE
//! custody and a test-driven loop. Not compiled consumer/provider qualification.
use super::*;
mod assignment_tests;
use coglet_proto::{
    authority::{Grant, Scope},
    signing,
};
use std::{
    os::unix::{fs::PermissionsExt, net::UnixListener},
    sync::mpsc,
};

fn seed(root: &Path) -> (Settings, Value, Witness) {
    let key = iroh::SecretKey::generate();
    let hub = iroh::SecretKey::generate().public();
    let device = iroh::SecretKey::generate().public();
    let target = format!("coglet:{}", key.public());
    let path = root.join("kernel.db");
    let mut store = Store::open(&path).unwrap();
    let authority = Authority::open(&path).unwrap();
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
    let token = authority
        .issue_invite(hub, Duration::from_secs(60), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&token)).unwrap();
    authority.provision_scope(hub, &scope, &grant).unwrap();
    let statement = json!({"purpose":"delegation","coglet":target,"hub":hub.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
    let signature = key.sign(&signing::preimage("delegation", &statement).unwrap());
    authority.accept_delegation(hub,device,&target,&json!({"statement":statement,"signer":key.public().to_string(),"signature":hex::encode(signature.to_bytes())}),||Some(10)).unwrap();
    let witness = Witness {
        hub,
        device,
        target: target.clone(),
        scope,
        grant,
        delegation_generation: 4,
    };
    let mut cfg = tests::settings();
    cfg.coglet = target.clone();
    cfg.runtime_uid = tests::uid();
    cfg.socket = root.join("s");
    let owner = format!("coglet:{}", "0b".repeat(32));
    store
        .work_router_pin_link(&WorkLink {
            role: WorkRole::Origin,
            household: "77".repeat(16),
            local_router: format!("hub:{hub}"),
            remote_router: format!("hub:{}", iroh::SecretKey::generate().public()),
            origin: target,
            owner: owner.clone(),
            executor: format!("coglet:{}", "bb".repeat(32)),
            send_actor: "a1".repeat(32),
            send_ticket: None,
            recv_actor: "b2".repeat(32),
            recv_ticket: None,
            private: None,
            clock_offset: 0,
            witness: WitnessPin::of(&witness),
        })
        .unwrap();
    let id = "55".repeat(16);
    let request = json!({"request":id,"owner":owner,"executor":format!("coglet:{}","bb".repeat(32)),"turn":"11".repeat(16),
        "call":id,"epoch":1,"deadline":5_000_000u64,"kind":"ask","text":"synthetic question"});
    (cfg, request, witness)
}
fn active(path: &Path) -> i64 {
    rusqlite::Connection::open(path)
        .unwrap()
        .query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get(0),
        )
        .unwrap()
}

#[test]
fn origin_report_full_send_retains_actual_unix_owner_until_close_and_last_drop() {
    let root = tests::private_dir();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (cfg, request, witness) = seed(root.path());
    let listener = UnixListener::bind(&cfg.socket).unwrap();
    let (received_tx, received_rx) = mpsc::sync_channel(1);
    let (finish_tx, finish_rx) = mpsc::sync_channel(1);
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
        loop {
            let event = link.recv(Duration::from_secs(5)).unwrap().unwrap();
            if event["type"] == "event" && event["body"]["kind"] == "intent.report" {
                received_tx.send(event).unwrap();
                break;
            }
        }
        finish_rx.recv_timeout(Duration::from_secs(5)).unwrap();
        // Sender shutdown/close is observed as EOF, not a fabricated application ACK.
        assert!(link.recv(Duration::from_secs(1)).is_err());
    });
    let mut adapter = Adapter::open(root.path(), cfg).unwrap();
    let id = request["request"].as_str().unwrap();
    let corr = "88".repeat(16);
    let act = json!({"grant_epoch":adapter.epoch,"action":{"coglet":adapter.cfg.coglet,"id":id,"capability":"intent.request",
        "args":request,"deadline":adapter.adapter_us().unwrap()+10_000_000,"correlation_id":corr}});
    adapter.handle_act(&act).unwrap();
    // Real durable local expiry, not SQL-seeded terminal text or a provider reply.
    adapter.store.work_router_expire(Some(5_000_000)).unwrap();
    assert!(adapter.deliver_one().unwrap());
    let frame = received_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(frame["body"]["correlation_id"], corr);
    assert_eq!(frame["body"]["payload"]["request"], id);
    let path = root.path().join("kernel.db");
    assert_eq!(
        active(&path),
        1,
        "whole-frame socket send is not retirement"
    );
    let publication = adapter.link.publications[0].clone();
    let mut independent = Store::open(&path).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    let link: WorkLink = serde_json::from_str(
        &db.query_row("SELECT body FROM work_router_links", [], |r| {
            r.get::<_, String>(0)
        })
        .unwrap(),
    )
    .unwrap();
    let audit_before: i64 = db
        .query_row("SELECT count(*) FROM audit", [], |r| r.get(0))
        .unwrap();
    assert!(matches!(
        independent.work_router_pin_link(&link),
        Err(Error::Unavailable)
    ));
    assert!(matches!(
        independent.work_router_revoke_link(&link),
        Err(Error::Unavailable)
    ));
    assert_eq!(
        db.query_row("SELECT active FROM work_router_links", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM audit", [], |r| r.get::<_, i64>(0))
            .unwrap(),
        audit_before
    );
    let new_pin = AdapterEpoch {
        surface: adapter.cfg.surface.clone(),
        role: WorkRole::Origin,
        coglet: adapter.cfg.coglet.clone(),
        grant_epoch: adapter.epoch + 1,
        expires_us: adapter.cfg.grant_expires_us,
        witness: WitnessPin::of(&witness),
    };
    assert!(matches!(
        independent.work_adapter_pin_epoch(&new_pin),
        Err(Error::Unavailable)
    ));
    let operator = Operator::new(root.path(), &witness);
    let request = operator.request(&witness);
    let queued = operator.call(&request);
    assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
    assert_eq!(queued["receipt"]["operation_id"], request["operation_id"]);
    assert!(adapter.link.check_publications().is_err());
    assert_eq!(active(&path), 1, "denial is not retirement");
    drop(adapter); // Actual Unix fd closes before its registered owner drops.
    finish_tx.send(()).unwrap();
    peer.join().unwrap();
    assert_eq!(
        active(&path),
        1,
        "extra real owner still delays retirement after close"
    );
    assert_eq!(operator.call(&request)["receipt"]["state"], "queued");
    drop(publication); // No async runtime: synchronous persistence, after actual EOF.
    assert_eq!(active(&path), 0);
    let applied = operator.call(&request);
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(applied["receipt"]["operation_id"], request["operation_id"]);
    assert_eq!(
        operator.call(&request)["receipt"],
        applied["receipt"],
        "same original operation retry"
    );
    independent.work_adapter_pin_epoch(&new_pin).unwrap();
    independent.work_router_revoke_link(&link).unwrap();
    independent.work_router_pin_link(&link).unwrap();
    let db = rusqlite::Connection::open(&path).unwrap();
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM proto_publication_drains WHERE completed=0",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        0
    );
}

/// The first check in Link::send_guarded has ALREADY succeeded when this
/// observation runs. Only the actual registered report's syscall guard can
/// reject the original operator operation staged in this gap.
#[test]
fn origin_report_original_revoke_after_entry_check_emits_no_first_byte() {
    use std::io::Read;
    let (root, mut adapter, peer, witness, _) = ready_origin();
    let path = root.path().join("kernel.db");
    let operator = Arc::new(Operator::new(root.path(), &witness));
    let revoke = operator.request(&witness);
    let (observed_tx, observed_rx) = mpsc::sync_channel(1);
    let callback_operator = operator.clone();
    let callback_revoke = revoke.clone();
    let callback_path = path.clone();
    adapter.link.before_report_write = Some(Box::new(move |offset| {
        assert_eq!(offset, 0, "no report byte may precede original revoke");
        assert_eq!(active(&callback_path), 1, "actual report owner registered");
        // Real OS-credential operator RPC; returning proves the writer is not
        // held across this observation. It stages denial, not fake grant state.
        let queued = callback_operator.call(&callback_revoke);
        assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
        assert_eq!(
            queued["receipt"]["operation_id"],
            callback_revoke["operation_id"]
        );
        observed_tx.send(()).unwrap();
    }));
    assert!(matches!(adapter.deliver_one(), Err(Error::Unavailable)));
    observed_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    // The helper consumed original admission metadata. A timeout/error is not
    // EOF: no report byte, including a partial prefix, may reach the actual fd.
    let mut wire = Vec::new();
    (&peer.stream).read_to_end(&mut wire).unwrap();
    assert!(
        wire.is_empty(),
        "no first report byte may escape original revoke"
    );
    assert_eq!(active(&path), 1, "shutdown/EOF is not owner retirement");
    assert_eq!(operator.call(&revoke)["receipt"]["state"], "queued");
    drop(adapter);
    assert_eq!(active(&path), 0);
    let applied = operator.call(&revoke);
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(applied["receipt"]["operation_id"], revoke["operation_id"]);
    assert_eq!(operator.call(&revoke)["receipt"], applied["receipt"]);
}

#[test]
fn origin_report_real_wouldblock_readiness_wake_keeps_current_authority() {
    pending_reports(false, false, false);
}

#[test]
fn origin_report_real_wouldblock_original_revoke_fences_readiness_wake() {
    pending_reports(true, false, false);
}

#[test]
fn origin_report_real_wouldblock_rechecks_original_link_without_drain() {
    pending_reports(false, true, false);
}

/// Fill only with legitimately admitted/expired original report frames, never
/// arbitrary socket padding or a fabricated WouldBlock. This proves a real
/// registered report wake, not necessarily a partial write within that report.
#[test]
fn origin_originally_cancelled_report_real_wouldblock_late_cancel_fences_wake() {
    pending_reports(false, false, true);
}

fn pending_reports(revoke_on_pending: bool, corrupt_link: bool, cancel_on_pending: bool) {
    use std::io::Read;
    const REQUESTS: usize = 32;
    let deny = revoke_on_pending || corrupt_link || cancel_on_pending;
    let root = tests::private_dir();
    std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    let (cfg, template, witness) = seed(root.path());
    let listener = UnixListener::bind(&cfg.socket).unwrap();
    let (paused_tx, paused_rx) = mpsc::sync_channel(1);
    let (resume_tx, resume_rx) = mpsc::sync_channel(1);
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
        let mut accepts = 0;
        while accepts < REQUESTS {
            let frame = link.recv(Duration::from_secs(10)).unwrap().unwrap();
            if frame["type"] == "accept" {
                accepts += 1;
            }
        }
        paused_tx.send(()).unwrap();
        resume_rx.recv_timeout(Duration::from_secs(10)).unwrap();
        link.stream.set_nonblocking(false).unwrap();
        link.stream
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        let mut wire = Vec::new();
        (&link.stream).read_to_end(&mut wire).unwrap();
        wire
    });
    let mut adapter = Adapter::open(root.path(), cfg).unwrap();
    for index in 0..REQUESTS {
        let id = format!("{:032x}", index + 1);
        let mut request = template.clone();
        request["request"] = json!(id);
        request["call"] = json!(id);
        adapter.handle_act(&json!({"grant_epoch":adapter.epoch,"action":{"coglet":adapter.cfg.coglet,"id":id,"capability":"intent.request",
            "args":request,"deadline":adapter.adapter_us().unwrap()+10_000_000,"correlation_id":id}})).unwrap();
    }
    paused_rx.recv_timeout(Duration::from_secs(5)).unwrap();
    if cancel_on_pending {
        for index in 0..REQUESTS {
            let id = format!("{:032x}", index + 1);
            let mut request = template.clone();
            request["request"] = json!(id);
            request["call"] = json!(id);
            assignment_tests::late_cancel::admit_cancelled_report(&mut adapter, &request);
        }
    } else {
        adapter.store.work_router_expire(Some(5_000_000)).unwrap();
    }
    let size: libc::c_int = 1024;
    // SAFETY: the actual live Unix fd and a correctly sized integer option.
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
    // (real WouldBlock observations, successful bytes before/after the cut).
    let observations = Arc::new(std::sync::Mutex::new((0usize, 0usize, 0usize)));
    let seen = observations.clone();
    let callback_operator = operator.clone();
    let callback_revoke = revoke.clone();
    let callback_path = path.clone();
    let mut resume = Some(resume_tx);
    let callback_clocks = adapter.clocks;
    let callback_template = template.clone();
    adapter.link.after_write = Some(Box::new(move |_offset, result| {
        let mut seen = seen.lock().unwrap();
        match result {
            Ok(n) if deny && seen.0 > 0 => seen.2 += n,
            Ok(n) => seen.1 += n,
            Err(error) if error.kind() == std::io::ErrorKind::WouldBlock => {
                seen.0 += 1;
                assert!(active(&callback_path) > 0, "actual report owner registered");
                if let Some(resume) = resume.take() {
                    if corrupt_link {
                        // Disposable raw corruption only: the audited setter
                        // correctly refuses while owned. No pending drain can
                        // mask omission of the actual delivery callback here.
                        let db = rusqlite::Connection::open(&callback_path).unwrap();
                        assert_eq!(
                            db.execute("UPDATE work_router_links SET active=0", [])
                                .unwrap(),
                            1
                        );
                        assert_eq!(
                            db.query_row(
                                "SELECT count(*) FROM proto_publication_drains",
                                [],
                                |r| r.get::<_, i64>(0)
                            )
                            .unwrap(),
                            0
                        );
                    }
                    if cancel_on_pending {
                        // Authentic original tuple cancellation, not raw SQL or a
                        // staged publication drain masking the callback predicate.
                        let mut store = Store::open(&callback_path).unwrap();
                        for index in 0..REQUESTS {
                            let id = format!("{:032x}", index + 1);
                            let mut cancel = callback_template.clone();
                            cancel.as_object_mut().unwrap().remove("text");
                            cancel.as_object_mut().unwrap().remove("kind");
                            cancel["request"] = json!(id);
                            cancel["call"] = json!(id);
                            store
                                .work_router_cancel(&witness, &cancel, &callback_clocks.now().work)
                                .unwrap();
                        }
                        let db = rusqlite::Connection::open(&callback_path).unwrap();
                        assert_eq!(
                            db.query_row(
                                "SELECT count(*) FROM proto_publication_drains",
                                [],
                                |r| r.get::<_, i64>(0)
                            )
                            .unwrap(),
                            0
                        );
                        assert_eq!(db.query_row("SELECT count(*) FROM work_router_items WHERE role='origin' AND cancel=1 AND json_extract(terminal,'$.status')='cancelled'", [], |r| r.get::<_, i64>(0)).unwrap(), REQUESTS as i64);
                    }
                    if revoke_on_pending {
                        let queued = callback_operator.call(&callback_revoke);
                        assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
                        assert_eq!(
                            queued["receipt"]["operation_id"],
                            callback_revoke["operation_id"]
                        );
                    }
                    // The real peer drains the fd; the production poll, not
                    // this observation, must observe readiness and reauthorize.
                    resume.send(()).unwrap();
                }
            }
            Err(_) => {}
        }
    }));
    let mut completed = 0;
    let result = loop {
        // Suppress unrelated heartbeat traffic for this entire bounded report
        // attempt, not just until 500ms of materialization/SQLite work elapses.
        // Instant::elapsed saturates at zero for this future test-only marker.
        // Authority/Work clocks and every actual report write stay production.
        adapter.last_health = Instant::now() + Duration::from_secs(60);
        match adapter.deliver_one() {
            Ok(true) => completed += 1,
            other => break other,
        }
    };
    let (pending, bytes, after_cut) = *observations.lock().unwrap();
    assert!(pending > 0, "must execute real WouldBlock/readiness path");
    assert_eq!(
        after_cut, 0,
        "no write may succeed after the original revoke"
    );
    if deny {
        assert!(matches!(result, Err(Error::Unavailable)));
        assert!(completed < REQUESTS);
        if revoke_on_pending {
            assert_eq!(operator.call(&revoke)["receipt"]["state"], "queued");
        }
    } else {
        assert!(matches!(result, Ok(false)));
        assert_eq!(completed, REQUESTS);
    }
    assert_eq!(active(&path), (completed + usize::from(deny)) as i64);
    drop(adapter);
    let wire = peer.join().unwrap();
    assert_eq!(
        wire.len(),
        bytes,
        "receiver bytes equal actual pre-cut writes"
    );
    assert_eq!(active(&path), 0);
    if revoke_on_pending {
        let applied = operator.call(&revoke);
        assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
        assert_eq!(applied["receipt"]["operation_id"], revoke["operation_id"]);
        assert_eq!(operator.call(&revoke)["receipt"], applied["receipt"]);
    } else if !deny {
        // Every received frame belongs to one of the original requests; prove
        // complete CBOR frames, original identity/correlation, and no duplicate.
        let mut remaining = wire.as_slice();
        let mut ids = std::collections::BTreeSet::new();
        while !remaining.is_empty() {
            assert!(remaining.len() >= 4);
            let len = u32::from_be_bytes(remaining[..4].try_into().unwrap()) as usize;
            remaining = &remaining[4..];
            assert!(remaining.len() >= len);
            let frame = coglet_proto::wire::decode(&remaining[..len]).unwrap();
            assert_eq!(frame["body"]["kind"], "intent.report");
            let id = frame["body"]["payload"]["request"].as_str().unwrap();
            assert_eq!(frame["body"]["correlation_id"], id);
            assert!(ids.insert(id.to_owned()));
            remaining = &remaining[len..];
        }
        assert_eq!(ids, (1..=REQUESTS).map(|n| format!("{n:032x}")).collect());
    }
}

/// Open and negotiate the actual authenticated Adapter, admit the original act,
/// then create its terminal via the public durable expiry path.
fn ready_origin() -> (tempfile::TempDir, Adapter, Link, Witness, String) {
    ready_origin_terminal(|adapter, _| {
        adapter.store.work_router_expire(Some(5_000_000)).unwrap();
    })
}

fn ready_origin_terminal(
    terminal: impl FnOnce(&mut Adapter, &Value),
) -> (tempfile::TempDir, Adapter, Link, Witness, String) {
    let root = tests::private_dir();
    let (cfg, request, witness) = seed(root.path());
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
    let mut peer = peer.join().unwrap();
    let corr = "88".repeat(16);
    let act = json!({"grant_epoch":adapter.epoch,"action":{"coglet":adapter.cfg.coglet,"id":request["request"],"capability":"intent.request",
        "args":request,"deadline":adapter.adapter_us().unwrap()+10_000_000,"correlation_id":corr}});
    adapter.handle_act(&act).unwrap();
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["type"],
        "accept"
    );
    terminal(&mut adapter, &request);
    // Test raw reads use a bounded blocking socket; the production writer stays
    // nonblocking. No reader exists before the observed actual WouldBlock.
    peer.stream.set_nonblocking(false).unwrap();
    peer.stream
        .set_read_timeout(Some(Duration::from_secs(5)))
        .unwrap();
    // Isolate the report writer from unrelated 500-ms heartbeats even on a
    // loaded CI host. Only the fixture's heartbeat timer is deferred; actual
    // adapter/runtime/authority clocks and report deadlines are unchanged.
    adapter.last_health = Instant::now() + Duration::from_secs(60);
    (root, adapter, peer, witness, corr)
}

#[test]
fn registered_origin_materialization_audit_failure_rolls_back_and_exact_original_retry_succeeds() {
    let (root, mut adapter, mut peer, _witness, corr) = ready_origin();
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    let snapshot = || {
        db.query_row(
            "SELECT state,terminal FROM work_router_items WHERE role='origin'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
        )
        .unwrap()
    };
    let original = snapshot();
    assert_eq!(original.0, "terminal");
    db.execute_batch("CREATE TRIGGER fail_report_audit BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work_router.report.disclose' BEGIN SELECT RAISE(ABORT,'injected report audit failure'); END;").unwrap();
    assert!(adapter.deliver_one().is_err());
    assert_eq!(
        snapshot(),
        original,
        "materialization and its audit roll back together"
    );
    assert_eq!(active(&root.path().join("kernel.db")), 0);
    assert!(
        peer.recv(Duration::from_millis(20)).unwrap().is_none(),
        "no report bytes on failed materialization"
    );
    db.execute_batch("DROP TRIGGER fail_report_audit").unwrap();
    assert!(adapter.deliver_one().unwrap());
    let frame = peer.recv(Duration::from_secs(5)).unwrap().unwrap();
    assert_eq!(frame["body"]["kind"], "intent.report");
    assert_eq!(frame["body"]["correlation_id"], corr);
    assert_eq!(
        frame["body"]["payload"],
        serde_json::from_str::<Value>(&original.1).unwrap()
    );
    assert_eq!(active(&root.path().join("kernel.db")), 1);
    drop(adapter);
    assert_eq!(active(&root.path().join("kernel.db")), 0);
}

#[test]
fn registered_origin_registration_storage_failure_has_no_unguarded_fallback() {
    use std::io::Read;
    let (root, mut adapter, mut peer, _witness, _) = ready_origin();
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    let terminal: String = db
        .query_row(
            "SELECT terminal FROM work_router_items WHERE role='origin'",
            [],
            |r| r.get(0),
        )
        .unwrap();
    db.execute_batch("CREATE TRIGGER fail_registration BEFORE INSERT ON proto_publications BEGIN SELECT RAISE(ABORT,'injected registration failure'); END;").unwrap();
    assert!(adapter.deliver_one().is_err());
    assert!(adapter.link.publications.is_empty());
    assert_eq!(active(&root.path().join("kernel.db")), 0);
    assert_eq!(
        db.query_row("SELECT count(*) FROM proto_publications", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        0
    );
    assert!(
        peer.recv(Duration::from_millis(20)).unwrap().is_none(),
        "no unregistered report fallback"
    );
    // Materialization preceded registration; retain the original terminal and
    // truthful at-most-once 'reported' state, NOT a fabricated unsent retry.
    assert_eq!(
        db.query_row(
            "SELECT state,terminal FROM work_router_items WHERE role='origin'",
            [],
            |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?))
        )
        .unwrap(),
        ("reported".into(), terminal)
    );
    drop(adapter); // Production consuming run also drops on this fatal error.
    assert_eq!(peer.stream.read(&mut [0; 1]).unwrap(), 0);
}

#[test]
fn registered_origin_idle_consuming_adapter_retires_after_original_configuration_denial() {
    use std::io::Read;
    let (root, mut adapter, mut peer, witness, _) = ready_origin();
    assert!(adapter.deliver_one().unwrap());
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["body"]["kind"],
        "intent.report"
    );
    let operator = Operator::new(root.path(), &witness);
    let request = operator.request(&witness);
    assert_eq!(operator.call(&request)["receipt"]["state"], "queued");
    // The REAL consuming run encounters its idle publication check before
    // heartbeat/outcomes/new writes. No caller manually retires the registration.
    assert!(matches!(
        adapter.run(&AtomicBool::new(false)),
        Err(Error::Unavailable)
    ));
    assert_eq!(
        peer.stream.read(&mut [0; 1]).unwrap(),
        0,
        "actual EOF after consuming run drops fd"
    );
    assert_eq!(active(&root.path().join("kernel.db")), 0);
    let applied = operator.call(&request);
    assert_eq!(applied["receipt"]["state"], "applied", "{applied}");
    assert_eq!(operator.call(&request)["receipt"], applied["receipt"]);
}

#[test]
fn registered_origin_actual_close_with_retirement_storage_failure_never_completes_revoke() {
    use std::io::Read;
    let (root, mut adapter, mut peer, witness, _) = ready_origin();
    assert!(adapter.deliver_one().unwrap());
    assert_eq!(
        peer.recv(Duration::from_secs(5)).unwrap().unwrap()["body"]["kind"],
        "intent.report"
    );
    let db = rusqlite::Connection::open(root.path().join("kernel.db")).unwrap();
    db.execute_batch("CREATE TRIGGER fail_retirement BEFORE UPDATE ON proto_publications WHEN NEW.active=0 BEGIN SELECT RAISE(ABORT,'injected retirement failure'); END;").unwrap();
    let operator = Operator::new(root.path(), &witness);
    let request = operator.request(&witness);
    assert_eq!(operator.call(&request)["receipt"]["state"], "queued");
    drop(adapter); // Actual Link shutdown/fd close; persistence deliberately fails.
    assert_eq!(peer.stream.read(&mut [0; 1]).unwrap(), 0);
    assert_eq!(
        active(&root.path().join("kernel.db")),
        1,
        "actual close is not a successful retirement write"
    );
    let queued = operator.call(&request);
    assert_eq!(queued["receipt"]["state"], "queued", "{queued}");
    assert_eq!(queued["receipt"]["operation_id"], request["operation_id"]);
    assert_eq!(
        db.query_row(
            "SELECT count(*) FROM proto_publication_drains WHERE completed=0",
            [],
            |r| r.get::<_, i64>(0)
        )
        .unwrap(),
        1
    );
    // No SQL repair/sweeper or invented transport acknowledgment: remains closed.
}

struct Operator {
    runtime: tokio::runtime::Runtime,
    root: std::path::PathBuf,
    _lock: crate::operator::socket::StateLock,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
}
impl Operator {
    fn new(root: &Path, witness: &Witness) -> Self {
        Self::with_policy(
            root,
            witness,
            json!({"uid":tests::uid(),"actor":format!("coglet:{}","11".repeat(32)),
            "operations":["grant.revoke"],"max_window_ms":0,"grants":[{"peer":witness.hub.to_string(),"method":"hub.inbox",
            "target":witness.target,"max_expires_unix_s":u64::MAX}]}),
        )
    }
    fn with_policy(root: &Path, witness: &Witness, policy: Value) -> Self {
        Self::with_clock(root, witness, policy, Arc::new(|| Some(1)))
    }
    fn with_clock(
        root: &Path,
        witness: &Witness,
        policy: Value,
        clock: Arc<dyn Fn() -> Option<u64> + Send + Sync>,
    ) -> Self {
        use crate::operator::{
            server,
            service::{Provisioning, Service},
            socket::{OperatorSocket, StateLock},
        };
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        let lock = StateLock::acquire(root).unwrap();
        let (stop, task) = runtime.block_on(async {
            let kernel = crate::Kernel::open(root, witness.hub, clock).unwrap();
            let policy: Provisioning = serde_json::from_value(policy).unwrap();
            let service = Arc::new(Service::new(kernel, tests::uid(), policy).unwrap());
            let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
            let (stop, rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(server::serve(socket, service, 8, async {
                let _ = rx.await;
            }));
            (stop, task)
        });
        Self {
            runtime,
            root: root.into(),
            _lock: lock,
            stop: Some(stop),
            task: Some(task),
        }
    }
    fn request(&self, witness: &Witness) -> Value {
        json!({"version":"local-1","operation_id":"99".repeat(16),"op":"grant.revoke","timeout_ms":1000,
            "params":{"peer":witness.hub.to_string(),"method":"hub.inbox","target":witness.target,"generation":6}})
    }
    fn call(&self, request: &Value) -> Value {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        self.runtime.block_on(async {
            let mut stream = tokio::net::UnixStream::connect(self.root.join("operator.sock"))
                .await
                .unwrap();
            let bytes = serde_json::to_vec(request).unwrap();
            stream.write_u32(bytes.len() as u32).await.unwrap();
            stream.write_all(&bytes).await.unwrap();
            let len = tokio::time::timeout(Duration::from_secs(5), stream.read_u32())
                .await
                .unwrap()
                .unwrap();
            let mut response = vec![0; len as usize];
            stream.read_exact(&mut response).await.unwrap();
            serde_json::from_slice(&response).unwrap()
        })
    }
}
impl Drop for Operator {
    fn drop(&mut self) {
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        if let Some(task) = self.task.take() {
            self.runtime.block_on(async {
                task.await.unwrap().unwrap();
            });
        }
    }
}
