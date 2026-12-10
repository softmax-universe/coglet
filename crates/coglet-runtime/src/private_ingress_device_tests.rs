// Included in the signed-install DeviceHandler fixture.
#[tokio::test]
async fn trusted_local_handler_admits_original_and_revoke_is_inert() {
    use crate::{SurfaceBinding, SurfaceSession};
    let hub = key(1);
    let target = coglet(10);
    let host = Host::new(&hub, 2, &[(target.clone(), 9)]);
    host.h()
        .provision_private_owner(
            &target,
            &source(),
            kinds(&["speech.start"]),
            actors(&["alice"]),
        )
        .await
        .unwrap();
    let service = host.h().share_service(&target).unwrap();
    // Establish the receiver's durable microsecond epoch, then negotiate far
    // beyond the handler fixture's Unix-seconds clock (10). Mixing the clocks
    // would now deterministically fail the session rollback check.
    {
        let mut runtime = service.lock().unwrap();
        runtime.test_set_clock_sample(Arc::new(|| Ok(("ingress-boot".into(), 1_000_000))));
        runtime.supervised_now().unwrap();
        runtime.test_set_clock_sample(Arc::new(|| Ok(("ingress-boot".into(), 9_000_000))));
    }
    let negotiated_now = service.lock().unwrap().supervised_now().unwrap();
    assert!(negotiated_now > 10);
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(source(), vec![target.clone()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    let schema = "https://coglet.dev/spec/messages/speech.schema.json#/$defs/speech-start";
    for (kind, body) in [
        (
            "hello",
            json!({"surface":source(),"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":[{"name":"speech.control","events":["speech.start"],"reads":[],"actions":[],"exclusive":["audio.mic","audio.speaker"],"schemas":{"speech.start":schema}}],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":7,"entries":[{"coglet":target,"operations":["speech.start"],"resources":["audio.mic","audio.speaker"],"expires":100_000_000}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&crate::cbor(&json!({"type":kind,"body":body})).unwrap(), negotiated_now),
            0,
            "{kind}"
        );
    }
    let original = json!({"source":source(),"seq":1,"logical_time":1001,"kind":"speech.start","payload":{"utterance":"4".repeat(32),"position_ms":0},"correlation_id":"5".repeat(32)});
    let context = session
        .private_ingress_context("person", "node", "peer", "alice", 1, "original", &original)
        .unwrap();
    let receipt = host
        .h()
        .admit_private_ingress(&target, &session, context)
        .unwrap();
    assert_eq!(receipt.event, original);
    assert_eq!(
        service.lock().unwrap().private_ingress_receipt("original"),
        Some(receipt)
    );
    let mut second = original.clone();
    second["seq"] = json!(2);
    second["logical_time"] = json!(1002);
    let context = session
        .private_ingress_context("person", "node", "peer", "alice", 1, "revoked", &second)
        .unwrap();
    host.h()
        .unbind_private_actor(&target, &source(), "alice")
        .await
        .unwrap();
    let before = service.lock().unwrap().queued();
    assert!(
        host.h()
            .admit_private_ingress(&target, &session, context)
            .is_err()
    );
    assert_eq!(service.lock().unwrap().queued(), before);
    assert!(
        service
            .lock()
            .unwrap()
            .private_ingress_receipt("revoked")
            .is_none()
    );
}
