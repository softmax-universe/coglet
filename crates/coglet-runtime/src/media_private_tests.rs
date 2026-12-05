//! Media-specific negatives supplement the exact-kind shared ingress matrix.
use super::*;

#[cfg(feature = "private-ownership-foundation")]
const MEDIA: [&str; 2] = ["media.intent", "media.snapshot"];

#[test]
fn media_private_hub_inbox_cannot_supply_surface_provenance() {
    for kind in STORES {
        let dir = tempfile::tempdir().unwrap();
        let s = setup(kind);
        let mut service = RuntimeService::open(&dir.path().join("wal"), &s, 128).unwrap();
        let source = format!("hub:{}", "c".repeat(64));
        let mut e = event(kind, 1);
        e["source"] = json!(source);
        let request = json!({"method":"hub.inbox","target":OWNER,"correlation_id":"6".repeat(32),
            "timeout_ms":5000,"params":{"actor":source,"message":{"id":"7".repeat(32),
            "sender":source,"event":e}}});
        assert_eq!(
            service.receiver_admit(&request).unwrap_err(),
            "permission_denied",
            "{kind}"
        );
        assert_eq!(service.receiver_pending_len(), 0);
        let receiver = serde_json::to_value(&service.state.receiver).unwrap();
        assert!(receiver["operations"].as_object().unwrap().is_empty());
        assert!(receiver["messages"].as_object().unwrap().is_empty());
        assert!(service.state.router.entries().next().is_none());
        let mut public = request.clone();
        public["params"]["message"]["event"]["kind"] = json!("babybear.media_intent");
        assert_eq!(service.receiver_admit(&public).unwrap()["state"], "queued");
        assert!(service.state.private_events.is_empty());
    }
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn media_private_receiver_rejects_wrong_source_target_schema_and_adapter_authority() {
    for kind in MEDIA {
        for fault in [
            "source",
            "target",
            "schema",
            "kind",
            "stale-adapter",
            "expired",
            "revoked",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let mut s = setup(kind);
            if fault == "target" {
                s["manifest"]["id"] = json!(format!("coglet:{}", "d".repeat(64)));
            }
            let service = open(&dir.path().join("wal"), &s, kind, true);
            provision(&service, kind);
            let mut session = link(service.clone(), kind, 900);
            let mut e = event(kind, 1);
            match fault {
                "source" => e["source"] = json!(format!("surface:{}", "e".repeat(64))),
                "schema" => e["payload"]["owner"] = json!(OWNER),
                "kind" => e["kind"] = json!("media.other"),
                "stale-adapter" => service
                    .lock()
                    .unwrap()
                    .record_surface_epoch(SOURCE, 901)
                    .unwrap(),
                "revoked" => {
                    assert_eq!(
                        session.send(
                            &cbor(&json!({"type":"grants","body":{
                        "epoch":901,"entries":[],"correlation_id":"8".repeat(32)}}))
                            .unwrap(),
                            130
                        ),
                        0
                    );
                }
                _ => (),
            }
            let mut guard = service.lock().unwrap();
            // Invoke the production receiver too: Session may reject earlier,
            // but expiry is specifically tested without an inactivity timeout.
            let now = if fault == "expired" { 100_000_001 } else { 130 };
            assert!(
                guard.record_surface_event(&session, &e, now).is_err(),
                "{kind}/{fault}"
            );
            assert!(guard.state.private_events.is_empty());
            assert!(guard.state.surface_sequences.is_empty());
            assert!(guard.state.router.entries().next().is_none());
        }
    }
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn media_private_original_wal_reopen_refuses_foreign_or_reseeded_provenance() {
    for kind in MEDIA {
        for fault in [
            "source",
            "owner",
            "kind",
            "ownership_epoch",
            "missing",
            "reseeded",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("wal");
            let s = setup(kind);
            let service = open(&path, &s, kind, true);
            provision(&service, kind);
            let mut session = link(service.clone(), kind, 900);
            assert_eq!(send(&mut session, &event(kind, 1)), 0);
            let guard = service.lock().unwrap();
            let mut changed = guard.store.state().unwrap().clone();
            let lease = changed["private_events"]
                .as_object_mut()
                .unwrap()
                .values_mut()
                .next()
                .unwrap();
            match fault {
                "missing" => {
                    lease.as_object_mut().unwrap().remove("provenance");
                }
                "reseeded" => {
                    changed["private_bindings"].as_object_mut().unwrap().clear();
                }
                "ownership_epoch" => lease["provenance"][fault] = json!(2),
                _ => lease["provenance"][fault] = json!("foreign"),
            }
            drop(guard);
            // Retire the link before the fault, so its ordinary purge cannot
            // republish healthy metadata over the deliberately corrupt frame.
            drop(session);
            // Commit malformed metadata to the ORIGINAL disposable WAL; this
            // is a recovery negative, never ingress or a copied-WAL oracle.
            service
                .lock()
                .unwrap()
                .store
                .commit(&changed, None)
                .unwrap();
            drop(service);
            let reopened = RuntimeService::open_with_catalog(&path, &s, 128, pinned(kind, true));
            if fault == "missing" {
                let mut g = reopened.unwrap();
                assert!(g.state.private_events.is_empty());
                assert!(g.state.router.entries().next().is_none());
                assert!(
                    g.private_provision_owner(
                        SOURCE,
                        vec!["media.other".into()],
                        Default::default()
                    )
                    .is_err()
                );
            } else {
                assert!(reopened.is_err(), "{kind}/{fault}");
            }
        }
    }
}
