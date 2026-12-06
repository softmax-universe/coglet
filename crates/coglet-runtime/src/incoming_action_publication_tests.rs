//! Component proof of incoming-action cutoff at the real final socket writer.
use super::*;
use serde_json::json;
use std::io::Read;

#[test]
fn incoming_action_local_grant_expiry_fences_a_prepared_publication_wait() {
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    setup["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let dir = tempfile::tempdir().unwrap();
    let mut service = crate::RuntimeService::open(&dir.path().join("s"), &setup, 8).unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    service.managed_start().unwrap();
    let coglet = setup["manifest"]["id"].as_str().unwrap();
    let surface = format!("surface:{}", "b".repeat(64));
    let mut session = crate::SurfaceSession::new(
        crate::SurfaceBinding::new(surface.clone(), vec![coglet.into()]).unwrap(),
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
            json!({"epoch":1,"entries":[{"coglet":coglet,"operations":["expression.set_expression"],"resources":["display.face"],"expires":1_000_000}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&crate::cbor(&json!({"type":kind,"body":body})).unwrap(), 0),
            0
        );
    }
    let operation = "4".repeat(32);
    let request = json!({"method":"hub.actions","target":coglet,"correlation_id":operation,
        "timeout_ms":5000,"context":{"actor":format!("hub:{}","a".repeat(64))},"params":{"action":{
        "id":"5".repeat(32),"coglet":coglet,"capability":"expression.set_expression",
        "args":{"expression":"happy","intensity":500,"duration_ms":10},"deadline":30_000_000,"correlation_id":"6".repeat(32)}}});
    assert!(
        service
            .receiver_action_admit(&request, (1, 1))
            .unwrap()
            .is_none()
    );
    let (_, raw) = service
        .next_receiver_action(&session, 0, &operation)
        .unwrap()
        .unwrap();
    let cutoff = service
        .receiver_action_publication(&session, &raw, &request)
        .unwrap();
    assert!(
        cutoff.duration_since(std::time::Instant::now()) <= Duration::from_secs(1),
        "must use earlier local grant, not 30s action deadline"
    );
    let gate = OutputGate::new_closed();
    gate.enable().unwrap();
    let (mut writer, mut reader) = std::os::unix::net::UnixStream::pair().unwrap();
    let held = gate.publication.lock().unwrap();
    let other = gate.clone();
    let (done, observed) = std::sync::mpsc::channel();
    let retained_raw = raw.clone();
    let worker = std::thread::spawn(move || {
        let mut frame = (raw.len() as u32).to_be_bytes().to_vec();
        frame.extend(raw);
        let result = other.send_before(&mut writer, &frame, Some(cutoff));
        done.send(result).unwrap();
    });
    assert!(
        observed.recv_timeout(Duration::from_millis(20)).is_err(),
        "writer waits on real publication custody"
    );
    std::thread::sleep(
        cutoff.saturating_duration_since(std::time::Instant::now()) + Duration::from_millis(2),
    );
    drop(held);
    assert!(
        observed
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap_err()
            .contains("deadline expired")
    );
    worker.join().unwrap();
    assert_eq!(
        reader.read(&mut [0; 4]).unwrap(),
        0,
        "expired local grant exposed act bytes"
    );
    assert!(
        service
            .receiver_action_publication(&session, &retained_raw, &request)
            .unwrap_err()
            .contains("grant")
    );
}
