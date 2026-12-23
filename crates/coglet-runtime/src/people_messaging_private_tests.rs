//! Release-pinned BB payloads through the actual receiver, not permissive test schemas.
use super::*;

fn catalogs() -> Vec<(&'static [u8], &'static str)> {
    vec![
        (
            include_bytes!("../../../spec/products/babybear/people.catalog.v1.json"),
            include_str!("../../../spec/products/babybear/people.catalog.v1.sha256").trim(),
        ),
        (
            include_bytes!("../../../spec/products/babybear/messaging.catalog.v1.json"),
            include_str!("../../../spec/products/babybear/messaging.catalog.v1.sha256").trim(),
        ),
    ]
}

fn payload(kind: &str) -> Value {
    match kind {
        "people.person_upsert" => json!({"person_id":"p1","display_name":"Example","active":true}),
        "people.node_owner_binding" => {
            json!({"node_id":"n1","person_id":"p1","owner_epoch":99,"source_epoch":77})
        }
        "people.person_forget" => json!({"person_id":"p1","requester_id":"p2"}),
        "messaging.chat_message" => {
            json!({"network":"phone","conversation_id":"c1","message_id":"m1","sender_id":"p1","text":"hello","received_ms":0})
        }
        "messaging.chat_send" => {
            json!({"network":"phone","conversation_id":"c1","request_id":"1".repeat(32),"text":"hello"})
        }
        "messaging.chat_receipt" => json!({"request_id":"1".repeat(32),"delivered":false}),
        "messaging.chat_cursor" => {
            json!({"network":"phone","conversation_id":"c1","cursor":"m1","updated_ms":0})
        }
        _ => panic!("unexpected kind"),
    }
}

#[test]
fn people_messaging_catalog_pins_closed_schemas_and_composes() {
    let units: Vec<_> = catalogs()
        .iter()
        .map(|(raw, pin)| {
            assert!(TrustedExtensionCatalog::from_pinned_bytes(raw, &"0".repeat(64)).is_err());
            TrustedExtensionCatalog::from_pinned_bytes(raw, pin).unwrap()
        })
        .collect();
    let catalog = TrustedExtensionCatalog::compose(units).unwrap();
    for kind in &STORES[6..] {
        assert!(catalog.single_owner(kind));
        assert!(catalog.operation_pin(kind).is_some());
        catalog.check(kind, "event", false, &payload(kind)).unwrap();
        if matches!(*kind, "messaging.chat_send" | "messaging.chat_receipt") {
            let mut bad = payload(kind);
            bad["request_id"] = json!(format!("{}\n", "1".repeat(32)));
            assert!(
                catalog.check(kind, "event", false, &bad).is_err(),
                "newline {kind}"
            );
        }
        let mut bad = payload(kind);
        bad["owner"] = json!(OWNER);
        assert!(catalog.check(kind, "event", false, &bad).is_err(), "{kind}");
        for key in payload(kind).as_object().unwrap().keys() {
            let mut bad = payload(kind);
            bad[key] = json!([]);
            assert!(
                catalog.check(kind, "event", false, &bad).is_err(),
                "{kind}/{key}"
            );
        }
    }
}

#[test]
fn people_messaging_network_accepts_ring_and_stays_closed() {
    let units = catalogs()
        .iter()
        .map(|(raw, pin)| TrustedExtensionCatalog::from_pinned_bytes(raw, pin).unwrap())
        .collect();
    let catalog = TrustedExtensionCatalog::compose(units).unwrap();
    let kind = "messaging.chat_message";
    for (network, accepted) in [("ring", true), ("Ring", false), ("pebble", false)] {
        let mut message = payload(kind);
        message["network"] = json!(network);
        assert_eq!(
            catalog.check(kind, "event", false, &message).is_ok(),
            accepted,
            "{network}"
        );
    }
}

#[test]
fn people_messaging_unknown_reserved_kinds_cannot_fall_back_public() {
    // Reserve whole prefixes, not just the seven currently pinned operations.
    for kind in [
        "people.future",
        "messaging.phone_future",
        "messaging.chat_future",
    ] {
        let d = tempfile::tempdir().unwrap();
        let mut service = RuntimeService::open(&d.path().join("wal"), &setup(kind), 128).unwrap();
        assert!(service.enqueue(event(kind, 1)).is_err(), "{kind}");
        assert!(service.state.router.entries().next().is_none());
    }
}

#[test]
fn people_messaging_pinned_receiver_requires_provision_and_retains_wal_provenance() {
    for (raw, pin) in catalogs() {
        let a: Value = serde_json::from_slice(raw).unwrap();
        for kind in a["operations"].as_object().unwrap().keys() {
            let d = tempfile::tempdir().unwrap();
            let path = d.path().join("wal");
            let s = setup(kind);
            let mut g = RuntimeService::open_with_catalog(
                &path,
                &s,
                128,
                TrustedExtensionCatalog::from_pinned_bytes(raw, pin).unwrap(),
            )
            .unwrap();
            g.test_clock_sample = Some(Arc::new(|| Ok(("store-test-boot".into(), 130))));
            let service = Arc::new(Mutex::new(g));
            let mut session = link_with_artifact(service.clone(), kind, 900, &a);
            let mut e = event(kind, 1);
            e["payload"] = payload(kind);
            assert_ne!(send(&mut session, &e), 0, "unprovisioned {kind}");
            assert!(service.lock().unwrap().state.surface_sequences.is_empty());
            assert!(
                service
                    .lock()
                    .unwrap()
                    .state
                    .router
                    .entries()
                    .next()
                    .is_none()
            );
            #[cfg(feature = "private-ownership-foundation")]
            {
                provision(&service, kind);
                // Protocol errors close a link; reconnect with a fresh adapter epoch.
                drop(session);
                let mut session = link_with_artifact(service.clone(), kind, 901, &a);
                let mut bad = e.clone();
                bad["payload"]["owner"] = json!(OWNER);
                assert_ne!(send(&mut session, &bad), 0, "schema {kind}");
                assert!(service.lock().unwrap().state.surface_sequences.is_empty());
                drop(session);
                let mut session = link_with_artifact(service.clone(), kind, 902, &a);
                assert_eq!(send(&mut session, &e), 0, "{kind}");
                let mut g = service.lock().unwrap();
                let saved = g.store.state().unwrap()["private_events"]
                    .as_object()
                    .unwrap()
                    .values()
                    .next()
                    .unwrap();
                assert_eq!(
                    saved["provenance"],
                    json!({"source":SOURCE,"owner":OWNER,"ownership_epoch":1,"kind":kind})
                );
                // Execute the real admitted payload; retain cumulative provenance on the original WAL.
                let mut context = s["inputs"].clone();
                context["budgets"] = s["manifest"]["budgets"].clone();
                context["boundary"] = json!([]);
                let r = g
                    .run_next(&context, &mut MockEngine::new(s["guest_script"].clone()))
                    .unwrap()
                    .unwrap();
                let step = r["journal"]["step"].as_u64().unwrap();
                let provenance = g.state.private_step_provenance[&step].clone();
                assert_eq!(provenance.sources.len(), 1);
                drop(g);
                drop(session);
                drop(service);
                let reopened = RuntimeService::open_with_catalog(
                    &path,
                    &s,
                    128,
                    TrustedExtensionCatalog::from_pinned_bytes(raw, pin).unwrap(),
                )
                .unwrap();
                assert_eq!(
                    reopened.state.private_step_provenance[&step].sources,
                    provenance.sources
                );
                assert_eq!(reopened.private_binding(SOURCE).unwrap().epoch, 1);
            }
        }
    }
}
