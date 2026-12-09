//! Pinned non-speech ingress plus committed MockEngine history, not native proof.
use super::*;

pub(crate) fn store_catalog_pin() -> crate::TrustedExtensionCatalogPin {
    let json = serde_json::to_string(&artifact("mail.snapshot", true)).unwrap();
    crate::TrustedExtensionCatalogPin {
        sha256: digest(json.as_bytes()),
        json,
        additional: vec![],
    }
}

pub(crate) fn seed_store_history(
    wal: &std::path::Path,
    owner: &str,
    install: impl FnOnce(&mut RuntimeService) -> Value,
    script: Value,
    private: bool,
) -> (String, u64) {
    let kind = "mail.snapshot";
    let mut s = setup(kind);
    s["manifest"]["id"] = json!(owner);
    s["guest_script"] = script.clone();
    // Derive the signed fixture request using a separate scratch service; the
    // original tested WAL starts with its real atomic managed bootstrap frame.
    let scratch = tempfile::tempdir().unwrap();
    let draft = open(&scratch.path().join("draft.wal"), &s, kind, true);
    let request = install(&mut draft.lock().unwrap());
    drop(draft);
    let scope = ReceiptScope {
        actor: format!("hub:{}", request["router"].as_str().unwrap()),
        ticket: None,
        method: "hub.install".into(),
    };
    let mut runtime = RuntimeService::open_for_install_with_catalog(
        wal,
        &s,
        128,
        pinned(kind, true),
        (&request, &"f".repeat(32), &scope),
        None,
        &|| Ok(10),
    )
    .unwrap();
    runtime.managed_start().unwrap();
    runtime.test_clock_sample = Some(Arc::new(|| Ok(("store-test-boot".into(), 130))));
    let service = Arc::new(Mutex::new(runtime));
    if private {
        let mut guard = service.lock().unwrap();
        guard
            .private_provision_owner(SOURCE, vec![kind.into()], Default::default())
            .unwrap();
    }
    let mut retained_session = None;
    if private {
        let mut session = SurfaceSession::with_service(
            SurfaceBinding::new(SOURCE.into(), vec![owner.into()]).unwrap(),
            service.clone(),
        )
        .unwrap();
        for (typ, body) in [
            (
                "hello",
                json!({"surface":SOURCE,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
            ),
            (
                "capabilities",
                json!({"revision":1,"clock":1000,"entries":[{"name":"mail.store","events":[kind],"reads":[],"actions":[],"exclusive":[],"schemas":{kind:artifact(kind,true)["operations"][kind]["input"]}}],"correlation_id":"2".repeat(32)}),
            ),
            (
                "grants",
                json!({"epoch":900,"entries":[{"coglet":owner,"operations":[kind],"resources":[],"expires":100_000_000}],"correlation_id":"3".repeat(32)}),
            ),
        ] {
            assert_eq!(
                session.send(&cbor(&json!({"type":typ,"body":body})).unwrap(), 100),
                0,
                "{typ}"
            );
        }
        session.pop().unwrap();
        assert_eq!(send(&mut session, &event(kind, 1)), 0);
        retained_session = Some(session);
    } else {
        let mut ordinary = event(kind, 1);
        ordinary["kind"] = json!("sensor.tick");
        service.lock().unwrap().enqueue(ordinary).unwrap();
    }
    let mut context = s["inputs"].clone();
    context["budgets"] = s["manifest"]["budgets"].clone();
    context["boundary"] = json!([]);
    let result = service
        .lock()
        .unwrap()
        .run_next(&context, &mut MockEngine::new(script))
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    drop(retained_session);
    (SOURCE.into(), result["journal"]["step"].as_u64().unwrap())
}
