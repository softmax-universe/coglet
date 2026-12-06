//! Real Authority + incoming driver + held final socket publication custody.
//! Trusted component setup, not a replacement for the encrypted listener tests.
use super::*;
use std::{
    io::Read,
    sync::atomic::{AtomicU64, Ordering},
    time::Duration,
};

fn publication_case(cut: &str) {
    let root = tempfile::tempdir().unwrap();
    let hub = iroh::SecretKey::from_bytes(&[71; 32]).public();
    let device = iroh::SecretKey::from_bytes(&[72; 32]).public();
    let key = iroh::SecretKey::from_bytes(&[73; 32]);
    let target = format!("coglet:{}", key.public());
    let actor = format!("hub:{hub}");
    let clock = Arc::new(AtomicU64::new(10));
    let authority = Authority::open(root.path().join("authority.sqlite")).unwrap();
    authority.open_window(Duration::from_secs(30)).unwrap();
    let grant = Grant {
        method: "hub.actions".into(),
        target: Some(target.clone()),
        expires: if cut == "grant" { 11 } else { 1000 },
        generation: 7,
    };
    let invite = authority
        .issue_invite(hub, Duration::from_secs(30), vec![grant.clone()])
        .unwrap();
    authority.enroll(hub, Some(&invite)).unwrap();
    let mut scope_grant = grant.clone();
    scope_grant.expires = if cut == "scope" { 11 } else { 1000 };
    authority
        .provision_scope(
            hub,
            &Scope {
                actor: actor.clone(),
                ticket: None,
            },
            &scope_grant,
        )
        .unwrap();
    let statement = json!({"purpose":"delegation","hub":hub.to_string(),"device":device.to_string(),
        "coglet":target,"generation":9,"expires":if cut == "delegation" {11} else {1000},"methods":["hub.actions"]});
    let proof = json!({"statement":statement,"signer":key.public().to_string(),
        "signature":hex::encode(key.sign(&coglet_proto::signing::preimage("delegation", &statement).unwrap()).to_bytes())});
    authority
        .accept_delegation(hub, device, &target, &proof, || Some(10))
        .unwrap();
    let kill = root.path().join("kill.json");
    std::fs::write(&kill, br#"{"latched":false}"#).unwrap();
    let handler = DeviceHandler::new(DeviceConfig {
        hub, device, wal_root: root.path().join("wal"), quarantine: root.path().join("quarantine"),
        catalog: json!([]), grants: json!({"coglet":target,"operations":["expression.set_expression"],"resources":["display.face"]}),
        kill_switch: Some(kill.clone()), targets: BTreeMap::from([(target.clone(), serde_json::from_value(json!({
            "grant_generation":7,"delegation_generation":9
        })).unwrap())]), adapter: None, profile: None,
    }, authority, root.path().join("unused-validator"), {
        let clock = clock.clone(); Arc::new(move || Some(clock.load(Ordering::SeqCst)))
    }).unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["manifest"]["id"] = json!(target);
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let mut service = RuntimeService::open(&root.path().join("test.wal"), &setup, 8).unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    service.managed_start().unwrap();
    let surface = format!("surface:{}", "b".repeat(64));
    let mut session = crate::SurfaceSession::new(
        crate::SurfaceBinding::new(surface.clone(), vec![target.clone()]).unwrap(),
    );
    for (kind, body) in [
        (
            "hello",
            json!({"surface":surface,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":0,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":1,"entries":[{"coglet":target,"operations":["expression.set_expression"],"resources":["display.face"],"expires":60_000_000}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&crate::cbor(&json!({"type":kind,"body":body})).unwrap(), 0),
            0
        );
    }
    let operation = "4".repeat(32);
    let request = json!({"method":"hub.actions","target":target,"correlation_id":operation,
        "timeout_ms":5000,"context":{"actor":actor},"params":{"action":{
        "id":"5".repeat(32),"coglet":target,"capability":"expression.set_expression",
        "args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":30_000_000,"correlation_id":"6".repeat(32)}}});
    assert!(
        service
            .receiver_action_admit(&request, (7, 9))
            .unwrap()
            .is_none()
    );
    let (_, raw) = service
        .next_receiver_action(&session, 0, &operation)
        .unwrap()
        .unwrap();
    let service = Arc::new(Mutex::new(service));
    let driver = Driver {
        handler: Arc::downgrade(&handler.inner),
        service: Arc::downgrade(&service),
        coglet: target,
    };
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    let held = gate.hold_publication();
    let other = gate.clone();
    let (mut writer, mut reader) = std::os::unix::net::UnixStream::pair().unwrap();
    let (entered, waiting) = std::sync::mpsc::channel();
    let worker = std::thread::spawn(move || {
        driver.publish(&session, &raw, &mut |cutoff, check| {
            entered.send(()).unwrap();
            let mut frame = (raw.len() as u32).to_be_bytes().to_vec();
            frame.extend_from_slice(&raw);
            crate::native_mcp::Publication::Managed(&other).send_incoming_action(
                &mut writer,
                &frame,
                Some(cutoff),
                check,
            )
        })
    });
    // This barrier is after all entry checks, in the production send callback;
    // the gate is still held, so no final check or exposure is possible yet.
    waiting.recv_timeout(Duration::from_secs(5)).unwrap();
    if cut == "kill" {
        std::fs::write(&kill, br#"{"latched":true}"#).unwrap();
    } else if cut != "control" {
        clock.store(11, Ordering::SeqCst);
    }
    drop(held);
    let result = worker.join().unwrap();
    if cut == "control" {
        assert_eq!(result, Ok(true));
        assert!(reader.read(&mut [0; 4]).unwrap() > 0);
    } else {
        assert_eq!(result, Err("permission_denied".into()), "{cut}");
        assert_eq!(
            reader.read(&mut [0; 4]).unwrap(),
            0,
            "{cut} exposed act bytes"
        );
    }
    assert!(
        gate.is_open(),
        "per-action refusal does not revoke other owners"
    );
    // Keep strong owners alive through publication; the test is not a stale
    // weak-driver refusal and does not wait for a real wall-time lease timeout.
    drop((handler, service));
}

#[tokio::test]
async fn incoming_action_router_grant_expiry_during_publication_wait() {
    publication_case("grant");
}
#[tokio::test]
async fn incoming_action_router_scope_expiry_during_publication_wait() {
    publication_case("scope");
}
#[tokio::test]
async fn incoming_action_delegation_expiry_during_publication_wait() {
    publication_case("delegation");
}
#[tokio::test]
async fn incoming_action_kill_latched_during_publication_wait() {
    publication_case("kill");
}
#[tokio::test]
async fn incoming_action_authorized_publication_wait_positive_control() {
    publication_case("control");
}
