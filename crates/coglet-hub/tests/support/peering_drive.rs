//! Real two-process transport driver, synthetic local Store consumers only.
//! This is NOT a Face/fast-loop/provider/native-app execution proof.
use super::*;
use coglet_hub::{Error, work_router::WorkClock};
use std::time::{Instant, SystemTime, UNIX_EPOCH};

fn identity(n: &Node) -> iroh::EndpointId {
    let output = std::process::Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
        .arg("identity")
        .arg(n._dir.path())
        .output()
        .unwrap();
    assert!(output.status.success());
    serde_json::from_slice::<Value>(&output.stdout).unwrap()["hub"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
}
fn launch(n: &Node, config: &Value) -> (Child, Value) {
    let file = n._dir.path().join("config.json");
    std::fs::write(&file, serde_json::to_vec(config).unwrap()).unwrap();
    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o600)).unwrap();
    let mut child = Child(
        std::process::Command::new(env!("CARGO_BIN_EXE_coglet-hub"))
            .arg("serve")
            .arg(n._dir.path())
            .arg(file)
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::inherit())
            .spawn()
            .unwrap(),
    );
    let mut line = String::new();
    BufReader::new(child.0.stdout.take().unwrap())
        .read_line(&mut line)
        .unwrap();
    let ready = serde_json::from_str(&line).expect(&line);
    (child, ready)
}
fn config(
    epoch: &str,
    local: &str,
    remote: &str,
    household: &str,
    attending: &str,
    addresses: Value,
) -> Value {
    json!({"peering":{"links":[{"household":household,"local_router":local,"remote_router":remote,"attending":attending}],"drive":{"epoch":epoch,"initial_logical_us":1000,"peers":{remote:{"receiver_clock_offset":0,"addresses":addresses}}}}})
}
fn now() -> WorkClock {
    WorkClock {
        unix_s: SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .ok()
            .map(|v| v.as_secs()),
        logical_us: Some(1000),
    }
}
async fn state(n: &Node, role: WorkRole, id: &str, expected: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        if n.store
            .lock()
            .unwrap()
            .work_router_state(role, id)
            .unwrap()
            .as_deref()
            == Some(expected)
        {
            return;
        }
        assert!(Instant::now() < end, "waiting for {role:?}/{id}/{expected}");
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
}
fn receipt_count(n: &Node, request: &str) -> i64 {
    let db = rusqlite::Connection::open(&n.path).unwrap();
    db.query_row(
        "SELECT count(*) FROM work_router_msgs WHERE request=?1 AND state='accepted'",
        [request],
        |r| r.get(0),
    )
    .unwrap()
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn actual_two_daemons_drive_original_request_cancel_and_terminal_return() {
    tokio::time::timeout(Duration::from_secs(40),async {
        let (face_key,exec_key)=(SecretKey::generate(),SecretKey::generate());
        let (mut a,mut b)=(node(&face_key),node(&exec_key));
        a._dir.1 = true; b._dir.1 = true;
        let (id_a,id_b)=(identity(&a),identity(&b));
        let (hub_a,hub_b)=(format!("hub:{id_a}"),format!("hub:{id_b}"));
        let household="73".repeat(16);
        let (face,exec)=(a.witness.target.clone(),b.witness.target.clone());
        let owner=format!("coglet:{}","0b".repeat(32));
        let (actor_a,actor_b)=(actor("a1"),actor("b2"));
        pin_peering(&mut a.store.lock().unwrap(),&household,&hub_a,&hub_b,&hub_a,&face,&exec,&actor_b,true);
        pin_peering(&mut b.store.lock().unwrap(),&household,&hub_b,&hub_a,&hub_a,&face,&exec,&actor_a,false);
        let link_a=WorkLink {role:WorkRole::Origin,household:household.clone(),local_router:hub_a.clone(),remote_router:hub_b.clone(),origin:face.clone(),owner:owner.clone(),executor:exec.clone(),send_actor:actor_a.clone(),send_ticket:None,recv_actor:actor_b.clone(),recv_ticket:None,private:None,clock_offset:0,witness:WitnessPin::of(&a.witness)};
        let link_b=WorkLink {role:WorkRole::Executor,local_router:hub_b.clone(),remote_router:hub_a.clone(),send_actor:actor_b,recv_actor:actor_a,witness:WitnessPin::of(&b.witness),..link_a.clone()};
        a.store.lock().unwrap().work_router_pin_link(&link_a).unwrap();
        b.store.lock().unwrap().work_router_pin_link(&link_b).unwrap();
        let cfg_b=config(&"51".repeat(16),&hub_b,&hub_a,&household,&hub_a,json!([]));
        let (mut child_b,ready_b)=launch(&b,&cfg_b);
        let ips: Value = ready_b["direct_addresses"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str()?.parse::<std::net::SocketAddr>().ok())
            .filter(|a| a.is_ipv4())
            .take(8)
            .map(|a| json!(a.to_string()))
            .collect();
        assert!(!ips.as_array().unwrap().is_empty());
        let cfg_a=config(&"52".repeat(16),&hub_a,&hub_b,&household,&hub_a,ips);
        let (mut child_a,_)=launch(&a,&cfg_a);
        let request="15".repeat(16);
        let body=json!({"request":request,"owner":owner,"executor":exec,"turn":"22".repeat(16),"call":"33".repeat(16),"epoch":1,"deadline":30_000_000,"kind":"ask","text":"synthetic transport driver input"});
        a.store.lock().unwrap().work_router_admit_request(&a.witness,&body,&now()).unwrap();
        state(&b,WorkRole::Executor,&request,"claimed").await;
        state(&a,WorkRole::Origin,&request,"accepted").await;
        // Peering accepted is NOT execution. The trusted synthetic local
        // consumer enters through real assign/complete current-Witness checks.
        let assignment=b.store.lock().unwrap().work_router_assign(&request,true,&now()).unwrap();
        assert_eq!(assignment,body);
        let mut report=body.clone();
        report.as_object_mut().unwrap().remove("kind"); report.as_object_mut().unwrap().remove("text");
        report["status"]=json!("succeeded"); report["summary"]=json!("synthetic consumer terminal, not model output");
        b.store.lock().unwrap().work_router_complete(&b.witness,&report,&now()).unwrap();
        state(&a,WorkRole::Origin,&request,"terminal").await;
        state(&b,WorkRole::Executor,&request,"returned").await;
        assert_eq!(a.store.lock().unwrap().work_router_take_report(&a.witness,&request,true,&now()).unwrap(),report);
        assert_eq!(receipt_count(&a,&request),1);
        assert_eq!(receipt_count(&b,&request),1);
        // Repeating the original request never creates another send/assignment.
        assert_eq!(a.store.lock().unwrap().work_router_admit_request(&a.witness,&body,&now()).unwrap().state,"reported");
        // A second transport with the same authenticated peer key cannot
        // silently reuse the receiving-runtime mapping. The original stays live.
        let raw=std::fs::read_to_string(a._dir.path().join("hub.key")).unwrap();
        let bytes:[u8;32]=hex::decode(raw).unwrap().try_into().unwrap();
        let duplicate=Endpoint::builder(presets::Minimal).secret_key(SecretKey::from_bytes(&bytes)).bind().await.unwrap();
        let addr:std::net::SocketAddr=ready_b["direct_addresses"].as_array().unwrap().iter().filter_map(|v|v.as_str().unwrap().parse::<std::net::SocketAddr>().ok()).find(|v|v.is_ipv4()).unwrap();
        let rejected=duplicate.connect(EndpointAddr::new(id_b).with_ip_addr(addr),PEERING_ALPN).await.unwrap();
        tokio::time::timeout(Duration::from_secs(3),rejected.closed()).await.unwrap();
        duplicate.close().await;
        let cancel_id="16".repeat(16);
        let mut pending=body.clone(); pending["request"]=json!(cancel_id); pending["call"]=json!("34".repeat(16));
        a.store.lock().unwrap().work_router_admit_request(&a.witness,&pending,&now()).unwrap();
        state(&a,WorkRole::Origin,&cancel_id,"accepted").await;
        state(&b,WorkRole::Executor,&cancel_id,"claimed").await;
        let mut cancel=pending.clone(); cancel.as_object_mut().unwrap().remove("kind");cancel.as_object_mut().unwrap().remove("text");
        a.store.lock().unwrap().work_router_cancel(&a.witness,&cancel,&now()).unwrap();
        let end=Instant::now()+Duration::from_secs(10);
        while !b.store.lock().unwrap().work_router_cancel_flag(WorkRole::Executor,&cancel_id).unwrap() {
            assert!(Instant::now()<end);tokio::time::sleep(Duration::from_millis(10)).await;
        }
        // An already expired synthetic local admission is terminalized before
        // any send attempt; the driver cannot rejuvenate its deadline.
        let expired_id="18".repeat(16);
        let mut expired=body.clone();expired["request"]=json!(expired_id);expired["deadline"]=json!(2000);
        a.store.lock().unwrap().work_router_admit_request(&a.witness,&expired,&now()).unwrap();
        state(&a,WorkRole::Origin,&expired_id,"terminal").await;
        assert!(b.store.lock().unwrap().work_router_state(WorkRole::Executor,&expired_id).unwrap().is_none());
        assert_eq!(receipt_count(&a,&expired_id),0);
        let expired_report=a.store.lock().unwrap().work_router_take_report(&a.witness,&expired_id,true,&now()).unwrap();
        assert_eq!(expired_report["error"]["code"],"deadline_exceeded");
        assert!(expired_report["error"].get("details").is_none());
        // The driver keeps current authority, not a cached startup boolean.
        // Revoking the exact WorkLink leaves a new admission denied locally.
        // An accepted report/cancel is not local FIN-ACK/last-owner retirement.
        // The direct setter now truthfully refuses while that actual owner lives.
        // Retry ONLY its typed refusal; do not change authority or its original
        // values merely to make the old fixture's immediate-success unwrap pass.
        let retirement_deadline = Instant::now() + Duration::from_secs(5);
        let mut refused = 0;
        loop {
            let result = a.store.lock().unwrap().work_router_revoke_link(&link_a);
            match result {
                Ok(()) => break,
                Err(Error::Unavailable) => {
                    refused += 1;
                    if Instant::now() >= retirement_deadline {
                        let db = rusqlite::Connection::open(&a.path).unwrap();
                        let active: i64 = db.query_row("SELECT count(*) FROM proto_publications WHERE active=1",[],|r|r.get(0)).unwrap();
                        panic!("actual publication retirement missing after {refused} typed refusals; active={active}; a={} b={}; child_a={:?} child_b={:?}",
                            a.path.display(),b.path.display(),child_a.0.try_wait(),child_b.0.try_wait());
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
                Err(error) => panic!("unexpected revoke failure, not a retirement wait: {error:?}"),
            }
        }
        let db = rusqlite::Connection::open(&a.path).unwrap();
        assert_eq!(db.query_row("SELECT count(*) FROM proto_publications WHERE active=1",[],|r|r.get::<_,i64>(0)).unwrap(),0,
            "successful direct revoke requires actual durable publication retirement");
        eprintln!("actual two-daemon revoke after {refused} typed retirement refusals: OK");
        let mut denied=body.clone();denied["request"]=json!("17".repeat(16));
        assert!(matches!(a.store.lock().unwrap().work_router_admit_request(&a.witness,&denied,&now()),Err(Error::Denied)));
        child_a.0.kill().unwrap();child_a.0.wait().unwrap();child_b.0.kill().unwrap();child_b.0.wait().unwrap();
        // Fresh daemon must NOT replay old logical deadlines with a new offset.
        // Even a new epoch is refused until explicit original-receipt recovery.
        let settings: coglet_hub::peering_service::Settings=serde_json::from_value(cfg_a["peering"].clone()).unwrap();
        assert!(coglet_hub::peering_service::Service::open(a._dir.path(),id_a,settings).is_err());
        a._dir.1 = false; b._dir.1 = false;
    }).await.unwrap();
}

#[test]
fn drive_epoch_reuse_and_unknown_peer_refuse_before_work() {
    let n = node(&SecretKey::generate());
    let id = identity(&n);
    let remote = SecretKey::generate().public();
    let (local, other) = (format!("hub:{id}"), format!("hub:{remote}"));
    let pin = PeerLinkPin {
        household: "71".repeat(16),
        local_router: local.clone(),
        remote_router: other.clone(),
        attending: local.clone(),
    };
    n.store.lock().unwrap().peering_pin_link(&pin).unwrap();
    let cfg = config(
        &"53".repeat(16),
        &local,
        &other,
        &pin.household,
        &local,
        json!([]),
    );
    let parse = |value: Value| {
        serde_json::from_value::<coglet_hub::peering_service::Settings>(value).unwrap()
    };
    let mut bad = cfg["peering"].clone();
    bad["drive"]["peers"] = json!({format!("hub:{}",SecretKey::generate().public()):{"receiver_clock_offset":0,"addresses":[]}});
    assert!(coglet_hub::peering_service::Service::open(n._dir.path(), id, parse(bad)).is_err());
    drop(
        coglet_hub::peering_service::Service::open(
            n._dir.path(),
            id,
            parse(cfg["peering"].clone()),
        )
        .unwrap(),
    );
    assert!(
        coglet_hub::peering_service::Service::open(
            n._dir.path(),
            id,
            parse(cfg["peering"].clone())
        )
        .is_err()
    );
    // Independent writer: an audit failure cannot burn an uncommitted epoch.
    let db = rusqlite::Connection::open(&n.path).unwrap();
    db.execute_batch("CREATE TRIGGER reject_service_epoch BEFORE INSERT ON audit WHEN json_extract(NEW.record,'$.method')='work_service.epoch' BEGIN SELECT RAISE(ABORT,'injected epoch audit failure'); END;").unwrap();
    let mut next = cfg["peering"].clone();
    next["drive"]["epoch"] = json!("54".repeat(16));
    assert!(
        coglet_hub::peering_service::Service::open(n._dir.path(), id, parse(next.clone())).is_err()
    );
    assert_eq!(
        db.query_row("SELECT count(*) FROM work_service_epochs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        1
    );
    db.execute_batch("DROP TRIGGER reject_service_epoch")
        .unwrap();
    drop(coglet_hub::peering_service::Service::open(n._dir.path(), id, parse(next)).unwrap());
    assert_eq!(
        db.query_row("SELECT count(*) FROM work_service_epochs", [], |r| r
            .get::<_, i64>(0))
            .unwrap(),
        2
    );
    for sql in [
        "DELETE FROM work_service_epochs",
        "UPDATE work_service_epochs SET epoch='ffffffffffffffffffffffffffffffff'",
        "INSERT OR REPLACE INTO work_service_epochs(epoch) VALUES('53535353535353535353535353535353')",
    ] {
        assert!(db.execute(sql, []).is_err());
    }
}
