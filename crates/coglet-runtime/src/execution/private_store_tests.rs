//! Synthetic product ingress over the existing pinned adapter/WAL path.
use super::*;
use crate::{SurfaceBinding, SurfaceSession, TrustedExtensionCatalog};
use std::sync::{Arc, Mutex};

const SOURCE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
#[cfg(feature = "private-ownership-foundation")]
#[path = "../private_store_publication_seed.rs"]
pub(crate) mod publication_seed;
const STORES: [&str; 13] = [
    "mail.snapshot",
    "health.snapshot",
    "location.snapshot",
    "person.snapshot",
    "media.intent",
    "media.snapshot",
    "people.person_upsert",
    "people.node_owner_binding",
    "people.person_forget",
    "messaging.chat_message",
    "messaging.chat_send",
    "messaging.chat_receipt",
    "messaging.chat_cursor",
];
#[cfg(all(
    test,
    feature = "private-ownership-foundation",
    feature = "native-engine"
))]
#[path = "../private_store_database_tests.rs"]
mod database;
#[path = "../media_private_tests.rs"]
mod media;
#[path = "../people_messaging_private_tests.rs"]
mod people_messaging;
#[path = "../private_store_refusal_tests.rs"]
mod refusal;

fn artifact(kind: &str, single_owner: bool) -> Value {
    let namespace = kind.split_once('.').unwrap().0;
    let uri = format!("https://example.invalid/{namespace}#snapshot");
    json!({"version":1,"namespace":namespace,"entries":{format!("{namespace}.store"):[]},
        "schemas":{uri.clone():"snapshot"},"operations":{kind:{"entry":format!("{namespace}.store"),
        "direction":"event","input":uri,"resources":[],"single_owner":single_owner}},
        "rules":{"snapshot":{"op":"record","fields":[{"name":"value","optional":false,
        "type":{"op":"primitive","name":"tstr"}}]}}})
}
fn pinned(namespace: &str, single_owner: bool) -> TrustedExtensionCatalog {
    let raw = serde_json::to_vec(&artifact(namespace, single_owner)).unwrap();
    TrustedExtensionCatalog::from_pinned_bytes(&raw, &digest(&raw)).unwrap()
}
fn setup(kind: &str) -> Value {
    let cases: Value =
        serde_json::from_str(include_str!("../../../../conformance/abi/cases.json")).unwrap();
    let mut s = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    s["manifest"]["id"] = json!(OWNER);
    s["manifest"]["subscriptions"] = json!([kind, "sensor.tick"]);
    s["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| p.starts_with("/code/"));
    s
}
fn event(kind: &str, seq: u64) -> Value {
    json!({"source":SOURCE,"kind":kind,"seq":seq,
        "logical_time":1200+seq,"payload":{"value":"first"},"correlation_id":"4".repeat(32)})
}
fn link(service: Arc<Mutex<RuntimeService>>, kind: &str, epoch: u64) -> SurfaceSession {
    link_with_artifact(service, kind, epoch, &artifact(kind, true))
}
fn link_with_artifact(
    service: Arc<Mutex<RuntimeService>>,
    kind: &str,
    epoch: u64,
    a: &Value,
) -> SurfaceSession {
    let namespace = kind.split_once('.').unwrap().0;
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(SOURCE.into(), vec![OWNER.into()]).unwrap(),
        service,
    )
    .unwrap();
    for (typ, body) in [
        (
            "hello",
            json!({"surface":SOURCE,"offer":{"versions":["0.1"]},"clock":1000,"correlation_id":"1".repeat(32)}),
        ),
        (
            "capabilities",
            json!({"revision":1,"clock":1000,"entries":[{"name":format!("{namespace}.store"),
            "events":[kind],"reads":[],"actions":[],"exclusive":[],"schemas":{kind:a["operations"][kind]["input"]}}],"correlation_id":"2".repeat(32)}),
        ),
        (
            "grants",
            json!({"epoch":epoch,"entries":[{"coglet":OWNER,"operations":[kind],"resources":[],"expires":100_000_000}],"correlation_id":"3".repeat(32)}),
        ),
    ] {
        assert_eq!(
            session.send(&cbor(&json!({"type":typ,"body":body})).unwrap(), 100),
            0,
            "{typ}"
        );
    }
    session.pop().unwrap();
    session
}
fn open(
    path: &std::path::Path,
    s: &Value,
    namespace: &str,
    single_owner: bool,
) -> Arc<Mutex<RuntimeService>> {
    let mut service =
        RuntimeService::open_with_catalog(path, s, 128, pinned(namespace, single_owner)).unwrap();
    service.test_clock_sample = Some(Arc::new(|| Ok(("store-test-boot".into(), 130))));
    Arc::new(Mutex::new(service))
}
fn send(session: &mut SurfaceSession, e: &Value) -> i32 {
    session.send(&cbor(&json!({"type":"event","body":e})).unwrap(), 130)
}

#[test]
fn private_store_ingress_never_uses_generic_enqueue() {
    for ns in STORES {
        let dir = tempfile::tempdir().unwrap();
        // No provisioned catalog: namespace reservation must still refuse.
        let service = Arc::new(Mutex::new(
            RuntimeService::open(&dir.path().join("wal"), &setup(ns), 128).unwrap(),
        ));
        assert!(
            service.lock().unwrap().enqueue(event(ns, 1)).is_err(),
            "{ns}"
        );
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
    }
}

#[cfg(not(feature = "private-ownership-foundation"))]
#[test]
fn private_store_feature_off_refuses_instead_of_public_fallback() {
    for ns in STORES {
        let dir = tempfile::tempdir().unwrap();
        let service = open(&dir.path().join("wal"), &setup(ns), ns, true);
        let mut session = link(service.clone(), ns, 900);
        assert_ne!(send(&mut session, &event(ns, 1)), 0);
        assert!(service.lock().unwrap().state.private_events.is_empty());
        assert!(service.lock().unwrap().state.surface_sequences.is_empty());
    }
}

#[cfg(feature = "private-ownership-foundation")]
fn provision(service: &Arc<Mutex<RuntimeService>>, ns: &str) {
    service
        .lock()
        .unwrap()
        .private_provision_owner(SOURCE, vec![ns.to_owned()], Default::default())
        .unwrap();
}

#[cfg(feature = "private-ownership-foundation")]
#[test]
fn private_store_exact_owner_admission_and_cumulative_derived_exports() {
    for ns in STORES {
        let dir = tempfile::tempdir().unwrap();
        let s = setup(ns);
        let path = dir.path().join("wal");
        for pin in ["absent", "observer", "wrong-kind"] {
            let d = tempfile::tempdir().unwrap();
            let service = open(&d.path().join("wal"), &s, ns, true);
            match pin {
                "observer" => service
                    .lock()
                    .unwrap()
                    .private_provision_observer(SOURCE, 7)
                    .unwrap(),
                "wrong-kind" => service
                    .lock()
                    .unwrap()
                    .private_provision_owner(
                        SOURCE,
                        vec![format!("{}.other", ns.split_once('.').unwrap().0)],
                        Default::default(),
                    )
                    .unwrap(),
                _ => (),
            }
            let mut session = link(service.clone(), ns, 900);
            assert_ne!(send(&mut session, &event(ns, 1)), 0, "{ns}/{pin}");
            assert!(service.lock().unwrap().state.surface_sequences.is_empty());
        }
        let service = open(&path, &s, ns, true);
        provision(&service, ns);
        let mut session = link(service.clone(), ns, 900);
        assert_eq!(send(&mut session, &event(ns, 1)), 0, "{ns}");
        let mut guard = service.lock().unwrap();
        let saved = guard.store.state().unwrap()["private_events"]
            .as_object()
            .unwrap()
            .values()
            .next()
            .unwrap();
        assert_eq!(saved["epoch"], 900);
        assert_eq!(
            saved["provenance"],
            json!({"source":SOURCE,"owner":OWNER,"ownership_epoch":1,"kind":ns})
        );
        let mut context = s["inputs"].clone();
        context["budgets"] = s["manifest"]["budgets"].clone();
        context["boundary"] = json!([]);
        let mut script = s["guest_script"].clone();
        script["writes"] = json!({"/data/answer":hex::encode(b"derived answer")});
        let result = guard
            .run_next(&context, &mut MockEngine::new(script))
            .unwrap()
            .unwrap();
        assert_eq!(result["journal"]["status"], "committed");
        let step = result["journal"]["step"].as_u64().unwrap();
        let provenance = &guard.state.private_step_provenance[&step];
        assert!(!provenance.tainted);
        assert_eq!(provenance.sources.len(), 1);
        let step_path = format!("@step/{step}");
        for path in [&step_path, &"/data/answer".into()] {
            assert_eq!(
                guard.receiver_read_for("alice", path, 0, 4096).unwrap_err(),
                "permission_denied"
            );
        }
        guard.private_bind_actor(SOURCE, 1, "alice").unwrap();
        guard
            .receiver_read_for("alice", &step_path, 0, 65536)
            .unwrap();
        guard
            .receiver_read_for("alice", "/data/answer", 0, 4096)
            .unwrap();
        assert_eq!(
            guard
                .receiver_read_for("bob", "/data/answer", 0, 4096)
                .unwrap_err(),
            "permission_denied"
        );
        guard.enqueue(json!({"source":"hub:cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc","kind":"sensor.tick","seq":1,"logical_time":2000,"payload":{},"correlation_id":"5".repeat(32)})).unwrap();
        context["trace_id"] = guard.state.runtime.trace_id.clone().unwrap();
        let later = guard
            .run_next(&context, &mut MockEngine::new(s["guest_script"].clone()))
            .unwrap()
            .unwrap();
        assert_eq!(
            guard.state.private_step_provenance[&later["journal"]["step"].as_u64().unwrap()]
                .sources,
            guard.state.private_step_provenance[&step].sources
        );
        guard.private_unbind_actor(SOURCE, "alice").unwrap();
        assert_eq!(
            guard
                .receiver_read_for("alice", "/data/answer", 0, 4096)
                .unwrap_err(),
            "permission_denied"
        );
        drop(guard);
        drop(session);
        drop(service);
        let reopened = open(&path, &s, ns, true);
        let mut g = reopened.lock().unwrap();
        assert!(g.state.private_events.is_empty());
        assert_eq!(g.private_binding(SOURCE).unwrap().epoch, 1);
        assert_eq!(
            g.receiver_read_for("alice", &step_path, 0, 4096)
                .unwrap_err(),
            "permission_denied"
        );
        g.private_bind_actor(SOURCE, 1, "alice").unwrap();
        g.receiver_read_for("alice", &step_path, 0, 65536).unwrap();
        g.state.private_bindings.get_mut(SOURCE).unwrap().epoch = 2;
        assert_eq!(
            g.receiver_read_for("alice", &step_path, 0, 4096)
                .unwrap_err(),
            "permission_denied"
        );
    }
}
