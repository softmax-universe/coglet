//! Actual daemon subprocess, real iroh and durable custody; synthetic nonprivate fixture.
use coglet_hub::{
    Store,
    memory_boundary::Witness,
    peering::{
        AuthorityLayer, OriginBinding, PeerLinkPin, PeerRoutePin, PeeringLimits, PeeringRouter,
    },
    work_router::{WitnessPin, WorkLink, WorkRole},
};
use coglet_proto::{
    authority::{Authority, Grant, Scope},
    peering::{PEERING_ALPN, PeeringHandler, PeeringSession},
    signing,
};
use iroh::{Endpoint, EndpointAddr, SecretKey, endpoint::presets};
use serde_json::{Value, json};
use std::{
    io::{BufRead, BufReader},
    os::unix::fs::PermissionsExt,
    sync::{Arc, Mutex},
    time::Duration,
};
const CAPS: [&str; 3] = ["intent.request", "intent.cancel", "intent.report"];
#[path = "support/peering_drive.rs"]
mod drive;

// Retain synthetic original Store and epoch custody on assertion/timeout failure.
// Timed futures arm cancellation retention until their last successful check.
// Cancellation itself is a normal drop, before the outer timeout unwrap panics.
struct EvidenceDir(tempfile::TempDir, bool);
impl std::ops::Deref for EvidenceDir {
    type Target = tempfile::TempDir;
    fn deref(&self) -> &Self::Target {
        &self.0
    }
}
impl Drop for EvidenceDir {
    fn drop(&mut self) {
        if self.1 || std::thread::panicking() {
            self.0.disable_cleanup(true);
            eprintln!(
                "retained peering failure custody: {}",
                self.0.path().display()
            );
        }
    }
}
struct Node {
    _dir: EvidenceDir,
    path: std::path::PathBuf,
    store: Arc<Mutex<Store>>,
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
        _dir: EvidenceDir(dir, false),
        path,
        store: Arc::new(Mutex::new(store)),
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
struct Child(std::process::Child);
impl Drop for Child {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_serve_peering_claims_without_executor_and_refuses_private() {
    tokio::time::timeout(Duration::from_secs(30), async {
    let face_key = SecretKey::generate(); let exec_key = SecretKey::generate();
    let mut a = node(&face_key); let mut b = node(&exec_key);
    a._dir.1 = true; b._dir.1 = true;
    let bin = env!("CARGO_BIN_EXE_coglet-hub");
    let output = std::process::Command::new(bin).arg("identity").arg(b._dir.path()).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let identity: Value = serde_json::from_slice(&output.stdout).unwrap();
    let hub_b = format!("hub:{}", identity["hub"].as_str().unwrap());
    let id_b = identity["hub"].as_str().unwrap().parse().unwrap();
    let ep = Endpoint::builder(presets::Minimal).alpns(vec![PEERING_ALPN.to_vec()]).bind().await.unwrap();
    let hub_a = format!("hub:{}", ep.id()); let household = "77".repeat(16);
    let face = a.witness.target.clone(); let exec = b.witness.target.clone();
    let owner = format!("coglet:{}", "0b".repeat(32));
    let (actor_a, actor_b) = (actor("a1"), actor("b2"));
    pin_peering(&mut a.store.lock().unwrap(), &household, &hub_a, &hub_b, &hub_a, &face, &exec, &actor_b, true);
    pin_peering(&mut b.store.lock().unwrap(), &household, &hub_b, &hub_a, &hub_a, &face, &exec, &actor_a, false);
    let link = WorkLink { role: WorkRole::Executor, household: household.clone(), local_router: hub_b.clone(), remote_router: hub_a.clone(), origin: face.clone(), owner: owner.clone(), executor: exec.clone(), send_actor: actor_b, send_ticket: None, recv_actor: actor_a.clone(), recv_ticket: None, private: None, clock_offset: 0, witness: WitnessPin::of(&b.witness) };
    b.store.lock().unwrap().work_router_pin_link(&link).unwrap();
    let config_path = b._dir.path().join("config.json");
    std::fs::write(&config_path, serde_json::to_vec(&json!({"peering":{"links":[{"household":household,"local_router":hub_b,"remote_router":hub_a,"attending":hub_a}]}})).unwrap()).unwrap();
    std::fs::set_permissions(&config_path, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut child = Child(std::process::Command::new(bin).arg("serve").arg(b._dir.path()).arg(&config_path).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::inherit()).spawn().unwrap());
    let stdout = child.0.stdout.take().unwrap();
    let ready = tokio::task::spawn_blocking(move || { let mut line=String::new(); BufReader::new(stdout).read_line(&mut line).unwrap(); serde_json::from_str::<Value>(&line).expect(&line) }).await.unwrap();
    let addr: std::net::SocketAddr = ready["direct_addresses"].as_array().unwrap().iter().filter_map(|v| v.as_str().unwrap().parse::<std::net::SocketAddr>().ok()).find(|a| a.is_ipv4()).unwrap();
    let target = EndpointAddr::new(id_b).with_ip_addr(addr);
    // Frozen hub ALPN still negotiates on the same endpoint.
    let hub_conn = ep.connect(target.clone(), coglet_proto::transport::ALPN).await.unwrap();
    assert_eq!(hub_conn.alpn(), coglet_proto::transport::ALPN);
    hub_conn.close(0u32.into(), b"coexistence checked");
    let conn = ep.connect(target.clone(), PEERING_ALPN).await.unwrap();
    let session = PeeringSession::new(conn.clone(), ep.id()).unwrap();
    let router = Arc::new(PeeringRouter::new(ep.id(), a.store.clone(), Arc::new(|| Some(100)), Arc::new(|| true), PeeringLimits::default()));
    let serving = tokio::spawn(session.clone().serve(router as Arc<dyn PeeringHandler>));
    assert_eq!(session.enroll(json!({"method":"peer.enroll","correlation_id":"81".repeat(16),"household":household,"sender":hub_a,"receiver":hub_b,"attending":hub_a,"offer":{"versions":["0.1"]}})).await.unwrap()["method"], "peer.enrolled");
    while !session.is_mutually_enrolled() { tokio::time::sleep(Duration::from_millis(10)).await; }
    let request = "11".repeat(16);
    let payload = json!({"request":request,"owner":owner,"executor":exec,"turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":u64::MAX,"kind":"ask","text":"synthetic daemon custody proof"});
    let route = json!({"method":"peer.route","correlation_id":"91".repeat(16),"household":household,"sender":hub_a,"receiver":hub_b,"origin":face,"target":exec,"actor":actor_a,"capability":"intent.request","deadline":u64::MAX,"payload":payload});
    let mut expired = route.clone();
    expired["correlation_id"] = json!("90".repeat(16));
    expired["payload"]["request"] = json!("10".repeat(16));
    expired["payload"]["deadline"] = json!(1);
    expired["deadline"] = json!(1);
    let refused = session.route(expired).await.unwrap();
    assert_eq!(refused["method"], "peer.failure");
    assert_eq!(refused["error"]["code"], "deadline_exceeded");
    let response = session.route(route.clone()).await.unwrap();
    assert_eq!(response["method"], "peer.accepted", "{response}");
    // Lost transport acknowledgement can retry identical admission, never
    // manufacture a second WorkRouter item or a completed work result.
    assert_eq!(session.route(route.clone()).await.unwrap()["method"], "peer.accepted");
    let reopened = Store::open(&b.path).unwrap();
    assert_eq!(reopened.work_router_state(WorkRole::Executor, &request).unwrap().as_deref(), Some("claimed"));
    assert_eq!(reopened.peering_inbox_len().unwrap(), 0);
    let sql = rusqlite::Connection::open(&b.path).unwrap();
    let retained: String = sql.query_row("SELECT body FROM work_router_items WHERE role='executor'", [], |r| r.get(0)).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&retained).unwrap(), payload);
    let mut denied = route.clone(); denied["correlation_id"] = json!("92".repeat(16)); denied["private"] = json!({"source":hub_a,"owner":owner,"epoch":1});
    assert_eq!(session.route(denied).await.unwrap()["method"], "peer.failure");
    let mut denied = route.clone(); denied["correlation_id"] = json!("93".repeat(16)); denied["actor"] = json!(actor("ff"));
    assert_eq!(session.route(denied).await.unwrap()["method"], "peer.failure");
    // Malformed frame is refused by production stream parser, not an application mock.
    let (mut send, mut recv) = conn.open_bi().await.unwrap();
    coglet_proto::wire::write_frame(&mut send, &json!({"method":"peer.route","correlation_id":"94".repeat(16)})).await.unwrap(); send.finish().unwrap();
    let response = coglet_proto::wire::read_frame(&mut recv).await;
    assert!(response.is_err() || response.unwrap()["method"] == "peer.failure");
    let foreign = Endpoint::builder(presets::Minimal).bind().await.unwrap();
    let untrusted = foreign.connect(target, PEERING_ALPN).await.unwrap();
    tokio::time::timeout(Duration::from_secs(3), untrusted.closed()).await.unwrap();
    assert_eq!(reopened.peering_receipt_count().unwrap(), 1);
    assert_eq!(reopened.work_router_state(WorkRole::Executor, &request).unwrap().as_deref(), Some("claimed"));
    serving.abort(); foreign.close().await; ep.close().await;
    a._dir.1 = false; b._dir.1 = false;
    }).await.expect("daemon proof exceeded 30 seconds");
}

#[tokio::test]
async fn timeout_cancellation_retains_original_fixture_custody_without_unwind() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let db = path.join("original.db");
    rusqlite::Connection::open(&db)
        .unwrap()
        .execute_batch("CREATE TABLE original(id TEXT); INSERT INTO original VALUES('retained');")
        .unwrap();
    let guard = EvidenceDir(dir, true);
    let result = tokio::time::timeout(Duration::from_millis(1), async move {
        let _owned = guard;
        std::future::pending::<()>().await;
    })
    .await;
    assert!(result.is_err());
    assert!(!std::thread::panicking());
    let conn =
        rusqlite::Connection::open_with_flags(&db, rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY)
            .unwrap();
    assert_eq!(
        conn.query_row("SELECT id FROM original", [], |r| r.get::<_, String>(0))
            .unwrap(),
        "retained"
    );
    drop(conn);
    std::fs::remove_dir_all(path).unwrap();
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().to_owned();
    let mut completed = EvidenceDir(dir, true);
    completed.1 = false; // Only successful completion authorizes normal cleanup.
    drop(completed);
    assert!(!path.exists());
}
