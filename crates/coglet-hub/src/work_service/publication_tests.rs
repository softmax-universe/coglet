//! Actual Adapter/Link Unix writer and durable owner, synthetic NONPRIVATE
//! custody and a test-driven loop. Not compiled consumer/provider qualification.
use super::*;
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

struct Operator {
    runtime: tokio::runtime::Runtime,
    root: std::path::PathBuf,
    _lock: crate::operator::socket::StateLock,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
}
impl Operator {
    fn new(root: &Path, witness: &Witness) -> Self {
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
        let (stop,task) = runtime.block_on(async {
            let kernel = crate::Kernel::open(root, witness.hub, Arc::new(|| Some(1))).unwrap();
            let policy: Provisioning = serde_json::from_value(json!({"uid":tests::uid(),"actor":format!("coglet:{}","11".repeat(32)),
                "operations":["grant.revoke"],"max_window_ms":0,"grants":[{"peer":witness.hub.to_string(),"method":"hub.inbox",
                "target":witness.target,"max_expires_unix_s":u64::MAX}]})).unwrap();
            let service = Arc::new(Service::new(kernel, tests::uid(), policy).unwrap());
            let socket = OperatorSocket::bind_locked(&lock).await.unwrap();
            let (stop,rx) = tokio::sync::oneshot::channel();
            let task = tokio::spawn(server::serve(socket,service,8,async {let _=rx.await;}));
            (stop,task)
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
