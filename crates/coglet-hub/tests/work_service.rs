//! Installed supervised WorkRouter adapter. Fake-runtime tests exercise the
//! service loop over a real Unix socket; the `#[ignore]` native test starts the
//! ACTUAL `coglet-hub` binary against an ACTUAL `cogletd` (synthetic WAT guest).
#![cfg(unix)]
#[path = "support/work_daemon_fixture.rs"]
#[allow(dead_code, unused_imports)]
mod fixture;
#[path = "support/installed_dispatch_publication.rs"]
mod installed_dispatch_publication;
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
#[path = "support/installed_child.rs"]
mod installed_child;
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

#[test]
fn installed_fixture_preserves_failure_custody_but_cleans_success() {
    let dir = fixture::EvidenceDir::new(tempfile::tempdir().unwrap());
    let path = dir.path().to_owned();
    std::fs::write(path.join("synthetic-marker"), b"original custody").unwrap();
    let failure = std::panic::catch_unwind(move || {
        let _owned = dir;
        panic!("injected installed fixture assertion");
    });
    assert!(failure.is_err());
    assert_eq!(
        std::fs::read(path.join("synthetic-marker")).unwrap(),
        b"original custody"
    );
    std::fs::remove_dir_all(path).unwrap();
    let dir = fixture::EvidenceDir::new(tempfile::tempdir().unwrap());
    let path = dir.path().to_owned();
    drop(dir);
    assert!(!path.exists());
}

#[test]
fn installed_fixture_reaps_owned_child_on_assertion_failure() {
    let child = installed_child::ChildGuard(Command::new("sleep").arg("60").spawn().unwrap());
    let pid = child.id() as i32;
    let failure = std::panic::catch_unwind(move || {
        let _owned = child;
        panic!("injected installed fixture assertion");
    });
    assert!(failure.is_err());
    let mut status = 0;
    assert_eq!(
        unsafe { libc::waitpid(pid, &mut status, libc::WNOHANG) },
        -1
    );
    assert_eq!(
        std::io::Error::last_os_error().raw_os_error(),
        Some(libc::ECHILD)
    );
}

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
        runtime_continuous_at_sample_us: None,
        lifetime_s: 120,
    }
}
fn act(coglet: &str, id: &str, corr: &str, req: &Value, epoch: u64, outer: u64) -> Value {
    json!({"type":"act","body":{"grant_epoch":epoch,"action":{"coglet":coglet,"id":id,
        "capability":"intent.request","args":req,"deadline":outer,"correlation_id":corr}}})
}

/// Minimal fake runtime. Answers negotiation like cogletd; returns the Link.
fn fake_runtime(listener: UnixListener) -> (Link, Value) {
    fake_runtime_with_version(listener, "0.1")
}

fn fake_runtime_with_version(listener: UnixListener, version: &str) -> (Link, Value) {
    let (s, _) = listener.accept().unwrap();
    let mut l = Link::new(s).unwrap();
    let t = Duration::from_secs(5);
    let hello = l.recv(t).unwrap().unwrap();
    assert_eq!(hello["type"], "hello");
    assert_eq!(hello["body"]["surface"], SURFACE);
    assert_eq!(hello["body"]["offer"]["versions"], json!(["0.2", "0.1"]));
    l.send(
        &json!({"type":"hello_reply","body":{"selection":{"version":version},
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
    assert_eq!(m["type"], "event");
    assert_eq!(m["body"]["source"], SURFACE);
    // Observe a real periodic heartbeat, not total socket silence: a delayed
    // reader can cross the adapter's 500 ms heartbeat boundary. Any other frame
    // (in particular a second action.outcome) must still fail with its contents.
    let heartbeat = rt.recv(Duration::from_secs(5)).unwrap().expect("heartbeat");
    assert_eq!(heartbeat["type"], "health", "{heartbeat}");
    let until = Instant::now() + Duration::from_millis(400);
    while let Some(frame) = rt
        .recv(until.saturating_duration_since(Instant::now()))
        .unwrap()
    {
        assert_eq!(frame["type"], "health", "duplicate recovery frame: {frame}");
    }
    stop.store(true, std::sync::atomic::Ordering::SeqCst);
    h.join().unwrap().unwrap();
    // A duplicate reservation after the last read must not escape detection.
    assert_eq!(
        store.work_adapter_surface_state(SURFACE).unwrap(),
        Some((2, 2))
    );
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

#[test]
fn fake_runtime_negotiates_surface_02_offer_and_selection() {
    let dir = tempfile::tempdir().unwrap();
    private(dir.path());
    let root = dir.path().join("state");
    std::fs::create_dir(&root).unwrap();
    private(&root);
    let face = SecretKey::generate();
    let hub = SecretKey::generate().public();
    let s = seed(&root.join("kernel.db"), &face, hub);
    let (lst, sock) = listener(dir.path());
    let cfg = settings(WorkRole::Origin, &s.witness.target, &sock);
    let opened = std::thread::spawn(move || Adapter::open(&root, cfg).unwrap());
    let (_rt, neg) = fake_runtime_with_version(lst, "0.2");
    let adapter = opened.join().unwrap();
    assert_eq!(
        neg["hello"]["body"]["offer"]["versions"],
        json!(["0.2", "0.1"])
    );
    assert_eq!(
        neg["grants"]["body"]["entries"][0]["coglet"],
        json!(s.witness.target)
    );
    drop(adapter);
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
    let mut child = installed_child::ChildGuard(
        Command::new(hub_bin())
            .args(["serve", root.to_str().unwrap(), conf.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap(),
    );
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
    let db = rusqlite::Connection::open(root.join("kernel.db")).unwrap();
    let until = Instant::now() + Duration::from_secs(5);
    while db
        .query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        != 1
    {
        assert!(
            child.try_wait().unwrap().is_none(),
            "installed report owner exited before registration"
        );
        assert!(
            Instant::now() < until,
            "actual installed origin report did not retain its connection owner"
        );
        std::thread::yield_now();
    }
    assert!(
        matches!(store.peering_latch_local_kill(), Err(Error::Unavailable)),
        "installed open return socket cannot report successful kill"
    );
    unsafe { libc::kill(child.id() as i32, libc::SIGINT) };
    let status = child.wait().unwrap();
    assert!(status.success(), "{status:?}");
    let until = Instant::now() + Duration::from_secs(5);
    while db
        .query_row(
            "SELECT count(*) FROM proto_publications WHERE active=1",
            [],
            |r| r.get::<_, i64>(0),
        )
        .unwrap()
        != 0
    {
        assert!(
            Instant::now() < until,
            "installed fd owner did not durably retire"
        );
        std::thread::yield_now();
    }
    store.peering_latch_local_kill().unwrap();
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

#[test]
#[ignore = "requires explicitly built native-engine cogletd ($COGLETD) and coglet-hub; synthetic WAT guests"]
fn installed_autonomous_hubs_and_native_daemons_round_trip_without_test_pump() {
    use coglet_hub::peering::{AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin};

    let dir = fixture::EvidenceDir::new(tempfile::tempdir().unwrap());
    private(dir.path());
    let root_a = dir.path().join("hub_a");
    let root_b = dir.path().join("hub_b");
    std::fs::create_dir(&root_a).unwrap();
    std::fs::create_dir(&root_b).unwrap();
    private(&root_a);
    private(&root_b);
    let id_a = hub_identity(&root_a);
    let id_b = hub_identity(&root_b);
    let (hub_a, hub_b) = (format!("hub:{id_a}"), format!("hub:{id_b}"));
    let household = "7".repeat(32);
    let face_key = SecretKey::generate();
    let exec_key = SecretKey::generate();
    let face = format!("coglet:{}", face_key.public());
    let exec = format!("coglet:{}", exec_key.public());
    let owner = format!("coglet:{}", "0b".repeat(32));
    let (actor_a, actor_b) = ("a1".repeat(32), "b2".repeat(32));

    let init_node = |db: &Path, coglet_key: &SecretKey, hub_id: EndpointId| -> Witness {
        let authority = Authority::open(db).unwrap();
        let _ = Store::open(db).unwrap();
        let device = SecretKey::generate().public();
        let target = format!("coglet:{}", coglet_key.public());
        let scope = Scope {
            actor: format!("hub:{hub_id}"),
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
            .issue_invite(hub_id, Duration::from_secs(60), vec![grant.clone()])
            .unwrap();
        authority.enroll(hub_id, Some(&invite)).unwrap();
        authority.provision_scope(hub_id, &scope, &grant).unwrap();
        let statement = json!({"purpose":"delegation","coglet":target,"hub":hub_id.to_string(),"device":device.to_string(),"generation":4,"expires":u64::MAX,"methods":["hub.inbox"]});
        let sig = coglet_key.sign(&signing::preimage("delegation", &statement).unwrap());
        authority
            .accept_delegation(
                hub_id,
                device,
                &target,
                &json!({"statement":statement,"signer":coglet_key.public().to_string(),"signature":hex::encode(sig.to_bytes())}),
                || Some(10),
            )
            .unwrap();
        Witness {
            hub: hub_id,
            device,
            target,
            scope,
            grant,
            delegation_generation: 4,
        }
    };

    let pin_node = |db: &Path,
                    w: &Witness,
                    role: WorkRole,
                    local: &str,
                    remote: &str,
                    send_actor: &str,
                    recv_actor: &str| {
        let mut s = Store::open(db).unwrap();
        s.peering_pin_link(&PeerLinkPin {
            household: household.clone(),
            local_router: local.into(),
            remote_router: remote.into(),
            attending: hub_a.clone(),
        })
        .unwrap();
        let is_origin = matches!(role, WorkRole::Origin);
        for cap in ["intent.request", "intent.cancel", "intent.report"] {
            let (sender, receiver, origin_id, target_id) = if cap == "intent.report" {
                if is_origin {
                    (remote, local, &exec, &face)
                } else {
                    (local, remote, &exec, &face)
                }
            } else if is_origin {
                (local, remote, &face, &exec)
            } else {
                (remote, local, &face, &exec)
            };
            s.peering_pin_route(&PeerRoutePin {
                household: household.clone(),
                sender: sender.into(),
                receiver: receiver.into(),
                origin: origin_id.clone(),
                target: target_id.clone(),
                capability: cap.into(),
            })
            .unwrap();
            s.peering_pin_origin_binding(&OriginBinding {
                sender: remote.into(),
                origin: if cap == "intent.report" {
                    exec.clone()
                } else {
                    face.clone()
                },
                actor: recv_actor.into(),
                ticket: None,
            })
            .unwrap();
            for layer in AuthorityLayer::ALL {
                s.peering_set_layer_grant(layer, cap, true).unwrap();
            }
        }
        s.work_router_pin_link(&WorkLink {
            role,
            household: household.clone(),
            local_router: local.into(),
            remote_router: remote.into(),
            origin: face.clone(),
            owner: owner.clone(),
            executor: exec.clone(),
            send_actor: send_actor.into(),
            send_ticket: None,
            recv_actor: recv_actor.into(),
            recv_ticket: None,
            private: None,
            clock_offset: 0,
            witness: WitnessPin::of(w),
        })
        .unwrap();
    };

    let db_a = root_a.join("kernel.db");
    let db_b = root_b.join("kernel.db");
    let w_a = init_node(&db_a, &face_key, id_a);
    let w_b = init_node(&db_b, &exec_key, id_b);
    pin_node(
        &db_a,
        &w_a,
        WorkRole::Origin,
        &hub_a,
        &hub_b,
        &actor_a,
        &actor_b,
    );
    pin_node(
        &db_b,
        &w_b,
        WorkRole::Executor,
        &hub_b,
        &hub_a,
        &actor_b,
        &actor_a,
    );

    let req_id = "5".repeat(32);
    let corr = "8".repeat(32);
    let req = json!({"request":req_id,"owner":owner,"executor":exec,"turn":"11".repeat(16),
        "call":req_id,"epoch":1,"deadline":30_000_000u64,"kind":"ask","text":"autonomous peering proof"});
    let req_action = json!({"coglet":face,"id":req_id,"capability":"intent.request","args":req,
        "deadline":ADAPTER0 + 20_000_000,"correlation_id":corr});
    let complete = json!({"request":req_id,"owner":owner,"executor":exec,"turn":"11".repeat(16),
        "call":req_id,"epoch":1,"deadline":30_000_000u64,"status":"succeeded","summary":"autonomous peering reply"});
    let comp_action = json!({"coglet":exec,"id":"93".repeat(16),"capability":"intent.complete","args":complete,
        "deadline":ADAPTER0 + 20_000_000,"correlation_id":req_id});

    let mut d_origin = fixture::Daemon::start(
        &face,
        &fixture::setup(&face, &fixture::guest(&req_action), &req_action),
    );
    let mut d_exec = fixture::Daemon::start(
        &exec,
        &fixture::setup(&exec, &fixture::guest(&comp_action), &comp_action),
    );
    let sock_a = d_origin.dir.path().join("sock/control");
    let sock_b = d_exec.dir.path().join("sock/control");
    let until = Instant::now() + Duration::from_secs(15);
    while !sock_a.exists() || !sock_b.exists() {
        assert!(Instant::now() < until, "daemon sockets never appeared");
        std::thread::sleep(Duration::from_millis(20));
    }
    std::thread::sleep(Duration::from_millis(300));

    let write_hub_cfg = |path: &Path,
                         role: &str,
                         coglet: &str,
                         sock: &Path,
                         epoch: &str,
                         local: &str,
                         remote: &str,
                         addrs: Value| {
        std::fs::write(
            path,
            serde_json::to_vec(&json!({
                "peering": {
                    "links": [{"household": household, "local_router": local, "remote_router": remote, "attending": hub_a}],
                    "drive": {"epoch": epoch, "initial_logical_us": RUNTIME0, "peers": {remote: {"receiver_clock_offset": 0, "addresses": addrs}}}
                },
                "work_adapter": {
                    "role": role,
                    "surface": SURFACE,
                    "coglet": coglet,
                    "socket": sock,
                    "runtime_uid": uid(),
                    "adapter_clock_at_start_us": ADAPTER0,
                    "grant_expires_us": ADAPTER0 + 40_000_000,
                    "runtime_epoch_at_start_us": RUNTIME0,
                    "lifetime_s": 120
                }
            }))
            .unwrap(),
        )
        .unwrap();
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).unwrap();
    };

    let conf_b = dir.path().join("conf_b.json");
    write_hub_cfg(
        &conf_b,
        "Executor",
        &exec,
        &sock_b,
        &"51".repeat(16),
        &hub_b,
        &hub_a,
        json!([]),
    );
    let mut child_b = installed_child::ChildGuard(
        Command::new(hub_bin())
            .args(["serve", root_b.to_str().unwrap(), conf_b.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(root_b.join("hub.stderr.log")).unwrap())
            .spawn()
            .unwrap(),
    );
    let mut ready_line_b = String::new();
    BufReader::new(child_b.stdout.take().unwrap())
        .read_line(&mut ready_line_b)
        .unwrap();
    let ready_b: Value = serde_json::from_str(&ready_line_b).expect(&ready_line_b);
    let ips_b: Value = ready_b["direct_addresses"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str()?.parse::<std::net::SocketAddr>().ok())
        .filter(|a| a.is_ipv4())
        // Both installed hubs run on THIS host. Use the actual advertised
        // UDP port through loopback, not LAN/Tailscale hairpin reachability
        // (which can be denied independently on macOS). This is still real
        // iroh/QUIC, but deliberately not cross-host network qualification.
        .take(1)
        .map(|a| json!(std::net::SocketAddr::from(([127, 0, 0, 1], a.port())).to_string()))
        .collect();
    assert!(!ips_b.as_array().unwrap().is_empty());

    let conf_a = dir.path().join("conf_a.json");
    write_hub_cfg(
        &conf_a,
        "Origin",
        &face,
        &sock_a,
        &"52".repeat(16),
        &hub_a,
        &hub_b,
        ips_b,
    );
    let mut child_a = installed_child::ChildGuard(
        Command::new(hub_bin())
            .args(["serve", root_a.to_str().unwrap(), conf_a.to_str().unwrap()])
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(std::fs::File::create(root_a.join("hub.stderr.log")).unwrap())
            .spawn()
            .unwrap(),
    );
    let mut ready_line_a = String::new();
    BufReader::new(child_a.stdout.take().unwrap())
        .read_line(&mut ready_line_a)
        .unwrap();
    assert!(ready_line_a.contains("\"hub\""), "{ready_line_a:?}");

    let store_a = Store::open(&db_a).unwrap();
    let until = Instant::now() + Duration::from_secs(20);
    while store_a
        .work_router_state(WorkRole::Origin, &req_id)
        .unwrap()
        .as_deref()
        != Some("reported")
    {
        assert!(
            Instant::now() < until,
            "autonomous peered work never reached reported state; origin={:?}; executor={:?}; hub_a={:?}; hub_b={:?}; custody={} daemons={},{}",
            store_a
                .work_router_state(WorkRole::Origin, &req_id)
                .unwrap(),
            Store::open(&db_b)
                .unwrap()
                .work_router_state(WorkRole::Executor, &req_id)
                .unwrap(),
            child_a.try_wait().unwrap(),
            child_b.try_wait().unwrap(),
            dir.path().display(),
            d_origin.dir.path().display(),
            d_exec.dir.path().display(),
        );
        std::thread::sleep(Duration::from_millis(50));
    }
    std::thread::sleep(Duration::from_millis(800));
    unsafe {
        libc::kill(child_a.id() as i32, libc::SIGINT);
        libc::kill(child_b.id() as i32, libc::SIGINT);
    }
    assert!(child_a.wait().unwrap().success());
    assert!(child_b.wait().unwrap().success());
    installed_dispatch_publication::assert_retired(&db_a, "origin", &req_id, "request");
    installed_dispatch_publication::assert_retired(&db_b, "executor", &req_id, "report");
    d_origin.stop();
    d_exec.stop();

    let wal_a = coglet_runtime::DurableStore::open(&d_origin.dir.path().join("state.wal")).unwrap();
    let wal_b = coglet_runtime::DurableStore::open(&d_exec.dir.path().join("state.wal")).unwrap();
    assert!(
        wal_a
            .records()
            .iter()
            .any(|r| r["events"].as_array().is_some_and(|ee| ee
                .iter()
                .any(|e| e["kind"] == "intent.report" && e["correlation_id"] == json!(corr))))
    );
    assert!(wal_b.records().iter().any(|r| {
        r["events"]
            .as_array()
            .is_some_and(|ee| ee.iter().any(|e| e["kind"] == "intent.assign"))
    }));
}
