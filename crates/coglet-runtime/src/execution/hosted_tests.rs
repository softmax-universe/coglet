use super::*;
use crate::TrustedExtensionCatalog;

const RAW: &str = include_str!("../../examples/trusted-extension-catalog.json");
const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

fn catalog() -> TrustedExtensionCatalog {
    TrustedExtensionCatalog::from_pinned_bytes(RAW.as_bytes(), &digest(RAW.as_bytes())).unwrap()
}

/// Fixture manifest owned by `OWNER`, subscribed to the catalog observation,
/// with `game.move` requested as a capability so the mock guest may emit it.
fn setup() -> Value {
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
    s["manifest"]["subscriptions"] = json!(["game.observation", "sensor.tick"]);
    s["manifest"]["required_capabilities"] = json!(["game.move"]);
    s["manifest"]["exclusive_outputs"] = json!([]);
    s["inputs"]["coglet"] = json!(OWNER);
    s
}

fn open(path: &Path) -> RuntimeService {
    RuntimeService::open_with_catalog(path, &setup(), 128, catalog()).unwrap()
}

fn source() -> String {
    hosted_surface(OWNER)
}

fn observation(seq: u64) -> Value {
    json!({"source":source(),"kind":"game.observation","seq":seq,"logical_time":1000 + seq,
        "payload":{"query_id":"6".repeat(32),"operation":"game.state","args":{},
            "value":{"paused":false},"revision":1,"world_generation":1,"grant_epoch":1},
        "correlation_id":format!("{seq:032x}")})
}

fn context(setup: &Value, grants: Value) -> Value {
    let mut c = setup["inputs"].clone();
    c["grants"] = grants;
    c["boundary"] = json!([]);
    c["logical_time"] = json!(2000);
    c
}

/// Mock guest that emits one `game.move` action, then commits.
fn emitting(setup: &Value, capability: &str, id: &str) -> MockEngine {
    let mut script = setup["guest_script"].clone();
    script["calls"] = json!([{"op":"emit","argument":{"coglet":OWNER,"id":id,
        "capability":capability,"args":{"tile":7},"deadline":50_000_000,
        "correlation_id":id},"result":0}]);
    MockEngine::new(script)
}

const ACTION: &str = "4444444444444444444444444444444a";

/// Deliver one catalog event and run one hosted step that emits `capability`.
fn drive(service: &mut RuntimeService, capability: &str, grants: Value) -> Result<Option<Value>> {
    let setup = setup();
    service.deliver_event(&observation(1))?;
    let mut engine = emitting(&setup, capability, ACTION);
    service.step_hosted(&context(&setup, grants), &mut engine)
}

#[test]
fn hosted_refuses_non_catalog_and_reserved_events_without_state_change() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    let before = serde_json::to_value(&service.state).unwrap();
    let mut bad = vec![];
    // Built-in subscription: real kind, but not an extension operation.
    let mut tick = observation(1);
    tick["kind"] = json!("sensor.tick");
    tick["payload"] = json!({});
    bad.push(("built-in", tick));
    // Unknown namespace operation.
    let mut unknown = observation(1);
    unknown["kind"] = json!("other.thing");
    bad.push(("unknown", unknown));
    // Same namespace, but an operation the catalog does not define.
    let mut sibling = observation(1);
    sibling["kind"] = json!("game.absent");
    bad.push(("absent", sibling));
    // Catalog read/action used as an event: direction mismatch.
    for kind in ["game.state", "game.move"] {
        let mut wrong = observation(1);
        wrong["kind"] = json!(kind);
        bad.push(("direction", wrong));
    }
    // Reserved runtime / receipt / private-store namespaces.
    for kind in [
        "runtime.inbox",
        "action.outcome",
        "llm.reply",
        "mail.snapshot",
        // Private speech observations need the surface ownership
        // classification and are never hosted-deliverable.
        "speech.end",
    ] {
        let mut reserved = observation(1);
        reserved["kind"] = json!(kind);
        bad.push(("reserved", reserved));
    }
    // Impersonated source, never the hosted identity.
    let mut spoof = observation(1);
    spoof["source"] = json!(format!("surface:{}", "d".repeat(64)));
    bad.push(("spoofed-source", spoof));
    // Payload that violates the pinned schema, and a sibling payload.
    let mut schema = observation(1);
    schema["payload"]["value"] = json!({"count":2});
    bad.push(("schema-sibling", schema));
    let mut extra = observation(1);
    extra["payload"]["unexpected"] = json!(1);
    bad.push(("schema-open", extra));
    for (label, event) in bad {
        assert!(
            service.deliver_event(&event).is_err(),
            "{label} was admitted"
        );
        assert_eq!(
            serde_json::to_value(&service.state).unwrap(),
            before,
            "{label} changed durable state"
        );
    }
    assert_eq!(service.queued(), 0);
    // Positive control: the same shape with an admitted kind is accepted.
    assert_eq!(service.deliver_event(&observation(1)).unwrap(), 0);
    assert_eq!(service.queued(), 1);
}

#[test]
fn hosted_refuses_oversized_text_like_the_surface_path() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    let before = serde_json::to_value(&service.state).unwrap();
    let mut long = observation(1);
    long["payload"]["text"] = json!("x".repeat(16_385));
    assert!(service.deliver_event(&long).is_err());
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    assert_eq!(service.queued(), 0);
}

#[test]
fn hosted_refuses_catalogless_service_and_unsubscribed_kinds() {
    let dir = tempfile::tempdir().unwrap();
    // A default service has no extensions: nothing is hosted-deliverable.
    let mut bare = RuntimeService::open(&dir.path().join("bare"), &setup(), 128).unwrap();
    let err = bare.deliver_event(&observation(1)).unwrap_err();
    assert!(
        err.contains("not in the trusted extension catalog"),
        "{err}"
    );
    assert_eq!(bare.queued(), 0);
    // A catalog event the manifest did not subscribe to is refused too.
    let mut s = setup();
    s["manifest"]["subscriptions"] = json!(["sensor.tick"]);
    let mut service =
        RuntimeService::open_with_catalog(&dir.path().join("sub"), &s, 128, catalog()).unwrap();
    let err = service.deliver_event(&observation(1)).unwrap_err();
    assert!(err.contains("not subscribed"), "{err}");
    assert_eq!(service.queued(), 0);
}

#[test]
fn hosted_step_refuses_widened_grants_and_foreign_queued_events() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    // A grant naming a built-in the manifest never required is a widening.
    let err = drive(
        &mut service,
        "game.move",
        json!(["game.move", "motor.move"]),
    )
    .unwrap_err();
    assert!(
        err.contains("outside the manifest's required capabilities"),
        "{err}"
    );
    assert!(service.state.runtime.unresolved_attempt.is_none());
    assert_eq!(
        service.queued(),
        1,
        "refused step must not consume the event"
    );
    // A catalog action the manifest never required is not grantable either,
    // nor is a reserved runtime name.
    for grant in ["game.state", "runtime.timer", "mail.snapshot"] {
        let setup = setup();
        let mut engine = emitting(&setup, "game.move", ACTION);
        let err = service
            .step_hosted(&context(&setup, json!(["game.move", grant])), &mut engine)
            .unwrap_err();
        assert!(err.contains("permission_denied"), "{grant}: {err}");
        assert_eq!(service.queued(), 1);
    }
    // A non-catalog event that reached the router by the generic path is
    // refused before any guest entry.
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    let mut tick = observation(1);
    tick["kind"] = json!("sensor.tick");
    tick["payload"] = json!({});
    service.enqueue(tick).unwrap();
    let setup = setup();
    let mut engine = emitting(&setup, "game.move", ACTION);
    let err = service
        .step_hosted(&context(&setup, json!(["game.move"])), &mut engine)
        .unwrap_err();
    assert!(err.contains("hosted step refused queued event"), "{err}");
    assert_eq!(service.queued(), 1);
    assert!(service.state.runtime.pending_actions.is_empty());
}

#[test]
fn hosted_dispatch_outcome_round_trip() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    let result = drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    assert_eq!(result["journal"]["status"], "committed");
    assert_eq!(service.queued(), 0);
    // The committed action is surfaced once, in order, and persisted first.
    let out = service.take_dispatches(2000).unwrap();
    assert_eq!(out.len(), 1);
    assert_eq!(out[0].id, ACTION);
    assert_eq!(out[0].operation, "game.move");
    assert_eq!(out[0].action["args"], json!({"tile":7}));
    assert!(service.state.dispatches.contains_key(ACTION));
    assert!(service.take_dispatches(2001).unwrap().is_empty());
    // A sibling-schema success result is refused and retains nothing.
    let before = serde_json::to_value(&service.state).unwrap();
    let sibling = json!({"id":ACTION,"correlation_id":ACTION,"status":"succeeded",
        "result":{"paused":false}});
    assert!(service.deliver_outcome(&sibling, 2002).is_err());
    let wrong_corr = json!({"id":ACTION,"correlation_id":"8".repeat(32),
        "status":"succeeded","result":{}});
    assert!(service.deliver_outcome(&wrong_corr, 2002).is_err());
    let unknown = json!({"id":"9".repeat(32),"correlation_id":"9".repeat(32),
        "status":"succeeded","result":{}});
    assert!(service.deliver_outcome(&unknown, 2002).is_err());
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    // The valid outcome is staged as the ordinary inbox terminal + wake.
    let ok = json!({"id":ACTION,"correlation_id":ACTION,"status":"succeeded","result":{}});
    assert!(service.deliver_outcome(&ok, 2003).unwrap());
    assert!(
        !service.deliver_outcome(&ok, 2004).unwrap(),
        "idempotent retry"
    );
    let other = json!({"id":ACTION,"correlation_id":ACTION,"status":"failed",
        "error":{"code":"unavailable","message":"x","retryable":false}});
    assert!(
        service
            .deliver_outcome(&other, 2005)
            .unwrap_err()
            .contains("conflict")
    );
    assert_eq!(service.queued(), 1, "exactly one inbox wake");
    let setup = setup();
    let mut ctx = context(&setup, json!(["game.move"]));
    ctx["logical_time"] = json!(2100);
    ctx["trace_id"] = service.state.runtime.trace_id.clone().unwrap();
    let woke = service
        .step_hosted(&ctx, &mut MockEngine::new(setup["guest_script"].clone()))
        .unwrap()
        .unwrap();
    assert_eq!(woke["journal"]["status"], "committed");
    assert!(service.state.runtime.pending_actions.is_empty());
}

#[test]
fn hosted_refuses_non_catalog_actions_back_to_the_guest() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    // The manifest requires game.move; the guest additionally emits a
    // built-in it was granted. The hosted API must not carry that out.
    let setup = setup();
    service.deliver_event(&observation(1)).unwrap();
    let mut script = setup["guest_script"].clone();
    script["calls"] = json!([{"op":"emit","argument":{"coglet":OWNER,"id":ACTION,
        "capability":"game.move","args":{"tile":"seven"},"deadline":50_000_000,
        "correlation_id":ACTION},"result":0}]);
    // Args violating the pinned input schema are rejected, never dispatched.
    service
        .step_hosted(
            &context(&setup, json!(["game.move"])),
            &mut MockEngine::new(script),
        )
        .unwrap()
        .unwrap();
    assert!(service.take_dispatches(2000).unwrap().is_empty());
    assert!(service.state.dispatches.is_empty());
    assert_eq!(service.queued(), 1, "explicit runtime.action_rejected wake");
    let rejected = service.state.router.events().next().unwrap().clone();
    assert_eq!(rejected["kind"], "runtime.inbox");
    // Expired deadlines are an explicit refusal too, never a silent drop.
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    assert!(service.take_dispatches(60_000_000).unwrap().is_empty());
    assert!(service.state.dispatches.is_empty());
    assert_eq!(service.queued(), 1);
}

#[test]
fn hosted_rejects_required_builtin_action_once_with_permission_denied() {
    // The manifest legitimately requires a built-in alongside the catalog
    // action. The guest may emit it, but the hosted API must never carry it
    // out: it is rejected back to the guest exactly once.
    let dir = tempfile::tempdir().unwrap();
    let mut service = RuntimeService::open_with_catalog(
        &dir.path().join("wal"),
        &{
            let mut s = setup();
            s["manifest"]["required_capabilities"] = json!(["game.move", "motor.move"]);
            s
        },
        128,
        catalog(),
    )
    .unwrap();
    let setup = setup();
    service.deliver_event(&observation(1)).unwrap();
    let mut engine = emitting(&setup, "motor.move", ACTION);
    service
        .step_hosted(
            &context(&setup, json!(["game.move", "motor.move"])),
            &mut engine,
        )
        .unwrap()
        .unwrap();
    assert!(service.state.runtime.pending_actions.contains_key(ACTION));
    assert!(service.take_dispatches(2000).unwrap().is_empty());
    assert!(service.state.dispatches.is_empty(), "never dispatched");
    assert_eq!(service.queued(), 1, "exactly one explicit rejection wake");
    let rejected = service.state.router.events().next().unwrap().clone();
    assert_eq!(rejected["kind"], "runtime.inbox");
    let after_first = serde_json::to_value(&service.state).unwrap();
    // A second call must not re-reject the same action.
    assert!(service.take_dispatches(2001).unwrap().is_empty());
    assert_eq!(service.queued(), 1);
    assert_eq!(serde_json::to_value(&service.state).unwrap(), after_first);
}

#[test]
fn hosted_outcome_conflict_wins_over_validation_of_a_second_body() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    service.take_dispatches(2000).unwrap();
    let ok = json!({"id":ACTION,"correlation_id":ACTION,"status":"succeeded","result":{}});
    assert!(service.deliver_outcome(&ok, 2003).unwrap());
    // A differing second outcome that would also fail output validation is
    // still reported as a conflict, not as a schema error.
    let invalid = json!({"id":ACTION,"correlation_id":ACTION,"status":"succeeded",
        "result":{"paused":false}});
    let err = service.deliver_outcome(&invalid, 2004).unwrap_err();
    assert!(err.contains("conflict"), "{err}");
}

/// Run the full scripted input sequence on a fresh WAL; return the canonical
/// durable state bytes and journal for comparison.
fn scripted_run(path: &Path) -> (Vec<u8>, Vec<Value>) {
    let mut service = open(path);
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    let dispatched = service.take_dispatches(2000).unwrap();
    assert_eq!(dispatched.len(), 1);
    let ok = json!({"id":ACTION,"correlation_id":ACTION,"status":"succeeded","result":{}});
    service.deliver_outcome(&ok, 2003).unwrap();
    let setup = setup();
    let mut ctx = context(&setup, json!(["game.move"]));
    ctx["logical_time"] = json!(2100);
    ctx["trace_id"] = service.state.runtime.trace_id.clone().unwrap();
    service
        .step_hosted(&ctx, &mut MockEngine::new(setup["guest_script"].clone()))
        .unwrap()
        .unwrap();
    (
        cbor(&serde_json::to_value(&service.state).unwrap()).unwrap(),
        service.store.records().to_vec(),
    )
}

#[test]
fn hosted_replay_is_deterministic_across_runs_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let (state_a, records_a) = scripted_run(&dir.path().join("a"));
    let (state_b, records_b) = scripted_run(&dir.path().join("b"));
    assert_eq!(
        digest(&state_a),
        digest(&state_b),
        "same inputs must reach an identical committed state hash"
    );
    assert_eq!(records_a, records_b);
    assert_eq!(records_a.len(), 2);
    // The retained WAL reopens to the same committed state under the same
    // pinned catalog, and a different catalog pin is refused (no rebinding).
    let reopened = open(&dir.path().join("a"));
    assert_eq!(
        digest(&cbor(&serde_json::to_value(&reopened.state).unwrap()).unwrap()),
        digest(&state_a)
    );
    drop(reopened);
    assert!(RuntimeService::open(&dir.path().join("a"), &setup(), 128).is_err());
}

/// Open a managed (installed + started) hosted service so lifecycle gates apply.
fn managed(path: &Path) -> RuntimeService {
    // A managed install requires an empty private data namespace.
    let mut s = setup();
    s["initial_files"]
        .as_object_mut()
        .unwrap()
        .retain(|p, _| !p.starts_with("/data/"));
    let mut service = RuntimeService::open_with_catalog(path, &s, 128, catalog()).unwrap();
    service
        .managed_install(&json!({"live_commit":"a".repeat(40)}), &"f".repeat(32))
        .unwrap();
    service.managed_start().unwrap();
    service
}

fn ok_outcome() -> Value {
    json!({"id":ACTION,"correlation_id":ACTION,"status":"succeeded","result":{}})
}

#[test]
fn hosted_surface_id_cannot_be_provisioned_as_a_binding() {
    let hosted = source();
    let err = crate::SurfaceBinding::new(hosted.clone(), vec![OWNER.to_owned()]).unwrap_err();
    assert!(err.contains("reserved for hosted delivery"), "{err}");
    // Also refused through the config path and when other coglets are permitted.
    let other = format!("coglet:{}", "c".repeat(64));
    assert!(crate::SurfaceBinding::new(hosted.clone(), vec![other, OWNER.to_owned()]).is_err());
    let raw = serde_json::to_vec(&json!({"surface":hosted,"permitted_coglets":[OWNER]})).unwrap();
    assert!(crate::SurfaceBinding::from_config(&raw).is_err());
    // Positive control: an ordinary surface id is still accepted.
    assert!(
        crate::SurfaceBinding::new(
            format!("surface:{}", "b".repeat(64)),
            vec![OWNER.to_owned()]
        )
        .is_ok()
    );
}

#[test]
fn hosted_trusts_the_host_for_selected_reads_without_a_grant() {
    // Pins the documented behaviour: there is no session, so no grant is
    // consulted for the selected read; the catalog binding alone decides.
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    assert_eq!(service.deliver_event(&observation(1)).unwrap(), 0);
    // `grant_epoch` is not checked against anything on the hosted path.
    let mut other_epoch = observation(2);
    other_epoch["payload"]["grant_epoch"] = json!(99);
    assert!(service.deliver_event(&other_epoch).is_ok());
    // The catalog binding is still enforced: an unsupported selected read and
    // a sibling value are refused with state unchanged.
    let before = serde_json::to_value(&service.state).unwrap();
    let mut unsupported = observation(3);
    unsupported["payload"]["operation"] = json!("game.move");
    assert!(service.deliver_event(&unsupported).is_err());
    let mut sibling = observation(3);
    sibling["payload"]["value"] = json!({"count":2});
    assert!(service.deliver_event(&sibling).is_err());
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
}

#[test]
fn hosted_dispatch_envelope_is_synthetic_accept_with_epoch_one() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = open(&dir.path().join("wal"));
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    service.take_dispatches(2000).unwrap();
    let d = &service.state.dispatches[ACTION];
    assert_eq!(d.surface, source());
    assert_eq!(d.accept.as_ref().unwrap()["accepted"], true);
    let expected = cbor(&json!({"type":"act","body":{"grant_epoch":1,"action":d.intent}})).unwrap();
    assert_eq!(d.envelope_hex, hex::encode(expected));
}

#[test]
fn hosted_lifecycle_gates_paused_stopped_and_code_pending() {
    let dir = tempfile::tempdir().unwrap();
    let mut service = managed(&dir.path().join("wal"));
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();

    // Paused: committed actions are still persisted and returned, but every
    // other hosted entry point refuses with durable state unchanged.
    service.state.managed.as_mut().unwrap().paused = true;
    let before = serde_json::to_value(&service.state).unwrap();
    assert!(
        service
            .deliver_event(&observation(2))
            .unwrap_err()
            .contains("paused")
    );
    let setup = setup();
    let mut engine = emitting(&setup, "game.move", ACTION);
    assert!(
        service
            .step_hosted(&context(&setup, json!(["game.move"])), &mut engine)
            .is_err()
    );
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    let out = service.take_dispatches(2000).unwrap();
    assert_eq!(out.len(), 1, "paused still returns committed actions");
    assert!(
        service
            .deliver_outcome(&ok_outcome(), 2001)
            .unwrap_err()
            .contains("paused")
    );
    assert!(service.state.dispatches[ACTION].outcome.is_none());
    service.state.managed.as_mut().unwrap().paused = false;

    // Code pending: all four refuse and nothing changes.
    service.fence_code(true).unwrap();
    let before = serde_json::to_value(&service.state).unwrap();
    assert!(service.deliver_event(&observation(2)).is_err());
    assert!(
        service
            .step_hosted(
                &context(&setup, json!(["game.move"])),
                &mut MockEngine::new(setup["guest_script"].clone())
            )
            .is_err()
    );
    assert!(
        service
            .take_dispatches(2002)
            .unwrap_err()
            .contains("code application pending")
    );
    assert!(
        service
            .deliver_outcome(&ok_outcome(), 2002)
            .unwrap_err()
            .contains("code application pending")
    );
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    service.fence_code(false).unwrap();

    // Stopped: all four refuse; the retained dispatch is fenced `stopped`.
    service.managed_stop(2003).unwrap();
    let before = serde_json::to_value(&service.state).unwrap();
    assert!(service.deliver_event(&observation(2)).is_err());
    assert!(
        service
            .step_hosted(
                &context(&setup, json!(["game.move"])),
                &mut MockEngine::new(setup["guest_script"].clone())
            )
            .is_err()
    );
    assert!(service.take_dispatches(2004).is_err());
    assert!(
        service
            .deliver_outcome(&ok_outcome(), 2004)
            .unwrap_err()
            .contains("stopped")
    );
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
}

#[test]
fn hosted_deliver_outcome_after_reopen_is_idempotent_and_conflict_checked() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let mut service = open(&path);
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    service.take_dispatches(2000).unwrap();
    drop(service);
    // Reopen before the outcome: the retained dispatch still accepts it.
    let mut service = open(&path);
    assert!(service.state.dispatches.contains_key(ACTION));
    assert!(service.deliver_outcome(&ok_outcome(), 2003).unwrap());
    drop(service);
    // Reopen after the outcome: retry is a no-op, a differing body conflicts.
    let mut service = open(&path);
    let before = serde_json::to_value(&service.state).unwrap();
    assert!(!service.deliver_outcome(&ok_outcome(), 2004).unwrap());
    let other = json!({"id":ACTION,"correlation_id":ACTION,"status":"failed",
        "error":{"code":"unavailable","message":"x","retryable":false}});
    assert!(
        service
            .deliver_outcome(&other, 2005)
            .unwrap_err()
            .contains("conflict")
    );
    assert_eq!(serde_json::to_value(&service.state).unwrap(), before);
    assert_eq!(
        service.queued(),
        1,
        "exactly one inbox wake survives reopen"
    );
}

#[test]
fn hosted_take_dispatches_crash_between_commit_and_host_receipt() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let mut service = open(&path);
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    // The dispatch commits, then the process dies before the host sees the
    // returned value (it is simply dropped here).
    let lost = service.take_dispatches(2000).unwrap();
    assert_eq!(lost.len(), 1);
    drop(lost);
    drop(service);
    // Recovery: the dispatch is durable and is NOT returned again (no
    // automatic redispatch); the host reconciles by id with an outcome.
    let mut service = open(&path);
    assert!(service.state.dispatches.contains_key(ACTION));
    assert!(service.take_dispatches(2001).unwrap().is_empty());
    assert!(service.deliver_outcome(&ok_outcome(), 2002).unwrap());
    assert_eq!(service.queued(), 1);
    // A crash before the dispatch commit leaves the action pending, so the
    // next call returns it exactly once.
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let mut service = open(&path);
    drive(&mut service, "game.move", json!(["game.move"]))
        .unwrap()
        .unwrap();
    drop(service);
    let mut service = open(&path);
    assert!(service.state.dispatches.is_empty());
    assert_eq!(service.take_dispatches(2000).unwrap().len(), 1);
    assert!(service.take_dispatches(2001).unwrap().is_empty());
}
