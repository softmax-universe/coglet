use super::*;
use crate::{NativeEngine, NativeSchedule, SurfaceBinding, SurfaceSession};
use std::sync::{Arc, Mutex};

const OWNER: &str = "coglet:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const SURFACE: &str = "surface:bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const OP: &str = "fixture.observe";
const URI: &str = "https://fixture.invalid/observe";

fn fixture(abort: bool) -> (Value, Vec<u8>, TrustedExtensionCatalog) {
    fixture_for_surface(abort, SURFACE)
}

fn fixture_for_surface(
    abort: bool,
    requested_surface: &str,
) -> (Value, Vec<u8>, TrustedExtensionCatalog) {
    let catalog = json!({
        "version":1, "namespace":"fixture",
        "rules":{"empty":{"op":"record","fields":[]}},
        "schemas":{URI:"empty"},
        "entries":{"fixture.sensor":["fixture.sensor_owner"]},
        "operations":{OP:{"entry":"fixture.sensor","direction":"read","input":URI,
            "output":URI,"resources":["fixture.sensor_owner"],"single_owner":true}}
    });
    let raw = serde_json::to_vec(&catalog).unwrap();
    let catalog = TrustedExtensionCatalog::from_pinned_bytes_with_profile(
        &raw,
        &digest(&raw),
        crate::ContractProfile::Surface02,
    )
    .unwrap();
    let cases: Value =
        serde_json::from_str(include_str!("../../../conformance/abi/cases.json")).unwrap();
    let mut setup = cases
        .as_array()
        .unwrap()
        .iter()
        .find(|c| c["name"] == "no-effects")
        .unwrap()["steps"][0]["send"]
        .clone();
    let raw = cbor(
        &json!({"id":"a".repeat(32),"surface":requested_surface,"capability":OP,
        "deadline":500_000,"correlation_id":"b".repeat(32),"args":{}}),
    )
    .unwrap();
    let encoded = raw
        .iter()
        .map(|byte| format!("\\{byte:02x}"))
        .collect::<String>();
    let wasm = wat::parse_str(format!(
        r#"(module
        (import "coglet_v0" "read" (func $read (param i32 i32) (result i32)))
        (memory (export "memory") 1 2)
        (data (i32.const 1024) "{encoded}")
        (func (export "abi_alloc") (param i32) (result i32) i32.const 8192)
        (func (export "handle") (param i32 i32 i64 i64 i64) (result i32)
            i32.const 1024 i32.const {len} call $read drop i32.const {status}))"#,
        len = raw.len(),
        status = i32::from(abort)
    ))
    .unwrap();
    setup["contract_profile"] = json!("surface-0.2");
    setup["manifest"]["id"] = json!(OWNER);
    setup["manifest"]["version"] = json!(guest_read::VERSION);
    setup["manifest"]["execution_profile"] = json!(coglet_types::staged_read::PROFILE);
    setup["manifest"]["subscriptions"] = json!([]);
    setup["manifest"]["exclusive_outputs"] = json!([]);
    setup["manifest"]["required_capabilities"] = json!([OP]);
    setup["manifest"]["budgets"]["compute_mode"] = json!(coglet_engine_wamr::COMPUTE_MODE);
    setup["manifest"]["budgets"]["compute"] = json!(100_000);
    setup["manifest"]["budgets"]["memory_pages"] = json!(2);
    setup["manifest"]["budgets"]["wall_time_us"] = json!(1_000_000);
    setup["manifest"]["budgets"]["host_bytes"] = json!(100_000);
    setup["initial_timers"] = json!([{"id":"d".repeat(32),"at":0}]);
    setup["initial_effect_ids"]["timers"] = json!(["d".repeat(32)]);
    setup["initial_files"]["/code/bin/step.wasm"] = json!(hex::encode(&wasm));
    let provenance = hex::decode(
        setup["initial_files"]["/code/build/provenance.cbor"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    let mut provenance = crate::profile_codec::decode_build_record(&provenance).unwrap();
    provenance["rewritten_sha256"] = json!(digest(&wasm));
    setup["initial_files"]["/code/build/provenance.cbor"] =
        json!(hex::encode(cbor(&provenance).unwrap()));
    (setup, wasm, catalog)
}

fn service(
    path: &Path,
    setup: &Value,
    catalog: TrustedExtensionCatalog,
) -> Arc<Mutex<RuntimeService>> {
    let mut service = RuntimeService::open_with_catalog(path, setup, 8, catalog).unwrap();
    service.test_clock_sample = Some(Arc::new(|| Ok(("guest-read-test".into(), 0))));
    service.supervised_now().unwrap();
    service
        .enable_native(NativeSchedule {
            trace_id: setup["inputs"]["trace_id"].as_str().unwrap().into(),
            seed: 7,
            runtime_bytes: 8_388_608,
            stack_bytes: 65_536,
        })
        .unwrap();
    Arc::new(Mutex::new(service))
}

fn send(session: &mut SurfaceSession, kind: &str, body: Value) {
    assert_eq!(
        session.send(&cbor(&json!({"type":kind,"body":body})).unwrap(), 0),
        0,
        "{kind}"
    );
}

fn grant(session: &mut SurfaceSession, epoch: u64, operations: Value) {
    send(
        session,
        "grants",
        json!({"epoch":epoch,"entries":[{"coglet":OWNER,
        "operations":operations,"resources":["fixture.sensor_owner"],"expires":1_000_000}],
        "correlation_id":"3".repeat(32)}),
    );
}

fn session(service: &Arc<Mutex<RuntimeService>>, epoch: u64) -> SurfaceSession {
    // The extension must use the negotiated profile. The setup and catalog
    // both select surface-0.2 for non-built-in names.
    let mut session = SurfaceSession::with_service(
        SurfaceBinding::new(SURFACE.into(), vec![OWNER.into()]).unwrap(),
        service.clone(),
    )
    .unwrap();
    send(
        &mut session,
        "hello",
        json!({"surface":SURFACE,"offer":{"versions":["0.2","0.1"]},
        "clock":1000,"correlation_id":"1".repeat(32)}),
    );
    send(
        &mut session,
        "capabilities",
        json!({"revision":1,"clock":1000,
        "entries":[{"name":"fixture.sensor","events":[],"reads":[OP],"actions":[],
        "exclusive":["fixture.sensor_owner"],"schemas":{OP:URI}}],"correlation_id":"2".repeat(32)}),
    );
    grant(&mut session, epoch, json!([OP]));
    session.pop().unwrap();
    session
}

fn reply(session: &mut SurfaceSession, value: Value) {
    send(
        session,
        "read_reply",
        json!({"correlation_id":"b".repeat(32),"ok":true,
        "value":value,"snapshot":9}),
    );
}

fn inbox(service: &RuntimeService) -> Vec<Value> {
    let runtime = service
        .state
        .staged_boundary
        .as_ref()
        .map_or(&service.state.runtime, |s| &s.runtime);
    crate::boundary::inbox_with_profile(&runtime.files, runtime.contract_profile).unwrap()
}

#[test]
fn native_guest_read_commits_binding_once_and_replays_without_surface() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, wasm, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    session.pump_dispatch(0).unwrap();
    let queued_frame = hex::encode(session.front().unwrap());
    {
        let locked = service.lock().unwrap();
        assert_eq!(locked.records()[0]["calls"][0]["result"], 0);
        let saved = &locked.store.state().unwrap()["guest_read_attempts"]["a".repeat(32)];
        assert_eq!(saved["frame"], queued_frame);
        assert!(inbox(&locked).is_empty());
    }
    let frame = session.pop().unwrap();
    let message: Value = coglet_types::decode_profile(&frame)
        .unwrap()
        .deserialized()
        .unwrap();
    assert_eq!(message["body"]["coglet"], OWNER);
    assert_eq!(message["body"]["grant_epoch"], 1);
    reply(&mut session, json!({}));
    reply(&mut session, json!({}));
    {
        let locked = service.lock().unwrap();
        assert_eq!(inbox(&locked).len(), 1);
        assert_eq!(locked.queued(), 1);
    }
    session.pump_dispatch(0).unwrap();
    assert!(session.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(locked.records()[1]["calls"][0]["result"], 4);
    assert_eq!(locked.records()[1]["events"][0]["kind"], "runtime.inbox");
    assert_eq!(
        locked.records()[1]["boundary"][0]["method"],
        guest_read::REPLY
    );
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let mut engine =
        NativeEngine::with_profile(wasm, &setup["manifest"]["budgets"], 8_388_608, 65_536, true)
            .unwrap();
    let hashes = runtime.replay(locked.records(), &mut engine).unwrap();
    assert_eq!(
        locked
            .replay_guest_read_segment(&setup["inputs"]["trace_id"])
            .unwrap(),
        hashes
    );

    assert_eq!(
        hashes.last().unwrap(),
        locked.records()[1]["output_hash"].as_str().unwrap()
    );
}

#[test]
fn guest_read_recovery_rejects_retained_frame_deadline_substitution() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(false);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    session.pump_dispatch(0).unwrap();
    let locked = service.lock().unwrap();
    let id = "a".repeat(32);
    let pending = &locked.state.runtime.reads.pending[&id];
    let original = &locked.state.guest_read_attempts[&id];
    original.validate(pending).unwrap();
    let raw = hex::decode(&original.frame).unwrap();
    let mut frame: Value = coglet_types::decode_profile(&raw)
        .unwrap()
        .deserialized()
        .unwrap();
    let deadline = frame["body"]["deadline"].as_u64().unwrap();
    frame["body"]["deadline"] = json!(deadline + 1);
    let mut changed = original.clone();
    changed.frame = hex::encode(cbor(&frame).unwrap());
    assert!(
        changed
            .validate(pending)
            .unwrap_err()
            .contains("binding mismatch")
    );
    let mut changed_mapping = original.clone();
    changed_mapping.surface_at += 1;
    assert!(changed_mapping.validate(pending).is_err());
    let mut elapsed = original.clone();
    elapsed.sent_at = pending
        .request()
        .unwrap()
        .deadline
        .min(pending.source.expires);
    assert!(elapsed.validate(pending).is_err());
}

#[test]
fn native_guest_read_abort_does_not_reserve_or_dispatch() {
    let dir = tempfile::tempdir().unwrap();
    let (setup, _, catalog) = fixture(true);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut session = session(&service, 1);
    session.pump_dispatch(0).unwrap();
    assert!(session.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(locked.records()[0]["status"], "aborted");
    assert_eq!(locked.records()[0]["calls"][0]["result"], 0);
    assert!(locked.state.runtime.reads.is_empty());
    assert!(locked.state.guest_read_attempts.is_empty());
}

#[test]
fn native_guest_read_catalog_failure_and_epoch_cut_discard_private_reply() {
    for revoke in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let (setup, _, catalog) = fixture(false);
        let service = service(&dir.path().join("wal"), &setup, catalog);
        let mut session = session(&service, 1);
        session.pump_dispatch(0).unwrap();
        session.pop().unwrap();
        if revoke {
            grant(&mut session, 2, json!([]));
        }
        reply(
            &mut session,
            json!({"secret":"schema-invalid-private-data"}),
        );
        session.pump_dispatch(0).unwrap();
        let messages = inbox(&service.lock().unwrap());
        assert_eq!(messages.len(), 1);
        let event = &messages[0]["event"];
        assert_eq!(event["kind"], guest_read::REPLY);
        assert_eq!(
            event["payload"]["error"]["code"],
            if revoke {
                "permission_denied"
            } else {
                "invalid_argument"
            }
        );
        assert!(
            !json!(messages)
                .to_string()
                .contains("schema-invalid-private-data")
        );
    }
}

#[test]
fn native_guest_read_restart_terminalizes_uncertain_attempt_without_resampling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let original = service(&path, &setup, catalog.clone());
    let mut adapter = session(&original, 1);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_some());
    drop(adapter);
    drop(original);

    let reopened = service(&path, &setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    assert_eq!(
        inbox(&locked)[0]["event"]["payload"]["error"]["code"],
        "unavailable"
    );
    assert!(locked.state.guest_read_attempts.is_empty());
}

/// Child process for the language-neutral conformance harness. The only
/// communication under test is the authenticated surface socket. Libtest's
/// own stdout is kept separate by the launcher.
#[cfg(target_os = "linux")]
#[test]
fn guest_read_conformance_peer() {
    let Some(socket) = std::env::var_os("COGLET_GUEST_READ_FIXTURE_SOCKET") else {
        return;
    };
    let socket = std::path::PathBuf::from(socket);
    let abort = std::env::var("COGLET_CONFORMANCE_CASE").unwrap() == "guest-read-abort";
    let (setup, _, catalog) = fixture(abort);
    let service = service(&socket.with_file_name("wal"), &setup, catalog);
    // SAFETY: geteuid has no preconditions.
    let listener = crate::socket::SurfaceListener::bind(
        &socket,
        unsafe { libc::geteuid() },
        SurfaceBinding::new(SURFACE.into(), vec![OWNER.into()]).unwrap(),
    )
    .unwrap()
    .with_service(service)
    .unwrap();
    listener.serve_one().unwrap();
}

#[test]
fn native_guest_read_refuses_surface_outside_original_source_set() {
    let dir = tempfile::tempdir().unwrap();
    let other = format!("surface:{}", "c".repeat(64));
    let (setup, _, catalog) = fixture_for_surface(false, &other);
    let service = service(&dir.path().join("wal"), &setup, catalog);
    let mut adapter = session(&service, 1);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = service.lock().unwrap();
    assert_eq!(locked.records()[0]["calls"][0]["result"], 2);
    assert!(locked.state.runtime.reads.is_empty());
}

#[test]
fn native_guest_read_pending_and_ids_survive_segment_cut_and_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("wal");
    let (setup, _, catalog) = fixture(false);
    let original = service(&path, &setup, catalog.clone());
    let mut adapter = session(&original, 1);
    adapter.pump_dispatch(0).unwrap();
    adapter.pop().unwrap();
    let successor = json!("9".repeat(32));
    {
        let mut locked = original.lock().unwrap();
        let ordinary = json!({"actor":format!("hub:{}", "f".repeat(64)),
            "target":OWNER, "audit_id":"8".repeat(32), "ticket":null,
            "method":"manage.write","path":"/data/segment","before":null,"after":"01"});
        locked
            .seal_boundary(&setup["inputs"]["trace_id"], 0, &[ordinary])
            .unwrap();
        locked.start_segment(&successor).unwrap();
        assert_eq!(locked.state.runtime.reads.ids.len(), 1);
        assert_eq!(locked.state.runtime.reads.pending.len(), 1);
        assert_eq!(locked.state.guest_read_attempts.len(), 1);
    }
    drop(adapter);
    drop(original);
    let mut successor_setup = setup.clone();
    successor_setup["inputs"]["trace_id"] = successor;
    let reopened = service(&path, &successor_setup, catalog);
    let mut adapter = session(&reopened, 2);
    adapter.pump_dispatch(0).unwrap();
    assert!(adapter.pop().is_none());
    let locked = reopened.lock().unwrap();
    assert_eq!(
        inbox(&locked)[0]["event"]["payload"]["error"]["code"],
        "unavailable"
    );
    assert!(locked.state.guest_read_attempts.is_empty());
    assert_eq!(locked.state.runtime.reads.ids.len(), 1);
}

#[test]
fn native_guest_read_rejects_forged_generic_inbox_and_db_mix() {
    let (mut setup, _, _) = fixture(false);
    let mut runtime = Runtime::from_fixture(&setup).unwrap();
    let id = "e".repeat(32);
    let terminal = json!({"id":id,"index":0,"sender":OWNER,"event":{
        "source":OWNER,"kind":guest_read::REPLY,"seq":0,"logical_time":0,
        "correlation_id":"b".repeat(32),"payload":{"id":id,"ok":true,"snapshot":1,"value":{}}
    }});
    let line = format!("{terminal}\n");
    let change = json!({"actor":format!("hub:{}", "f".repeat(64)),"target":OWNER,
        "audit_id":id,"ticket":null,"method":"hub.inbox","path":"/data/inbox.jsonl",
        "before":null,"after":hex::encode(line)});
    let error = runtime
        .seal_boundary(&setup["inputs"]["trace_id"], 0, &[change])
        .unwrap_err();
    assert!(error.contains("dedicated runtime boundary"));
    setup["initial_db_revision"] = json!(0);
    assert!(Runtime::from_fixture(&setup).is_err());
}
