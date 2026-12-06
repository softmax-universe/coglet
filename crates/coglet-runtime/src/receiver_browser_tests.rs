//! Queued generic remote work cannot escape a later browser-owned code switch.
use super::*;

#[test]
fn incoming_action_browser_fence_rechecked_at_prepare_and_publication() {
    let dir = tempfile::tempdir().unwrap();
    let setup = setup();
    let mut service = service(&dir.path().join("s"), &setup, 8);
    service.managed_start().unwrap();
    let first = incoming(&setup, 1);
    let second = incoming(&setup, 2);
    service.receiver_action_admit(&first, (1, 1)).unwrap();
    service.receiver_action_admit(&second, (1, 1)).unwrap();
    let owner = setup["manifest"]["id"].as_str().unwrap();
    let surface = format!("surface:{}", "b".repeat(64));
    let mut session = crate::SurfaceSession::new(
        crate::SurfaceBinding::new(surface.clone(), vec![owner.into()]).unwrap(),
    );
    for (kind, body) in [
        (
            "hello",
            json!({"surface":surface,"offer":{"versions":["0.1"]},"clock":0,"correlation_id":"a".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":0,"entries":[{"name":"expression.control","events":[],"reads":[],"actions":["expression.set_expression"],"exclusive":["display.face"],"schemas":{"expression.set_expression":"https://coglet.dev/spec/messages/expression.schema.json#/$defs/set-expression"}}],"correlation_id":"b".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":1,"entries":[{"coglet":owner,"operations":["expression.set_expression"],"resources":["display.face"],"expires":60_000_000}],"correlation_id":"c".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), 0),
            0
        );
    }
    let first_id = first["correlation_id"].as_str().unwrap();
    let second_id = second["correlation_id"].as_str().unwrap();
    let (_, raw) = service
        .next_receiver_action(&session, 0, first_id)
        .unwrap()
        .unwrap();
    service
        .receiver_action_publication(&session, &raw, &first)
        .unwrap();
    // Component state transition only, not a signed code-install qualification.
    let mut files = service.state.runtime.files.files().clone();
    files.insert("/code/browser-work/config.json".into(), hex::encode(b"{}"));
    service.state.runtime.files = crate::Snapshot::new(files).unwrap();
    assert!(
        service
            .next_receiver_action(&session, 0, second_id)
            .unwrap()
            .is_none()
    );
    assert_eq!(
        service
            .receiver_action_publication(&session, &raw, &first)
            .unwrap_err(),
        "unavailable"
    );
}
