use super::*;

#[test]
fn private_store_unleased_legacy_events_are_never_deliverable() {
    for ns in STORES {
        for source in [
            SOURCE,
            "hub:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc",
        ] {
            let dir = tempfile::tempdir().unwrap();
            let service = open(&dir.path().join("wal"), &setup(ns), ns, true);
            let mut g = service.lock().unwrap();
            let mut e = event(ns, 1);
            e["source"] = json!(source);
            // Model legacy queue custody, not a supported ingress API.
            g.state.router.enqueue(e).unwrap();
            g.expire_private_events(130).unwrap();
            assert!(g.state.router.entries().next().is_none(), "{ns}/{source}");
        }
    }
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn private_store_unknown_file_origin_stays_tainted_and_unexportable() {
    for ns in STORES {
        let dir = tempfile::tempdir().unwrap();
        let mut s = setup(ns);
        s["initial_files"]["/data/imported"] = json!(hex::encode("unclassified bytes"));
        let service = open(&dir.path().join("wal"), &s, ns, true);
        provision(&service, ns);
        let mut session = link(service.clone(), ns, 900);
        assert_eq!(send(&mut session, &event(ns, 1)), 0);
        let mut g = service.lock().unwrap();
        let mut context = s["inputs"].clone();
        context["budgets"] = s["manifest"]["budgets"].clone();
        context["boundary"] = json!([]);
        let result = g
            .run_next(&context, &mut MockEngine::new(s["guest_script"].clone()))
            .unwrap()
            .unwrap();
        let step = result["journal"]["step"].as_u64().unwrap();
        assert!(g.state.private_step_provenance[&step].tainted);
        assert_eq!(g.state.private_step_provenance[&step].sources.len(), 1);
        g.private_bind_actor(SOURCE, 1, "alice").unwrap();
        assert_eq!(
            g.receiver_read_for("alice", &format!("@step/{step}"), 0, 65536)
                .unwrap_err(),
            "permission_denied"
        );
        assert_eq!(
            g.receiver_read_for("alice", "/data/imported", 0, 4096)
                .unwrap_err(),
            "permission_denied"
        );
    }
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn private_store_lease_delivery_and_recovered_metadata_require_exact_current_binding() {
    for ns in STORES {
        let dir = tempfile::tempdir().unwrap();
        let service = open(&dir.path().join("wal"), &setup(ns), ns, true);
        provision(&service, ns);
        let mut session = link(service.clone(), ns, 900);
        assert_eq!(send(&mut session, &event(ns, 1)), 0);
        let mut g = service.lock().unwrap();
        let original = g.state.clone();
        for field in ["source", "owner", "kind", "ownership_epoch"] {
            let mut state = serde_json::to_value(&original).unwrap();
            let lease = state["private_events"]
                .as_object_mut()
                .unwrap()
                .values_mut()
                .next()
                .unwrap();
            lease["provenance"][field] = if field == "ownership_epoch" {
                json!(0)
            } else {
                json!("foreign")
            };
            let changed: ServiceState = serde_json::from_value(state).unwrap();
            assert!(
                RuntimeService::validate_private_events(&changed).is_err(),
                "{ns}/{field}"
            );
        }
        g.state.private_bindings.get_mut(SOURCE).unwrap().epoch = 2;
        g.expire_private_events(130).unwrap();
        assert!(g.state.private_events.is_empty());
        assert!(g.state.router.entries().next().is_none());
    }
}
