//! Installed supervised WorkRouter adapter. Fake-runtime tests exercise the
//! service loop over a real Unix socket; the `#[ignore]` native test starts the
//! ACTUAL `coglet-hub` binary against an ACTUAL `cogletd` (synthetic WAT guest).
#![cfg(unix)]
#[path = "support/work_daemon_fixture.rs"]
#[allow(dead_code, unused_imports)]
mod fixture;
#[allow(dead_code)]
#[path = "support/work_adapter_probe.rs"]
mod probe;
use coglet_hub::{
    Error, Store,
    memory_boundary::Witness,
    work_router::{
        AdapterEpoch, AdapterNow, PrivateBinding, WitnessPin, WorkClock, WorkLink, WorkRole,
    },
    work_service::{Adapter, Link, Settings},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    signing,
};
use fixture::{EXEC, SURFACE};
use iroh::{EndpointId, SecretKey};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    os::unix::{fs::PermissionsExt, net::UnixListener},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, atomic::AtomicBool},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const ADAPTER0: u64 = 777_000;
const RUNTIME0: u64 = 1_000_000;

fn uid() -> u32 {
    unsafe { libc::geteuid() }
}
fn now_unix() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap()
        .as_secs()
}
fn private(dir: &Path) {
    std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700)).unwrap();
}

/// Origin Face runtime enrolled under `hub` with an exact pinned non-private link.
struct Seed {
    witness: Witness,
    owner: String,
}
fn seed(db: &Path, coglet: &SecretKey, hub: EndpointId) -> Seed {
    seed_with(db, coglet, hub, None)
}
fn seed_with(
    db: &Path,
    coglet: &SecretKey,
    hub: EndpointId,
    private: Option<PrivateBinding>,
) -> Seed {
    let mut store = Store::open(db).unwrap();
    let authority = Authority::open(db).unwrap();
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
    let witness = Witness {
        hub,
        device,
        target: target.clone(),
        scope,
        grant,
        delegation_generation: 4,
    };
    let owner = format!("coglet:{}", "0b".repeat(32));
    let other = || format!("hub:{}", SecretKey::generate().public());
    store
        .work_router_pin_link(&WorkLink {
            role: WorkRole::Origin,
            household: "7".repeat(32),
            local_router: other(),
            remote_router: other(),
            origin: target,
            owner: owner.clone(),
            executor: EXEC.into(),
            send_actor: "a1".repeat(32),
            send_ticket: None,
            recv_actor: "b2".repeat(32),
            recv_ticket: None,
            private,
            clock_offset: 0,
            witness: WitnessPin::of(&witness),
        })
        .unwrap();
    Seed { witness, owner }
}

fn settings(role: WorkRole, coglet: &str, socket: &Path) -> Settings {
    Settings {
        role,
        surface: SURFACE.into(),
        coglet: coglet.into(),
        socket: socket.into(),
        runtime_uid: uid(),
        adapter_clock_at_start_us: ADAPTER0,
        grant_expires_us: ADAPTER0 + 40_000_000,
        runtime_epoch_at_start_us: RUNTIME0,
        lifetime_s: 120,
    }
}
fn act(coglet: &str, id: &str, corr: &str, req: &Value, epoch: u64, outer: u64) -> Value {
    json!({"type":"act","body":{"grant_epoch":epoch,"action":{"coglet":coglet,"id":id,
        "capability":"intent.request","args":req,"deadline":outer,"correlation_id":corr}}})
}

/// Minimal fake runtime. Answers negotiation like cogletd; returns the Link.
fn fake_runtime(listener: UnixListener) -> (Link, Value) {
    let (s, _) = listener.accept().unwrap();
    let mut l = Link::new(s).unwrap();
    let t = Duration::from_secs(5);
    let hello = l.recv(t).unwrap().unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["body"]["surface"], SURFACE);
    l.send(
        &json!({"type":"hello_reply","body":{"selection":{"version":"0.1"},
        "correlation_id":hello["body"]["correlation_id"]}}),
    )
    .unwrap();
    let caps = l.recv(t).unwrap().unwrap();
    assert_eq!(caps["type"], "capabilities");
    let grants = l.recv(t).unwrap().unwrap();
    assert_eq!(grants["type"], "grants");
    let h = l.recv(t).unwrap().unwrap();
    assert_eq!(h["type"], "health");
    l.send(
        &json!({"type":"health","body":{"state":"ready","clock":1,"pending":0,
        "correlation_id":h["body"]["correlation_id"]}}),
    )
    .unwrap();
    (l, json!({"hello":hello,"grants":grants}))
}
fn listener(_dir: &Path) -> (UnixListener, PathBuf) {
    // macOS limits Unix-domain socket paths to SUN_LEN. The Kanban workspace
    // can be deeply nested, so keep the endpoint directly under HOME (whose
    // parent is private) while retaining nanosecond uniqueness across tests.
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_nanos();
    let p = std::env::var_os("HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/Users"))
        .join(format!(".coglet-{nonce:x}.sock"));
    let _ = std::fs::remove_file(&p);
    (UnixListener::bind(&p).unwrap(), p)
}
fn recv(l: &mut Link) -> Value {
    let until = Instant::now() + Duration::from_secs(10);
    loop {
        let m = l
            .recv(until.saturating_duration_since(Instant::now()))
            .unwrap()
            .expect("message");
        if m["type"] != "health" {
            return m;
        }
    }
}

#[test]
fn fake_runtime_act_accept_outcome_then_restart_replay_and_stale_epoch() {
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    private(&root);
    let face = SecretKey::generate();
    let hub = SecretKey::generate().public();
    let s = seed(&root.join("kernel.db"), &face, hub);
    let coglet = s.witness.target.clone();
    let id = "5".repeat(32);
    let corr = "8".repeat(32);
    let req = fixture::request(&s.owner, &id);
    // Outer deadline is in the ADAPTER epoch; nested req.deadline (5_000_000) stays
    // in the RUNTIME epoch. Two clocks, distinct and nonzero.
    let a1 = act(&coglet, &id, &corr, &req, 1, ADAPTER0 + 20_000_000);

    let (lst, sock) = listener(dir.path());
    let cfg = settings(WorkRole::Origin, &coglet, &sock);
    let (c1, r1) = (cfg.clone(), root.clone());
    let opened = std::thread::spawn(move || Adapter::open(&r1, c1).unwrap());
    let (mut rt, neg) = fake_runtime(lst);
    let adapter = opened.join().unwrap();
    // Grant is exactly this role's operations for the exact coglet, epoch 1.
    let g = &neg["grants"]["body"];
    assert_eq!(g["epoch"], 1);
    assert_eq!(g["entries"][0]["coglet"], json!(coglet));
    assert_eq!(
        g["entries"][0]["operations"],
        json!(["intent.report", "intent.request", "intent.cancel"])
    );
    assert_eq!(g["entries"][0]["expires"], ADAPTER0 + 40_000_000);
    let hello_clock = neg["hello"]["body"]["clock"].as_u64().unwrap();
    assert!(
        (ADAPTER0..ADAPTER0 + 5_000_000).contains(&hello_clock),
        "adapter clock"
    );
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let h = std::thread::spawn(move || adapter.run(&st));
    // Nested deadline 900_000 is already past in the RUNTIME epoch (1_000_000)
    // but still future on the ADAPTER clock (777_000): must be refused.
    let early_id = "6".repeat(32);
    let mut early = fixture::request(&s.owner, &early_id);
    early["deadline"] = json!(900_000u64);
    rt.send(&act(
        &coglet,
        &early_id,
        &"9".repeat(32),
        &early,
        1,
        ADAPTER0 + 20_000_000,
    ))
    .unwrap();
    let m = recv(&mut rt);
    assert_eq!(m["type"], "accept");
    assert_eq!(m["body"]["accepted"], false, "{m}");
    rt.send(&a1).unwrap();
    let m = recv(&mut rt);
    assert_eq!(
        (m["type"].as_str(), m["body"]["accepted"].clone()),
        (Some("accept"), json!(true)),
        "{m}"
    );
    assert_eq!(m["body"]["correlation_id"], json!(corr));
    let m = recv(&mut rt);
    assert_eq!(m["type"], "event");
    assert_eq!(m["body"]["kind"], "action.outcome");
    assert_eq!(m["body"]["seq"], 1);
    assert_eq!(m["body"]["source"], SURFACE);
    assert_eq!(m["body"]["correlation_id"], json!(corr));
    assert_eq!(m["body"]["payload"]["id"], json!(id));
    let lt = m["body"]["logical_time"].as_u64().unwrap();
    assert!(
        (ADAPTER0..RUNTIME0).contains(&lt),
        "event clock is the adapter clock: {lt}"
    );
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    h.join().unwrap().unwrap();

    // Durable custody: original ID, envelope and correlation; outcome delivered.
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let rec = store.work_adapter_action(&coglet, &id).unwrap().unwrap();
    assert!(rec.accepted);
    assert_eq!(rec.correlation, corr);
    assert_eq!(rec.envelope["act"]["action"]["args"], req);
    assert!(
        store
            .work_adapter_outcomes_pending(SURFACE)
            .unwrap()
            .is_empty()
    );
    let (epoch, seq) = store.work_adapter_surface_state(SURFACE).unwrap().unwrap();
    assert_eq!((epoch, seq), (1, 1));

    // Restart: a NEW persisted grant epoch, no reuse of the connection/epoch.
    let dir2 = tempfile::tempdir().unwrap();
    private(dir2.path());
    let (lst, sock) = listener(dir2.path());
    let cfg = settings(WorkRole::Origin, &coglet, &sock);
    let (r2, c2) = (root.clone(), cfg.clone());
    let opened = std::thread::spawn(move || Adapter::open(&r2, c2).unwrap());
    let (mut rt, neg) = fake_runtime(lst);
    let adapter = opened.join().unwrap();
    assert_eq!(neg["grants"]["body"]["epoch"], 2);
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let h = std::thread::spawn(move || adapter.run(&st));
    // The runtime retries the ORIGINAL retained bytes (epoch 1): lookup replays
    // the stored receipt AND original outcome; a prior write/mark cannot prove
    // the runtime durably consumed the outcome. There is no work re-admission.
    rt.send(&a1).unwrap();
    let m = recv(&mut rt);
    assert_eq!(m["type"], "accept");
    assert_eq!(
        m["body"],
        json!({"id":id,"correlation_id":corr,"accepted":true})
    );
    let recovered = recv(&mut rt);
    assert_eq!(recovered["body"]["kind"], "action.outcome");
    assert_eq!(recovered["body"]["seq"], 2);
    assert_eq!(recovered["body"]["payload"]["id"], json!(id));
    assert_eq!(recovered["body"]["correlation_id"], json!(corr));
    assert_eq!(
        store.work_adapter_action(&coglet, &id).unwrap().unwrap(),
        rec
    );
    assert_eq!(
        store
            .work_router_state(WorkRole::Origin, &id)
            .unwrap()
            .as_deref(),
        Some("admitted")
    );
    // A NEW id under the fenced old epoch is a terminal rejection.
    let stale_id = "7".repeat(32);
    let stale = fixture::request(&s.owner, &stale_id);
    rt.send(&act(
        &coglet,
        &stale_id,
        &"a".repeat(32),
        &stale,
        1,
        ADAPTER0 + 20_000_000,
    ))
    .unwrap();
    let m = recv(&mut rt);
    assert_eq!(m["body"]["accepted"], false);
    assert_eq!(m["body"]["error"]["code"], "permission_denied");
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    h.join().unwrap().unwrap();
    let (epoch, _) = store.work_adapter_surface_state(SURFACE).unwrap().unwrap();
    assert_eq!(epoch, 2);
    let _ = &mut store;
}

#[test]
fn lost_outcome_is_recovered_for_original_id_with_a_fresh_sequence() {
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    private(&root);
    let s = seed(
        &root.join("kernel.db"),
        &SecretKey::generate(),
        SecretKey::generate().public(),
    );
    let coglet = s.witness.target.clone();
    let (id, corr) = ("5".repeat(32), "8".repeat(32));
    let req = fixture::request(&s.owner, &id);
    let a1 = act(&coglet, &id, &corr, &req, 1, ADAPTER0 + 20_000_000);
    // Previous process: accepted the act durably (epoch 1), reserved an outcome
    // sequence, then died before the event was delivered/marked.
    let mut store = Store::open(root.join("kernel.db")).unwrap();
    store
        .work_adapter_pin_epoch(&AdapterEpoch {
            surface: SURFACE.into(),
            role: WorkRole::Origin,
            coglet: coglet.clone(),
            grant_epoch: 1,
            expires_us: ADAPTER0 + 40_000_000,
            witness: WitnessPin::of(&s.witness),
        })
        .unwrap();
    let now = AdapterNow {
        adapter_us: Some(ADAPTER0),
        work: WorkClock {
            unix_s: Some(now_unix()),
            logical_us: Some(RUNTIME0),
        },
    };
    assert!(
        store
            .work_adapter_act(SURFACE, &s.witness, &a1["body"], &now)
            .unwrap()
            .accepted
    );
    let lost = store
        .work_adapter_outcome_reserve(SURFACE, &id)
        .unwrap()
        .unwrap();
    assert_eq!(lost, 1);
    let independent = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    independent
        .execute_batch("PRAGMA recursive_triggers=OFF")
        .unwrap();
    assert!(independent.execute(
        "INSERT OR REPLACE INTO work_adapter_outcomes(coglet,id,surface,seq,delivered) VALUES(?1,?2,?3,0,0)",
        rusqlite::params![coglet,id,SURFACE],
    ).is_err(), "REPLACE must not erase retained send custody");
    assert_eq!(
        store.work_adapter_outcomes_pending(SURFACE).unwrap().len(),
        1
    );
    // New process, new epoch: the ORIGINAL id/correlation is re-announced with a
    // FRESH sequence (never the lost one), exactly once.
    let (lst, sock) = listener(dir.path());
    let cfg = settings(WorkRole::Origin, &coglet, &sock);
    let (r2, c2) = (root.clone(), cfg);
    let opened = std::thread::spawn(move || Adapter::open(&r2, c2).unwrap());
    let (mut rt, neg) = fake_runtime(lst);
    let adapter = opened.join().unwrap();
    assert_eq!(neg["grants"]["body"]["epoch"], 2);
    let stop = Arc::new(AtomicBool::new(false));
    let st = stop.clone();
    let h = std::thread::spawn(move || adapter.run(&st));
    let m = recv(&mut rt);
    assert_eq!(m["body"]["kind"], "action.outcome");
    assert_eq!(m["body"]["seq"], 2);
    assert_eq!(m["body"]["correlation_id"], json!(corr));
    assert_eq!(m["body"]["payload"]["id"], json!(id));
    assert!(rt.recv(Duration::from_millis(400)).unwrap().is_none());
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    h.join().unwrap().unwrap();
    assert!(
        store
            .work_adapter_outcomes_pending(SURFACE)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn startup_refuses_unpinned_private_or_unauthenticated_inputs() {
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    private(&root);
    let s = seed(
        &root.join("kernel.db"),
        &SecretKey::generate(),
        SecretKey::generate().public(),
    );
    let coglet = s.witness.target.clone();
    let (_lst, sock) = listener(dir.path());
    let ok = settings(WorkRole::Origin, &coglet, &sock);
    // No pinned executor link for the coglet; wrong coglet; wrong peer uid.
    let mut bad = ok.clone();
    bad.role = WorkRole::Executor;
    assert!(Adapter::open(&root, bad).is_err());
    let mut bad = ok.clone();
    bad.coglet = format!("coglet:{}", "ee".repeat(32));
    assert!(Adapter::open(&root, bad).is_err());
    let mut bad = ok.clone();
    bad.runtime_uid = uid().wrapping_add(1);
    assert!(matches!(
        Adapter::open(&root, bad),
        Err(Error::Unauthenticated)
    ));
    // A failed attempt still burned its epoch: no later attempt may reuse it.
    let store = Store::open(root.join("kernel.db")).unwrap();
    let (epoch, _) = store.work_adapter_surface_state(SURFACE).unwrap().unwrap();
    assert!(epoch >= 1);
    // Clock mapping is mandatory and bounded (unavailable mapping fails closed).
    let mut bad = ok;
    bad.runtime_epoch_at_start_us = 0;
    assert!(Adapter::open(&root, bad).is_err());
}

#[test]
fn private_link_is_never_adopted_by_the_service() {
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    private(&root);
    let db = root.join("kernel.db");
    let hub = SecretKey::generate().public();
    let plain = seed(&db, &SecretKey::generate(), hub);
    let private_link = seed_with(
        &db,
        &SecretKey::generate(),
        SecretKey::generate().public(),
        Some(PrivateBinding {
            source: "private-source".into(),
            epoch: 1,
        }),
    );
    let store = Store::open(&db).unwrap();
    assert!(
        store
            .work_router_pinned_witness(WorkRole::Origin, &plain.witness.target)
            .is_ok()
    );
    // A private binding is never adopted: no Witness, so no adapter can start.
    assert!(
        store
            .work_router_pinned_witness(WorkRole::Origin, &private_link.witness.target)
            .is_err()
    );
    let (_l, sock) = listener(dir.path());
    assert!(
        Adapter::open(
            &root,
            settings(WorkRole::Origin, &private_link.witness.target, &sock)
        )
        .is_err()
    );
    // No pin at all: no Witness.
    assert!(
        store
            .work_router_pinned_witness(WorkRole::Origin, &format!("coglet:{}", "cc".repeat(32)))
            .is_err()
    );
}

// --------------------------------------------------------------------------
fn hub_bin() -> &'static str {
    env!("CARGO_BIN_EXE_coglet-hub")
}
fn hub_identity(root: &Path) -> EndpointId {
    let out = Command::new(hub_bin())
        .args(["identity", root.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(out.status.success(), "{out:?}");
    let v: Value = serde_json::from_slice(&out.stdout).unwrap();
    v["hub"].as_str().unwrap().parse().unwrap()
}
fn write_config(path: &Path, w: &Settings) {
    std::fs::write(path, serde_json::to_vec(&json!({"work_adapter":{
        "role":"Origin","surface":w.surface,"coglet":w.coglet,"socket":w.socket,
        "runtime_uid":w.runtime_uid,"adapter_clock_at_start_us":w.adapter_clock_at_start_us,
        "grant_expires_us":w.grant_expires_us,"runtime_epoch_at_start_us":w.runtime_epoch_at_start_us,
        "lifetime_s":w.lifetime_s}})).unwrap())
    .unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
}

#[test]
fn installed_hub_refuses_startup_when_the_pinned_runtime_socket_is_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    let hub = {
        std::fs::create_dir(&root).unwrap();
        hub_identity(&root)
    };
    let s = seed(&root.join("kernel.db"), &SecretKey::generate(), hub);
    let cfg = settings(
        WorkRole::Origin,
        &s.witness.target,
        &dir.path().join("absent"),
    );
    let conf = dir.path().join("config.json");
    write_config(&conf, &cfg);
    let out = Command::new(hub_bin())
        .args(["serve", root.to_str().unwrap(), conf.to_str().unwrap()])
        .stdin(Stdio::null())
        .output()
        .unwrap();
    assert!(!out.status.success(), "must refuse startup");
    assert!(
        out.stdout.is_empty(),
        "no readiness line before the adapter is up"
    );
}

#[test]
#[ignore = "requires explicitly built native-engine cogletd ($COGLETD) and coglet-hub; synthetic WAT guest"]
fn installed_hub_binary_serves_origin_adapter_against_native_cogletd_without_a_test_pump() {
    // Actual `coglet-hub serve` + actual `cogletd`. The WAT guest is SYNTHETIC: it
    // emits one fixed intent.request on its first wake. This proves the installed
    // adapter's act/accept/outcome and report-event seam through the native
    // daemon, NOT the Face guest, Softmax app, private path or executor role.
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    let hub = hub_identity(&root);
    let face_key = SecretKey::generate();
    let s = seed(&root.join("kernel.db"), &face_key, hub);
    let coglet = s.witness.target.clone();
    let id = "5".repeat(32);
    let mut req = fixture::request(&s.owner, &id);
    req["deadline"] = json!(30_000_000u64);
    let action = json!({"coglet":coglet,"id":id,"capability":"intent.request","args":req,
        "deadline":ADAPTER0 + 20_000_000,"correlation_id":"8".repeat(32)});
    let setup = fixture::setup(&coglet, &fixture::guest(&action), &action);
    let mut daemon = fixture::Daemon::start(&coglet, &setup);
    let sock = daemon.dir.path().join("sock/control");
    let until = Instant::now() + Duration::from_secs(15);
    while !sock.exists() {
        assert!(Instant::now() < until, "daemon socket never appeared");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));
    let cfg = settings(WorkRole::Origin, &coglet, &sock);
    let conf = dir.path().join("config.json");
    write_config(&conf, &cfg);
    let mut child = Command::new(hub_bin())
        .args(["serve", root.to_str().unwrap(), conf.to_str().unwrap()])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .spawn()
        .unwrap();
    let mut ready = String::new();
    BufReader::new(child.stdout.take().unwrap())
        .read_line(&mut ready)
        .unwrap();
    assert!(
        ready.contains("\"hub\""),
        "readiness after adapter start: {ready:?}"
    );

    let mut store = Store::open(root.join("kernel.db")).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while store
        .work_router_state(WorkRole::Origin, &id)
        .unwrap()
        .as_deref()
        != Some("admitted")
    {
        assert!(
            Instant::now() < until,
            "guest request never admitted by installed adapter"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // The actual runtime kills a link after three seconds without inbound
    // traffic. Remain idle beyond that boundary, then require a real report
    // event committed to the WAL, not merely a successful socket write.
    std::thread::sleep(Duration::from_millis(4200));
    let cancel = json!({"request":id,"owner":s.owner,"executor":EXEC,"turn":req["turn"],
        "call":id,"epoch":1,"deadline":30_000_000u64});
    store
        .work_router_cancel(
            &s.witness,
            &cancel,
            &WorkClock {
                unix_s: Some(now_unix()),
                logical_us: Some(RUNTIME0 + 4_300_000),
            },
        )
        .unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while store
        .work_router_state(WorkRole::Origin, &id)
        .unwrap()
        .as_deref()
        != Some("reported")
    {
        assert!(
            Instant::now() < until,
            "installed adapter never disclosed the report"
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    // Let the daemon commit the report event, then stop hub (SIGINT) and daemon.
    std::thread::sleep(Duration::from_millis(800));
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let status = child.wait().unwrap();
    assert!(status.success(), "{status:?}");
    daemon.stop();
    let rec = store.work_adapter_action(&coglet, &id).unwrap().unwrap();
    assert!(rec.accepted);
    assert_eq!(rec.correlation, "8".repeat(32));
    assert!(
        store
            .work_adapter_outcomes_pending(SURFACE)
            .unwrap()
            .is_empty()
    );
    assert_eq!(
        store.work_adapter_surface_state(SURFACE).unwrap(),
        Some((1, 2))
    );
    let wal = coglet_runtime::DurableStore::open(&daemon.dir.path().join("state.wal")).unwrap();
    assert_eq!(wal.state().unwrap()["surface_sequences"][SURFACE][0], 2);
    assert!(
        wal.records()
            .iter()
            .any(|r| r["events"]
                .as_array()
                .is_some_and(|ee| ee.iter().any(|e| e["kind"] == "intent.report"
                    && e["correlation_id"] == json!("8".repeat(32))))),
        "report event retained the original correlation"
    );
}
